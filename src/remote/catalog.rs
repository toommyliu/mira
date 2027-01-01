use std::sync::{Arc, Weak};

use super::{
    RemoteService,
    commands::{Refusal, Reply},
    tabs,
};
use crate::{
    fleet::commands::{self, ScriptInputsSnapshot},
    script_inputs::{self, ScriptInputStore},
    scripting::catalog::SourceKind,
    tabs::script_catalog::{LibrarySnapshot, ScriptCatalog, script_identity},
};
use futures::{FutureExt as _, future::Shared};
use gpui::{App, AppContext as _, Task};
use hyper::body::Bytes;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::oneshot;

pub(super) struct ScriptListingCache {
    snapshot: Weak<LibrarySnapshot>,
    _inputs: gpui::Subscription,
    listing: Shared<Task<Listing>>,
}

#[derive(Clone, Debug)]
pub(super) struct Listing {
    pub(super) json: Bytes,
    pub(super) etag: String,
    pub(super) catalog: String,
    pub(super) presets: Bytes,
}

impl Listing {
    pub(super) fn new(json: Bytes, catalog: String, presets: Bytes) -> Self {
        let etag = format!("\"{:x}\"", Sha256::digest(&json));
        Self {
            json,
            etag,
            catalog,
            presets,
        }
    }
}

pub(super) fn list(reply: oneshot::Sender<Listing>, cx: &mut App) {
    let scan = ScriptCatalog::ensure_fresh(cx);
    cx.spawn(async move |cx| {
        let snapshot = scan.await;
        let shared = cx.update(|cx| {
            let running = cx.global::<RemoteService>().running.as_ref()?;
            let key = Arc::downgrade(&snapshot);
            if let Some(cached) = &running.catalog
                && cached.snapshot.ptr_eq(&key)
            {
                return Some(cached.listing.clone());
            }
            let catalog = format!(
                "{}:{}",
                cx.global::<RemoteService>().instance,
                ScriptCatalog::listing_generation(cx)
            );
            let resolve = script_inputs::preset_lookup(cx);
            let snapshot = snapshot.clone();
            let listing = cx
                .background_spawn(async move { serialize(&snapshot, catalog, resolve) })
                .shared();
            let inputs = cx.observe_global::<ScriptInputStore>(|cx| {
                if let Some(running) = cx.global_mut::<RemoteService>().running.as_mut() {
                    running.catalog = None;
                }
            });
            cx.global_mut::<RemoteService>().running.as_mut()?.catalog = Some(ScriptListingCache {
                snapshot: key,
                listing: listing.clone(),
                _inputs: inputs,
            });
            Some(listing)
        });
        if let Some(shared) = shared {
            let listing = shared.clone().await;
            cx.update(|cx| {
                let current = cx
                    .global::<RemoteService>()
                    .running
                    .as_ref()
                    .and_then(|running| running.catalog.as_ref())
                    .is_some_and(|cache| cache.listing.ptr_eq(&shared));
                if current && ScriptCatalog::is_current(&snapshot, cx) {
                    tabs::flush(cx);
                    let _ = reply.send(listing);
                } else if !reply.is_closed() {
                    list(reply, cx);
                }
            });
        }
    })
    .detach();
}

#[derive(Serialize)]
struct Library<'a> {
    sources: Vec<Source<'a>>,
    entries: Vec<Entry<'a>>,
}

#[derive(Serialize)]
struct Source<'a> {
    id: usize,
    name: &'a str,
    kind: SourceType,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum SourceType {
    Folder,
    Package,
    Skua,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum ScriptKind {
    TypeScript,
    Skua,
}

#[derive(Serialize)]
struct Entry<'a> {
    id: &'a str,
    name: &'a str,
    source: Option<usize>,
    folder: Option<&'a str>,
    description: Option<&'a str>,
    tags: &'a [gpui::SharedString],
    kind: ScriptKind,
    presets: Vec<commands::PresetSummary>,
    #[serde(rename = "presetsRevision")]
    presets_revision: u64,
}

#[derive(Serialize)]
struct ScriptPresets<'a> {
    id: &'a str,
    presets: &'a [commands::PresetSummary],
    #[serde(rename = "presetsRevision")]
    presets_revision: u64,
}

