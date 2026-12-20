use std::{
    collections::HashMap,
    fs,
    hash::{BuildHasher as _, RandomState},
    iter,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use gpui::{App, AppContext as _, Task};
use hyper::body::Bytes;
use serde::Serialize;
use tokio::sync::oneshot;

use super::RemoteService;
use crate::scripting::catalog::runnable_scripts;

const LISTING_TTL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Identity {
    device: u64,
    inode: u64,
    size: u64,
    modified: Option<SystemTime>,
}

pub(super) fn identity(path: &Path) -> Option<Identity> {
    let metadata = fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)?;
    Some(Identity {
        device: metadata.dev(),
        inode: metadata.ino(),
        size: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

#[derive(Clone, Default, PartialEq)]
struct Roots {
    built_in: PathBuf,
    added: Vec<PathBuf>,
    packages: PathBuf,
    skua: PathBuf,
}

impl Roots {
    fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        iter::once(&self.built_in)
            .chain(&self.added)
            .chain([&self.packages, &self.skua])
    }
}

fn roots(cx: &App) -> Option<Roots> {
    let remote = cx.try_global::<RemoteService>()?;
    let packages = crate::packages::packages(cx).read(cx);
    Some(Roots {
        built_in: remote.scripts.clone(),
        added: crate::settings::script_folders(cx).to_vec(),
        packages: packages.root().to_owned(),
        skua: packages.skua_scripts(),
    })
}

pub(super) struct Listing {
    pub(super) json: Bytes,
    roots: Roots,
    modified: Vec<Option<SystemTime>>,
    expires: Instant,
    scripts: HashMap<String, (PathBuf, Identity)>,
}

#[cfg(test)]
impl Listing {
    pub(super) fn fake(json: &'static str) -> Self {
        Self {
            json: Bytes::from_static(json.as_bytes()),
            roots: Roots::default(),
            modified: vec![],
            expires: Instant::now(),
            scripts: HashMap::new(),
        }
    }
}

#[cfg(test)]
pub(super) fn list_only(script: &Path, cx: &mut App) -> String {
    let id = script.display().to_string();
    let listing = Listing {
        json: Bytes::new(),
        roots: roots(cx).expect("the remote is set up"),
        modified: vec![],
        expires: Instant::now(),
        scripts: HashMap::from([(
            id.clone(),
            (
                script.to_owned(),
                identity(script).expect("the script exists"),
            ),
        )]),
    };
    with_catalog(cx, |catalog| catalog.latest = Some(Arc::new(listing)))
        .expect("the remote is serving");
    id
}

#[derive(Default)]
pub(super) struct Catalog {
    key: RandomState,
    latest: Option<Arc<Listing>>,
    waiting: Vec<oneshot::Sender<Arc<Listing>>>,
    scan: Option<Task<()>>,
}

fn with_catalog<R>(cx: &mut App, f: impl FnOnce(&mut Catalog) -> R) -> Option<R> {
    if !cx.has_global::<RemoteService>() {
        return None;
    }
    let running = cx.global_mut::<RemoteService>().running.as_mut()?;
    Some(f(&mut running.catalog))
}

pub(super) fn list(reply: oneshot::Sender<Arc<Listing>>, cx: &mut App) {
    let Some(roots) = roots(cx) else {
        return;
    };
    let now = cx.background_executor().now();
    let request = with_catalog(cx, |catalog| {
        catalog.waiting.push(reply);
        catalog.scan.is_none().then(|| {
            let cached = catalog
                .latest
                .as_ref()
                .filter(|listing| listing.roots == roots && now < listing.expires);
            (catalog.key.clone(), cached.cloned())
        })
    });
    let Some(Some((key, cached))) = request else {
        return;
    };
    let scanned = cx.background_spawn(async move {
        let modified = roots
            .paths()
            .map(|path| fs::metadata(path).and_then(|m| m.modified()).ok())
            .collect();
        if let Some(listing) = cached
            && listing.modified == modified
        {
            return listing;
        }
        Arc::new(scan(&key, roots, modified, now + LISTING_TTL))
    });
    let task = cx.spawn(async move |cx| {
        let listing = scanned.await;
        cx.update(|cx| {
            with_catalog(cx, |catalog| {
                catalog.scan = None;
                catalog.latest = Some(listing.clone());
                for reply in catalog.waiting.drain(..) {
                    let _ = reply.send(listing.clone());
                }
            })
        });
    });
    with_catalog(cx, |catalog| catalog.scan = Some(task));
}

pub(super) fn find(id: &str, cx: &mut App) -> Option<(PathBuf, Identity)> {
    let current = roots(cx)?;
    with_catalog(cx, |catalog| {
        let latest = catalog
            .latest
            .as_ref()
            .filter(|latest| latest.roots == current)?;
        latest.scripts.get(id).cloned()
    })
    .flatten()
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

fn scan(
    key: &RandomState,
    roots: Roots,
    modified: Vec<Option<SystemTime>>,
    expires: Instant,
) -> Listing {
    let real: Vec<PathBuf> = roots
        .paths()
        .filter_map(|root| fs::canonicalize(root).ok())
        .collect();
    let listed: Vec<_> =
        runnable_scripts(&roots.built_in, &roots.added, &roots.packages, &roots.skua)
            .filter(|listed| {
                fs::canonicalize(&listed.path)
                    .is_ok_and(|path| real.iter().any(|root| path.starts_with(root)))
            })
            .filter_map(|listed| {
                let identity = identity(&listed.path)?;
                let id = format!("{:016x}", key.hash_one((&listed.path, identity)));
                Some((id, identity, listed))
            })
            .collect();
    let json = serde_json::to_vec(&Body {
        scripts: listed
            .iter()
            .map(|(id, _, listed)| Script {
                id,
                name: &listed.name,
                folder: listed.folder.as_deref(),
                source: listed.source.as_deref(),
            })
            .collect(),
    })
    .expect("the catalog serializes");
    Listing {
        json: Bytes::from(json),
        roots,
        modified,
        expires,
        scripts: listed
            .into_iter()
            .map(|(id, identity, listed)| (id, (listed.path, identity)))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{Value, json};

    use super::*;

    #[gpui::test]
    fn consecutive_lists_reuse_the_scan_until_a_root_changes_or_the_listing_expires(
        cx: &mut gpui::TestAppContext,
    ) {
        let root = crate::test_support::scratch("remote-catalog-cache");
        let scripts = root.join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        let script = scripts.join("hunt.ts");
        fs::write(&script, "export default function* () {}").unwrap();
        cx.update(|cx| {
            crate::settings::init(root.join("settings.json"), cx);
            crate::packages::init_against(
                String::new(),
                root.join("packages"),
                root.join("skua"),
                cx,
            );
            crate::remote::fake(&root, &[], Some(crate::remote::Reach::Checking), None, cx);
        });
        let request = |cx: &mut gpui::TestAppContext| {
            let (reply, mut result) = oneshot::channel();
            cx.update(|cx| list(reply, cx));
            cx.run_until_parked();
            result.try_recv().unwrap()
        };
        let first = request(cx);
        assert_eq!(first.scripts.len(), 1);
        assert!(Arc::ptr_eq(&first, &request(cx)));

        fs::write(scripts.join("daily.ts"), "export default function* () {}").unwrap();
        fs::File::open(&scripts)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        let added = request(cx);
        assert_eq!(added.scripts.len(), 2);

        fs::write(script, "export default function* () { yield; }").unwrap();
        cx.executor().advance_clock(LISTING_TTL);
        let edited = request(cx);
        assert_ne!(added.json, edited.json);
    }

    #[test]
    fn the_catalog_lists_library_scripts_under_its_roots_with_ids_bound_to_each_file() {
        let root = crate::test_support::scratch("remote-catalog");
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
        let key = RandomState::new();
        let scan = || {
            let roots = Roots {
                built_in: built_in.clone(),
                added: vec![added.clone()],
                packages: packages.clone(),
                skua: root.join("skua/Scripts"),
            };
            scan(&key, roots, vec![], Instant::now())
        };
        let listed = |listing: &Listing| -> Vec<Value> {
            let body: Value = serde_json::from_slice(&listing.json).unwrap();
            body["scripts"].as_array().unwrap().clone()
        };
        let id = |entry: &Value| entry["id"].as_str().unwrap().to_owned();

        let first = scan();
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
        assert_eq!(first.scripts[&id(&entries[0])].0, built_in.join("hunt.ts"));
        assert_eq!(first.scripts[&id(&entries[2])].0, added.join("Bot.cs"));
        assert_eq!(
            first.scripts[&id(&entries[5])].0,
            root.join("skua/Scripts/Dailies/Boost.cs")
        );

        let again = listed(&scan());
        assert_eq!(
            again.iter().map(id).collect::<Vec<_>>(),
            entries.iter().map(id).collect::<Vec<_>>()
        );

        fs::write(
            built_in.join("hunt.ts"),
            "export default function* () { yield; }",
        )
        .unwrap();
        let edited = listed(&scan());
        assert_ne!(id(&edited[0]), id(&entries[0]));
        assert_eq!(id(&edited[1]), id(&entries[1]));
    }
}
