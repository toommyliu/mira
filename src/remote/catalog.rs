use std::{
    collections::HashMap,
    fs,
    hash::{BuildHasher as _, RandomState},
    iter,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use gpui::{App, AppContext as _, SharedString, Task};
use hyper::body::Bytes;
use serde::Serialize;
use tokio::sync::oneshot;

use super::Remote;
use crate::ruffle_view;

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
}

fn roots(cx: &App) -> Option<Roots> {
    Some(Roots {
        built_in: cx.try_global::<Remote>()?.scripts.clone(),
        added: crate::settings::script_folders(cx).to_vec(),
        packages: crate::packages::packages(cx).read(cx).root().to_owned(),
    })
}

pub(super) struct Listing {
    pub(super) json: Bytes,
    roots: Roots,
    scripts: HashMap<String, (PathBuf, Identity)>,
    local: Vec<Local>,
}

#[derive(Serialize)]
struct Local {
    name: SharedString,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder: Option<SharedString>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<SharedString>,
    path: PathBuf,
}

#[cfg(test)]
impl Listing {
    pub(super) fn fake(json: &'static str) -> Self {
        Self {
            json: Bytes::from_static(json.as_bytes()),
            roots: Roots::default(),
            scripts: HashMap::new(),
            local: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    key: RandomState,
    latest: Option<Arc<Listing>>,
    waiting: Vec<oneshot::Sender<Arc<Listing>>>,
    scan: Option<Task<()>>,
}

fn with_catalog<R>(cx: &mut App, f: impl FnOnce(&mut Catalog) -> R) -> Option<R> {
    if !cx.has_global::<Remote>() {
        return None;
    }
    let server = cx.global_mut::<Remote>().server.as_mut()?;
    Some(f(&mut server.catalog))
}

pub(super) fn list(reply: oneshot::Sender<Arc<Listing>>, cx: &mut App) {
    let Some(roots) = roots(cx) else {
        return;
    };
    let key = with_catalog(cx, |catalog| {
        catalog.waiting.push(reply);
        catalog.scan.is_none().then(|| catalog.key.clone())
    });
    let Some(Some(key)) = key else {
        return;
    };
    let scanned = cx.background_spawn(async move { scan(&key, roots) });
    let task = cx.spawn(async move |cx| {
        let listing = Arc::new(scanned.await);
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

pub(super) fn list_local(reply: oneshot::Sender<Bytes>, cx: &mut App) {
    let skua = crate::packages::packages(cx).read(cx).skua_scripts();
    let (listed, got) = oneshot::channel();
    list(listed, cx);
    cx.spawn(async move |cx| {
        let Ok(listing) = got.await else {
            return;
        };
        let json = cx
            .background_spawn(async move { local_json(&listing, &skua) })
            .await;
        let _ = reply.send(json);
    })
    .detach();
}

fn local_json(listing: &Listing, skua: &Path) -> Bytes {
    let skua_scripts: Vec<Local> = crate::scripting::skua_ready()
        .ok()
        .and_then(|()| crate::packages::skua_listed(skua).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|listed| Local {
            name: listed.name.into(),
            folder: listed
                .path
                .split_last()
                .map(|(folder, _)| SharedString::from(folder.as_str().to_owned()))
                .filter(|folder| !folder.is_empty()),
            source: Some(crate::packages::SKUA_NAME.into()),
            path: skua.join(listed.path.as_str()),
        })
        .collect();
    #[derive(Serialize)]
    struct Body<'a> {
        scripts: Vec<&'a Local>,
    }
    let body = Body {
        scripts: listing.local.iter().chain(&skua_scripts).collect(),
    };
    Bytes::from(serde_json::to_vec(&body).expect("the catalog serializes"))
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

fn scan(key: &RandomState, roots: Roots) -> Listing {
    let real: Vec<PathBuf> = iter::once(&roots.built_in)
        .chain(&roots.added)
        .chain(iter::once(&roots.packages))
        .filter_map(|root| fs::canonicalize(root).ok())
        .collect();
    let listed: Vec<_> =
        ruffle_view::runnable_scripts(&roots.built_in, &roots.added, &roots.packages)
            .into_iter()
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
    let local = listed
        .iter()
        .map(|(_, _, listed)| Local {
            name: listed.name.clone(),
            folder: listed.folder.clone(),
            source: listed.source.clone(),
            path: listed.path.clone(),
        })
        .collect();
    Listing {
        json: Bytes::from(json),
        roots,
        scripts: listed
            .into_iter()
            .map(|(id, identity, listed)| (id, (listed.path, identity)))
            .collect(),
        local,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn the_catalog_lists_mira_scripts_under_its_roots_with_ids_bound_to_each_file() {
        let root = crate::storyboard::scratch("remote-catalog");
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
            };
            scan(&key, roots)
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
                json!({"name": "quest.js", "source": "added"}),
                json!({"name": "daily.ts", "source": "Real"}),
            ]
        );
        assert_eq!(first.scripts[&id(&entries[0])].0, built_in.join("hunt.ts"));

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