fn serialize(
    snapshot: &LibrarySnapshot,
    catalog: String,
    presets: impl Fn(&std::path::Path) -> (u64, Vec<(uuid::Uuid, String)>),
) -> Listing {
    let sources = snapshot
        .sources
        .iter()
        .enumerate()
        .map(|(id, s)| {
            let kind = match s.kind {
                SourceKind::Folder => SourceType::Folder,
                SourceKind::Package { .. } => SourceType::Package,
                SourceKind::Skua { .. } => SourceType::Skua,
            };
            Source {
                id,
                name: &s.name,
                kind,
            }
        })
        .collect::<Vec<_>>();
    let entries = snapshot
        .entries
        .iter()
        .filter_map(|entry| {
            let id = &entry.remote.as_ref()?.id;
            let (presets_revision, presets) = presets(&entry.path);
            Some(Entry {
                id,
                name: &entry.name,
                source: entry.source,
                folder: entry.folder.as_deref(),
                description: entry.description.as_deref(),
                tags: &entry.tags,
                kind: if crate::packages::is_skua_script(&entry.path) {
                    ScriptKind::Skua
                } else {
                    ScriptKind::TypeScript
                },
                presets: presets
                    .into_iter()
                    .map(|(id, name)| commands::PresetSummary { id, name })
                    .collect(),
                presets_revision,
            })
        })
        .collect();
    let library = Library { sources, entries };
    let non_default_presets: Vec<_> = library
        .entries
        .iter()
        .filter(|entry| entry.presets_revision != 0 || !entry.presets.is_empty())
        .map(|entry| ScriptPresets {
            id: entry.id,
            presets: &entry.presets,
            presets_revision: entry.presets_revision,
        })
        .collect();
    Listing::new(
        serde_json::to_vec(&library)
            .expect("library serializes")
            .into(),
        catalog,
        serde_json::to_vec(&non_default_presets)
            .expect("presets serialize")
            .into(),
    )
}

pub(super) fn inputs(id: String, mut reply: Reply, cx: &mut App) {
    cx.spawn(async move |cx| {
        let result = tokio::select! {
            result = inspect(&id, cx) => result,
            () = reply.closed() => return,
        };
        if result == Err(Refusal::Script) {
            cx.update(|cx| ScriptCatalog::invalidate(cx));
        }
        let _ = reply.send(result);
    })
    .detach();
}

#[derive(Serialize)]
struct RunPreset {
    #[serde(flatten)]
    preset: script_inputs::Preset,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    replaced: Vec<String>,
}

#[derive(Serialize)]
struct ScriptInputs<'a> {
    fields: &'a [script_inputs::InputField],
    unread: bool,
    presets: Vec<RunPreset>,
    current: script_inputs::Values,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    replaced: Vec<String>,
    defaults: script_inputs::Values,
}

pub(super) async fn inspect(id: &str, cx: &mut gpui::AsyncApp) -> Result<Value, Refusal> {
    let (path, identity) = cx
        .update(|cx| ScriptCatalog::resolve_id(id, cx))
        .ok_or(Refusal::Script)?;
    let executor = cx.background_executor().clone();
    let unchanged = || {
        let path = path.clone();
        executor.spawn(async move { script_identity(&path) == Some(identity) })
    };
    if !unchanged().await {
        return Err(Refusal::Script);
    }
    let inputs = commands::inspect_script_inputs(path.clone(), cx).await;
    let result = executor.spawn(async move { run_inputs(inputs) }).await;
    if !unchanged().await {
        return Err(Refusal::Script);
    }
    cx.update(|cx| {
        if ScriptCatalog::resolve_id(id, cx) != Some((path, identity)) {
            return Err(Refusal::Script);
        }
        let (form, definition) = result?;
        ScriptCatalog::remember_inputs(id, definition, cx);
        Ok(form)
    })
}

