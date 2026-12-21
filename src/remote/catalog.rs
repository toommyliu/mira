use std::sync::{Arc, Weak};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, Task};
use hyper::body::Bytes;
use serde::Serialize;
use tokio::sync::oneshot;

use super::RemoteService;
use crate::tabs::script_catalog::{LibrarySnapshot, ScriptCatalog};

pub(super) struct ScriptListingCache {
    snapshot: Weak<LibrarySnapshot>,
    json: Shared<Task<Bytes>>,
}

pub(super) fn list(reply: oneshot::Sender<Bytes>, cx: &mut App) {
    let scan = ScriptCatalog::ensure_fresh(cx);
    cx.spawn(async move |cx| {
        let snapshot = scan.await;
        let json = cx.update(|cx| {
            let executor = cx.background_executor().clone();
            let running = cx.global_mut::<RemoteService>().running.as_mut()?;
            let key = Arc::downgrade(&snapshot);
            if let Some(listing) = &running.catalog
                && listing.snapshot.ptr_eq(&key)
            {
                return Some(listing.json.clone());
            }
            let snapshot = snapshot.clone();
            let json = executor.spawn(async move { serialize(&snapshot) }).shared();
            running.catalog = Some(ScriptListingCache {
                snapshot: key,
                json: json.clone(),
            });
            Some(json)
        });
        if let Some(json) = json {
            let json = json.await;
            cx.update(|cx| {
                if ScriptCatalog::is_current(&snapshot, cx) {
                    let _ = reply.send(json);
                } else if !reply.is_closed() {
                    list(reply, cx);
                }
            });
        }
    })
    .detach();
}

#[derive(Serialize)]
struct Body<'a> {
    scripts: Vec<Script<'a>>,
}

#[derive(Serialize)]
struct Script<'a> {
    id: &'a str,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'a str>,
}