fn run_inputs(
    inputs: ScriptInputsSnapshot,
) -> Result<(Value, Option<script_inputs::Definition>), Refusal> {
    match inputs {
        ScriptInputsSnapshot::Read {
            definition,
            unread,
            presets,
            mut current,
            defaults,
        } => {
            if let Some(reason) = &unread {
                tracing::warn!(%reason, "couldn't read the script's options");
            }
            let empty = script_inputs::Definition::new(Vec::new());
            let declared = definition.as_ref().unwrap_or(&empty);
            let presets = presets
                .into_iter()
                .map(|mut preset| RunPreset {
                    replaced: declared.recover_for_run(&mut preset.values),
                    preset,
                })
                .collect();
            let form = json!(ScriptInputs {
                fields: declared.fields(),
                unread: unread.is_some(),
                presets,
                replaced: declared.recover_for_run(&mut current),
                current,
                defaults,
            });
            Ok((form, definition))
        }
        ScriptInputsSnapshot::Broken(detail) => {
            tracing::warn!(%detail,"couldn't inspect the script");
            Err(Refusal::Broken)
        }
        ScriptInputsSnapshot::DotnetUnavailable(_) => Err(Refusal::DotnetUnavailable),
        ScriptInputsSnapshot::Unreadable => Err(Refusal::InputsUnreadable),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        time::{Duration, SystemTime},
    };

    use serde_json::Value;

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

    fn enqueue(cx: &mut App) -> oneshot::Receiver<Listing> {
        let (reply, result) = oneshot::channel();
        list(reply, cx);
        result
    }

    fn request(cx: &mut gpui::TestAppContext) -> Bytes {
        listing(cx).json
    }

    fn listing(cx: &mut gpui::TestAppContext) -> Listing {
        let mut result = cx.update(enqueue);
        cx.run_until_parked();
        result.try_recv().unwrap()
    }

    fn listed(json: &Bytes) -> Vec<Value> {
        let body: Value = serde_json::from_slice(json).unwrap();
        body["entries"].as_array().unwrap().clone()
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
        let rows = listed(&remote.try_recv().unwrap().json);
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
        assert_eq!(next.as_ptr(), pending.try_recv().unwrap().json.as_ptr());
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
        assert_eq!(
            listing.json.as_ptr(),
            after.try_recv().unwrap().json.as_ptr()
        );
        let rows = listed(&listing.json);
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
            crate::test_support::write(&root.join(path), text);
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
        let body: Value = serde_json::from_slice(&first).unwrap();
        assert!(!body.to_string().contains(root.to_str().unwrap()));
        assert_eq!(entries.len(), 6);
        assert_eq!(entries[0]["kind"], "typescript");
        assert_eq!(entries[1]["folder"], "farm");
        assert_eq!(entries[2]["kind"], "skua");
        for (index, name) in [(2, "added"), (3, "added"), (4, "Real"), (5, "Skua")] {
            assert_eq!(
                body["sources"][entries[index]["source"].as_u64().unwrap() as usize]["name"],
                name
            );
        }
        assert_eq!(entries[5]["name"], "Free Daily Boost");
        assert_eq!(entries[5]["folder"], "Dailies");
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
                assert!(library.entry(&path).is_some());
                assert!(library.id_for(&path).is_none());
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
    #[gpui::test]
    async fn inputs_and_listing_follow_saved_presets_and_reject_changed_files(
        cx: &mut gpui::TestAppContext,
    ) {
        let scripts = setup(cx, "remote-inputs");
        let path = scripts.join("hunt.ts");
        fs::write(
            &path,
            r#"export const inputs = { kills: { type: "number", label: "Kills", default: 3 } };
export default function* () {}"#,
        )
        .unwrap();
        cx.update(|cx| script_inputs::init(scripts.with_file_name("inputs"), cx));
        let first = listing(cx);
        let rows = listed(&first.json);
        let id = rows[0]["id"].as_str().unwrap();
        assert_eq!(rows[0]["presets"], json!([]));
        assert_eq!(&first.presets[..], b"[]");
        let created = rows[0]["presetsRevision"].as_u64().unwrap();
        cx.update(|cx| {
            script_inputs::edit(&path, cx, |inputs| {
                inputs.create("Daily", json!({"kills":7}).as_object().unwrap().clone());
            })
        });
        let next = listing(cx);
        assert_eq!(first.catalog, next.catalog);
        assert_ne!(first.etag, next.etag);
        let listing = listed(&next.json);
        assert_eq!(
            serde_json::from_slice::<Value>(&next.presets).unwrap(),
            json!([{"id":id, "presets":listing[0]["presets"], "presetsRevision":listing[0]["presetsRevision"]}])
        );
        assert_eq!(listing[0]["presets"][0]["name"], "Daily");
        assert!(listing[0]["presetsRevision"].as_u64().unwrap() > created);
        let inputs = inspect(id, &mut cx.to_async()).await.unwrap();
        assert_eq!(inputs["fields"][0]["kind"], "number");
        assert_eq!(inputs["defaults"]["kills"], 3);
        assert_eq!(
            inputs["presets"],
            json!([{"id": listing[0]["presets"][0]["id"], "name": "Daily", "values": {"kills": 7}}])
        );
        assert!(!inputs.to_string().contains(scripts.to_str().unwrap()));
        fs::write(&path, "export default function* () {}").unwrap();
        assert_eq!(inspect(id, &mut cx.to_async()).await, Err(Refusal::Script));
    }

    #[gpui::test]
    async fn run_inputs_recover_whole_fields_without_changing_saved_values(
        cx: &mut gpui::TestAppContext,
    ) {
        let scripts = setup(cx, "remote-stale-inputs");
        let path = scripts.join("hunt.ts");
        fs::write(&path, r#"export const inputs = {
            kills: { type: "number", label: "Kills", integer: true, max: 10, default: 5 },
            drops: { type: "select", label: "Drops", multiple: true, options: ["A", "B"], default: ["B"] },
            boss: { type: "string", label: "Boss", required: true }
        };"#).unwrap();
        let preset = json!({"kills": 99, "drops": ["gone", "A"], "boss": "Binky"});
        let current = json!({"kills": 2.5, "drops": ["A"], "boss": " "});
        cx.update(|cx| {
            script_inputs::init(scripts.with_file_name("inputs"), cx);
            script_inputs::edit(&path, cx, |inputs| {
                inputs.create("Daily", preset.as_object().unwrap().clone());
                inputs.current = current.as_object().unwrap().clone();
            });
        });
        let listing = listed(&request(cx));
        let inputs = inspect(listing[0]["id"].as_str().unwrap(), &mut cx.to_async())
            .await
            .unwrap();
        assert_eq!(inputs["current"], json!({"kills": 5, "drops": ["A"]}));
        assert_eq!(inputs["replaced"], json!(["kills", "boss"]));
        let daily = &inputs["presets"][0];
        assert_eq!(
            daily["values"],
            json!({"kills": 5, "drops": ["B"], "boss": "Binky"})
        );
        assert_eq!(daily["replaced"], json!(["kills", "drops"]));
        cx.update(|cx| {
            let saved = script_inputs::for_launch(&path, cx).unwrap();
            assert_eq!(&saved.current, current.as_object().unwrap());
            assert_eq!(&saved.presets[0].values, preset.as_object().unwrap());
        });
    }

    #[gpui::test]
    async fn a_skua_scripts_options_reach_the_page_and_run_with_its_values(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::{env, process::Command, thread};

        use crate::tabs::{
            access::{TabCommand, TabControls, TabHandle},
            registry::TabRegistry,
            script_log::ScriptLog,
            setup::DispatchOutcome,
        };

        // Skua's runtime and home are process-wide.
        const CHILD: &str = "MIRA_TEST_REMOTE_SKUA";
        if env::var_os(CHILD).is_none() {
            let status = Command::new(env::current_exe().unwrap())
                .args(["--exact", thread::current().name().unwrap()])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }

        struct Sent(gpui::Entity<ScriptLog>, Vec<TabCommand>);
        impl gpui::Global for Sent {}

        cx.executor().allow_parking();
        let scripts = setup(cx, "remote-skua");
        let root = scripts.parent().unwrap().to_owned();
        let skua = root.join("skua");
        fs::create_dir_all(&skua).unwrap();
        crate::scripting::fake_skua_runner(
            &root.join("Resources"),
            r#"#!/bin/sh
case "${7##*/}" in
    Slow.cs)
        : > "$MIRA_SKUA_DIR/started"
        /bin/sleep 30
        : > "$MIRA_SKUA_DIR/finished"
        exit 1 ;;
    Unread.cs)
        printf '{"ok":{"assembly":"Unread.dll","class":"Unread","options":{"fields":[],"unread":"Not ready (at %s)"}}}\n' "$7" ;;
    *)
        echo '{"ok":{"assembly":"Hunt.dll","class":"Hunt","options":{"fields":[{"key":"Count","label":"Count","kind":"integer","default":1},{"key":"Mode","label":"Mode","kind":"select","default":"Solo","options":["Solo","Army"]}]}}}' ;;
esac
"#,
        );
        crate::scripting::init_skua_runner(
            crate::packages::dotnet::init(
                &root.join("Resources"),
                root.join("private"),
                Default::default(),
                Default::default(),
            ),
            skua.clone(),
            root.join("packages"),
            root.join("cache"),
        );
        for name in ["Hunt", "Slow", "Unread"] {
            fs::write(
                scripts.join(name).with_extension("cs"),
                "public void ScriptMain(IScriptInterface bot) {}",
            )
            .unwrap();
        }
        let hunt = scripts.join("Hunt.cs");
        let saved = json!({"Count": 4}).as_object().unwrap().clone();
        cx.update(|cx| {
            script_inputs::init(root.join("inputs"), cx);
            script_inputs::save(&hunt, saved, cx);
        });
        let rows = listed(&request(cx));
        let id = |name: &str| {
            let row = rows.iter().find(|row| row["name"] == name).unwrap();
            row["id"].as_str().unwrap().to_owned()
        };
        let ask = |name: &str, cx: &mut gpui::TestAppContext| {
            let (reply, result) = oneshot::channel();
            cx.update(|cx| inputs(id(name), reply, cx));
            result
        };

        let abandoned = ask("Slow.cs", cx);
        let asked = std::time::Instant::now();
        while !skua.join("started").exists() {
            assert!(asked.elapsed() < Duration::from_secs(10));
            cx.run_until_parked();
            thread::sleep(Duration::from_millis(5));
        }
        drop(abandoned);
        let read = ask("Hunt.cs", cx);
        let read = read.await.unwrap().unwrap();
        assert!(!skua.join("finished").exists());
        assert_eq!(read["fields"][0]["kind"], "number");
        assert_eq!(read["fields"][1]["options"], json!(["Solo", "Army"]));
        assert_eq!(read["unread"], false);
        assert_eq!(read["current"], json!({"Count": 4}));
        assert_eq!(read["defaults"], json!({"Count": 1, "Mode": "Solo"}));

        let unread = ask("Unread.cs", cx);
        let unread = unread.await.unwrap().unwrap();
        assert_eq!(unread["unread"], true);
        assert_eq!(unread["fields"], json!([]));
        assert!(!unread.to_string().contains(scripts.to_str().unwrap()));

        cx.update(|cx| {
            let log = cx.new(ScriptLog::new);
            cx.set_global(Sent(log, vec![]));
            TabRegistry::bind_commands(
                |_, _| Task::ready(DispatchOutcome::Reached),
                |_, cx| {
                    let controls = TabControls {
                        revision: 1,
                        run: true,
                        replace: true,
                        stop: true,
                        login: true,
                    };
                    let log = cx.global::<Sent>().0.clone();
                    Some(TabHandle::test(controls, log, |command, cx| {
                        cx.global_mut::<Sent>().1.push(command);
                        true
                    }))
                },
                |_, _| {},
                cx,
            );
        });
        let run = |values: Value| {
            let mut app = cx.to_async();
            let script = commands::ScriptRef::CatalogId(id("Hunt.cs"));
            let values = values.as_object().unwrap().clone();
            async move {
                commands::run_script(
                    commands::ScriptTarget::Tab(1),
                    commands::RunMode::Run,
                    script,
                    commands::RunInputs::Overrides(values),
                    &mut app,
                )
                .await
            }
        };
        assert_eq!(
            run(json!({"Count": "two"})).await,
            Err(commands::TabRefusal::Inputs)
        );
        assert_eq!(run(json!({"Count": 9})).await, Ok(()));
        cx.update(|cx| {
            let [TabCommand::Run(launch)] = cx.global::<Sent>().1.as_slice() else {
                panic!()
            };
            assert_eq!(launch.entry, hunt);
            let ran = json!({"Count": 9, "Mode": "Solo"});
            assert_eq!(
                launch.inputs,
                script_inputs::Supplied::Values(ran.as_object().unwrap().clone())
            );
        });
        fs::remove_dir_all(root).unwrap();
    }
}