fn serialize(snapshot: &LibrarySnapshot) -> Bytes {
    let scripts = snapshot
        .entries
        .iter()
        .filter_map(|entry| {
            Some(Script {
                id: &entry.remote.as_ref()?.id,
                name: &entry.name,
                folder: entry.folder.as_deref(),
                source: entry.source.map(|i| snapshot.sources[i].name.as_ref()),
            })
        })
        .collect();
    serde_json::to_vec(&Body { scripts })
        .expect("the catalog serializes")
        .into()
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        time::{Duration, SystemTime},
    };

    use serde_json::{Value, json};

    use super::*;

    fn setup(cx: &mut gpui::TestAppContext, name: &str) -> PathBuf {
        let root = crate::test_support::scratch(name);
        let scripts = root.join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        let script = scripts.join("hunt.ts");
        fs::write(&script, "export default function* () {}").unwrap();
        cx.update(|cx| {
            cx.set_global(ScriptCatalog::new(scripts.clone()));
            crate::settings::init(root.join("settings.json"), cx);
            crate::packages::init_against(
                String::new(),
                root.join("packages"),
                root.join("skua"),
                cx,
            );
            crate::remote::fake(&root, &[], Some(crate::remote::Reach::Checking), None, cx);
        });
        scripts
    }

    fn enqueue(cx: &mut App) -> oneshot::Receiver<Bytes> {
        let (reply, result) = oneshot::channel();
        list(reply, cx);
        result
    }

    fn request(cx: &mut gpui::TestAppContext) -> Bytes {
        let mut result = cx.update(enqueue);
        cx.run_until_parked();
        result.try_recv().unwrap()
    }

    fn listed(json: &Bytes) -> Vec<Value> {
        let body: Value = serde_json::from_slice(json).unwrap();
        body["scripts"].as_array().unwrap().clone()
    }

    #[gpui::test]
    fn consecutive_lists_reuse_the_scan_until_a_root_changes_or_the_listing_expires(
        cx: &mut gpui::TestAppContext,
    ) {
        let scripts = setup(cx, "remote-catalog-cache");
        let first = request(cx);
        assert_eq!(listed(&first).len(), 1);
        assert_eq!(first.as_ptr(), request(cx).as_ptr());

        fs::write(scripts.join("daily.ts"), "export default function* () {}").unwrap();
        fs::File::open(&scripts)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        let added = request(cx);
        assert_eq!(listed(&added).len(), 2);

        fs::write(
            scripts.join("hunt.ts"),
            "export default function* () { yield; }",
        )
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(1));
        let edited = request(cx);
        assert_ne!(added, edited);
    }

    #[gpui::test]
    fn a_forced_refresh_during_a_remote_cache_check_publishes_one_new_name(
        cx: &mut gpui::TestAppContext,
    ) {
        let path = setup(cx, "remote-catalog-names").join("hunt.ts");
        let first = request(cx);
        let old = listed(&first)[0]["id"].as_str().unwrap().to_owned();
        let changes = std::rc::Rc::new(std::cell::Cell::new(0));
        let _watch = cx.update(|cx| {
            let changes = changes.clone();
            let path = path.clone();
            cx.observe_global::<ScriptCatalog>(move |cx| {
                let snapshot = ScriptCatalog::latest(cx).unwrap();
                assert_eq!(snapshot.entries[0].name, "Hunt Ultra");
                assert_eq!(crate::tabs::script_catalog::name(&path, cx), "Hunt Ultra");
                changes.set(changes.get() + 1);
            })
        });
        fs::write(&path, "export const meta = { name: 'Hunt Ultra' };").unwrap();
        let (mut remote, first_scan, second_scan) = cx.update(|cx| {
            (
                enqueue(cx),
                ScriptCatalog::refresh(cx),
                ScriptCatalog::refresh(cx),
            )
        });
        cx.run_until_parked();
        let first_scan = first_scan.now_or_never().unwrap();
        assert!(Arc::ptr_eq(
            &first_scan,
            &second_scan.now_or_never().unwrap()
        ));
        let rows = listed(&remote.try_recv().unwrap());
        assert_eq!(rows[0]["name"], "Hunt Ultra");
        assert_ne!(rows[0]["id"], old);
        assert_eq!(changes.get(), 1);
    }

    #[gpui::test]
    fn expiring_a_pending_listing_replaces_an_edited_scripts_id_for_all_waiters(
        cx: &mut gpui::TestAppContext,
    ) {
        let scripts = setup(cx, "remote-catalog-edited");
        let first = request(cx);
        let old = listed(&first)[0]["id"].as_str().unwrap().to_owned();
        let mut pending = cx.update(|cx| {
            let pending = enqueue(cx);
            fs::write(
                scripts.join("hunt.ts"),
                "export default function* () { yield; }",
            )
            .unwrap();
            ScriptCatalog::invalidate(cx);
            pending
        });
        let next = request(cx);
        assert_eq!(next.as_ptr(), pending.try_recv().unwrap().as_ptr());
        assert_eq!(listed(&next).len(), 1);
        assert_ne!(listed(&next)[0]["id"], old);
        assert!(
            cx.update(|cx| ScriptCatalog::resolve_id(&old, cx))
                .is_none()
        );
    }

    #[gpui::test]
    fn a_folder_added_during_a_cache_check_is_included_for_all_waiters(
        cx: &mut gpui::TestAppContext,
    ) {
        let scripts = setup(cx, "remote-catalog-folders");
        let added = scripts.with_file_name("added");
        fs::create_dir_all(&added).unwrap();
        fs::write(added.join("daily.ts"), "export default function* () {}").unwrap();
        assert_eq!(listed(&request(cx)).len(), 1);
        let (mut before, mut after) = cx.update(|cx| {
            let before = enqueue(cx);
            crate::settings::add_script_folder(added, cx);
            (before, enqueue(cx))
        });
        cx.run_until_parked();
        let listing = before.try_recv().unwrap();
        assert_eq!(listing.as_ptr(), after.try_recv().unwrap().as_ptr());
        let rows = listed(&listing);
        assert_eq!(rows.len(), 2);
        cx.update(|cx| {
            let id = rows[1]["id"].as_str().unwrap();
            assert!(ScriptCatalog::resolve_id(id, cx).is_some());
            crate::settings::remove_script_folder(&scripts.with_file_name("added"), cx);
            assert!(ScriptCatalog::resolve_id(id, cx).is_none());
        });
    }

    #[gpui::test]
    fn a_folder_removed_after_the_scan_is_excluded_from_the_response(
        cx: &mut gpui::TestAppContext,
    ) {
        let added = setup(cx, "remote-catalog-removed").with_file_name("added");
        fs::create_dir_all(&added).unwrap();
        fs::write(added.join("daily.ts"), "").unwrap();
        let _watch = cx.update(|cx| {
            crate::settings::add_script_folder(added.clone(), cx);
            cx.observe_global::<ScriptCatalog>(move |cx| {
                crate::settings::remove_script_folder(&added, cx);
            })
        });
        let rows = listed(&request(cx));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "hunt.ts");
    }

    #[gpui::test]
    fn the_catalog_lists_library_scripts_under_its_roots_with_ids_bound_to_each_file(
        cx: &mut gpui::TestAppContext,
    ) {
        let root = setup(cx, "remote-catalog").parent().unwrap().to_owned();
        let (built_in, added, packages) = (
            root.join("scripts"),
            root.join("added"),
            root.join("packages"),
        );
        for (path, text) in [
            ("scripts/hunt.ts", "export default function* () {}"),
            ("scripts/farm/loop.mjs", "export default function* () {}"),
            ("scripts/notes.txt", "notes"),
            ("scripts/mira.d.ts", "declare const x: 1;"),
            ("added/quest.js", "export default function* () {}"),
            (
                "added/Bot.cs",
                "public void ScriptMain(IScriptInterface bot) {}",
            ),
            ("added/Helper.cs", "public static class Helper {}"),
            ("outside.ts", "export default function* () {}"),
            ("elsewhere/far.ts", "export default function* () {}"),
            ("packages/real/package.json", r#"{"name":"Real","mira":{}}"#),
            (
                "packages/real/scripts/daily.ts",
                "export default function* () {}",
            ),
            (
                "packages/linked/package.json",
                r#"{"name":"Linked","mira":{}}"#,
            ),
            (
                "skua/Scripts/.mira-install.json",
                r#"{"repository":1,"owner":"auqw","repo":"Scripts","path":"","branch":"Skua","commit":"1111111111111111111111111111111111111111","tree":"2222222222222222222222222222222222222222","files":{}}"#,
            ),
            (
                "skua/Scripts/scripts.json",
                r#"[{"name":"Free Daily Boost","path":"Dailies/Boost.cs"}]"#,
            ),
            ("skua/Scripts/Dailies/Boost.cs", ""),
            ("skua/Scripts/CoreBots.cs", ""),
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        std::os::unix::fs::symlink(root.join("outside.ts"), added.join("linked.ts")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), packages.join("linked/scripts"))
            .unwrap();
        cx.update(|cx| crate::settings::add_script_folder(added.clone(), cx));
        let scan = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| ScriptCatalog::invalidate(cx));
            request(cx)
        };
        let id = |entry: &Value| entry["id"].as_str().unwrap().to_owned();

        let first = scan(cx);
        let entries = listed(&first);
        let without_ids: Vec<Value> = entries
            .iter()
            .map(|entry| {
                let mut entry = entry.clone();
                entry.as_object_mut().unwrap().remove("id");
                entry
            })
            .collect();
        assert_eq!(
            without_ids,
            [
                json!({"name": "hunt.ts"}),
                json!({"name": "loop.mjs", "folder": "farm"}),
                json!({"name": "Bot.cs", "source": "added"}),
                json!({"name": "quest.js", "source": "added"}),
                json!({"name": "daily.ts", "source": "Real"}),
                json!({"name": "Free Daily Boost", "folder": "Dailies", "source": "Skua"}),
            ]
        );
        let resolve =
            |i: usize| cx.update(|cx| ScriptCatalog::resolve_id(&id(&entries[i]), cx).unwrap().0);
        assert_eq!(resolve(0), built_in.join("hunt.ts"));
        assert_eq!(resolve(2), added.join("Bot.cs"));
        assert_eq!(resolve(5), root.join("skua/Scripts/Dailies/Boost.cs"));

        let boost = resolve(5);
        cx.update(|cx| {
            let library = ScriptCatalog::latest(cx).unwrap();
            for path in [
                added.join("linked.ts"),
                packages.join("linked/scripts/far.ts"),
            ] {
                let local = library
                    .entries
                    .iter()
                    .find(|entry| entry.path == path)
                    .unwrap();
                assert!(local.remote.is_none());
            }
            crate::tabs::script_catalog::refresh_name(&boost, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            cx.update(|cx| crate::tabs::script_catalog::name(&boost, cx)),
            "Free Daily Boost"
        );
        let again = listed(&scan(cx));
        assert_eq!(
            again.iter().map(id).collect::<Vec<_>>(),
            entries.iter().map(id).collect::<Vec<_>>()
        );

        fs::write(
            built_in.join("hunt.ts"),
            "export default function* () { yield; }",
        )
        .unwrap();
        let edited = listed(&scan(cx));
        assert_ne!(id(&edited[0]), id(&entries[0]));
        assert_eq!(id(&edited[1]), id(&entries[1]));
    }
}
