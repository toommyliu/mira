use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs,
    hash::{BuildHasher as _, RandomState},
    iter,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, Global, SharedString, Task};

use crate::{
    packages::{self, COLLECTIONS},
    script_inputs::{Definition, Values},
    scripting::catalog::{CatalogEntry, ScriptSource, SourceKind, file_name, read_name, scan_all},
    settings,
};

const LISTING_TTL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScriptIdentity {
    device: u64,
    inode: u64,
    size: u64,
    modified: Option<SystemTime>,
}

pub(crate) fn script_identity(path: &Path) -> Option<ScriptIdentity> {
    let metadata = fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)?;
    Some(ScriptIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        size: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

#[derive(PartialEq)]
struct Roots {
    built_in: PathBuf,
    added: Vec<PathBuf>,
    packages: PathBuf,
    skua: PathBuf,
}

impl Roots {
    fn current(cx: &App) -> Self {
        let packages = packages::packages(cx).read(cx);
        Self {
            built_in: cx.global::<ScriptCatalog>().built_in.clone(),
            added: settings::script_folders(cx).to_vec(),
            packages: packages.root().to_owned(),
            skua: packages.skua_home().to_owned(),
        }
    }

    fn paths(&self) -> impl Iterator<Item = PathBuf> {
        iter::once(&self.built_in)
            .chain(&self.added)
            .chain([&self.packages])
            .cloned()
            .chain(COLLECTIONS.map(|collection| self.skua.join(collection.folder)))
    }
}

#[derive(PartialEq)]
pub(crate) struct RemoteScriptId {
    pub(crate) id: String,
    identity: ScriptIdentity,
}

#[derive(PartialEq)]
pub(crate) struct LibraryEntry {
    pub(crate) path: PathBuf,
    pub(crate) name: SharedString,
    pub(crate) description: Option<SharedString>,
    pub(crate) tags: Vec<SharedString>,
    pub(crate) folder: Option<SharedString>,
    pub(crate) source: Option<usize>,
    pub(crate) remote: Option<RemoteScriptId>,
    searched: String,
}

impl From<CatalogEntry> for LibraryEntry {
    fn from(entry: CatalogEntry) -> Self {
        let file = file_name(&entry.path);
        let searched = [entry.name.as_str(), file.as_str()]
            .into_iter()
            .chain(entry.folder.as_deref())
            .chain(entry.description.as_deref())
            .chain(entry.tags.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase();
        Self {
            path: entry.path,
            name: entry.name.into(),
            description: entry.description.map(Into::into),
            tags: entry.tags.into_iter().map(Into::into).collect(),
            folder: entry.folder.map(Into::into),
            source: entry.source,
            remote: None,
            searched,
        }
    }
}

impl LibraryEntry {
    pub(crate) fn matches(&self, query: &str) -> bool {
        self.searched.contains(query)
    }
}

pub(crate) struct LibrarySnapshot {
    roots: Roots,
    invalidation: u64,
    modified: Vec<Option<SystemTime>>,
    expires: Instant,
    pub(crate) sources: Vec<ScriptSource>,
    pub(crate) entries: Vec<LibraryEntry>,
    pub(crate) importable: Vec<(String, PathBuf)>,
    by_id: HashMap<String, usize>,
    by_path: HashMap<PathBuf, usize>,
}

impl LibrarySnapshot {
    pub(crate) fn entry(&self, path: &Path) -> Option<&LibraryEntry> {
        Some(&self.entries[*self.by_path.get(path)?])
    }

    pub(crate) fn id_for(&self, path: &Path) -> Option<&str> {
        Some(&self.entry(path)?.remote.as_ref()?.id)
    }

    pub(crate) fn type_folders(&self) -> impl Iterator<Item = &Path> {
        iter::once(&self.roots.built_in)
            .chain(&self.roots.added)
            .chain(
                self.sources
                    .iter()
                    .filter(|source| matches!(source.kind, SourceKind::Package { .. }))
                    .map(|source| &source.root),
            )
            .map(PathBuf::as_path)
    }

    fn scan(
        roots: Roots,
        invalidation: u64,
        key: RandomState,
        cached: Option<&Arc<Self>>,
        now: Instant,
    ) -> Arc<Self> {
        let modified = roots
            .paths()
            .map(|path| fs::metadata(path).and_then(|m| m.modified()).ok())
            .collect();
        if let Some(snapshot) = cached
            && snapshot.modified == modified
        {
            return snapshot.clone();
        }
        let real: Vec<_> = roots
            .paths()
            .filter_map(|root| fs::canonicalize(root).ok())
            .collect();
        let library = scan_all(&roots.built_in, &roots.added, &roots.packages, &roots.skua);
        let mut by_path = HashMap::with_capacity(library.entries.len());
        let mut by_id = HashMap::with_capacity(library.entries.len());
        let entries = library
            .entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut entry = LibraryEntry::from(entry);
                by_path.entry(entry.path.clone()).or_insert(index);
                if fs::canonicalize(&entry.path)
                    .is_ok_and(|path| real.iter().any(|root| path.starts_with(root)))
                    && let Some(identity) = script_identity(&entry.path)
                {
                    let id = format!("{:016x}", key.hash_one((&entry.path, identity)));
                    by_id.insert(id.clone(), index);
                    entry.remote = Some(RemoteScriptId { id, identity });
                }
                entry
            })
            .collect();
        Arc::new(Self {
            roots,
            invalidation,
            modified,
            expires: now + LISTING_TTL,
            sources: library.sources,
            entries,
            importable: library.importable,
            by_id,
            by_path,
        })
    }
}

pub(crate) type Scan = Shared<Task<Arc<LibrarySnapshot>>>;

#[derive(Default)]
struct CachedName {
    revision: u64,
    name: Option<SharedString>,
}

#[derive(Default)]
pub(crate) struct ScriptCatalog {
    built_in: PathBuf,
    key: RandomState,
    latest: RefCell<Option<Arc<LibrarySnapshot>>>,
    pending: RefCell<Option<Scan>>,
    refresh_requested: Cell<bool>,
    invalidation: Cell<u64>,
    revision: Cell<u64>,
    names: RefCell<HashMap<PathBuf, CachedName>>,
    names_generation: Cell<u64>,
    listing_generation: Cell<u64>,
    inspected: RefCell<HashMap<String, Option<Definition>>>,
}

impl Global for ScriptCatalog {}

impl ScriptCatalog {
    pub(crate) fn new(built_in: PathBuf) -> Self {
        Self {
            built_in,
            ..Self::default()
        }
    }

    pub(super) fn names_generation(cx: &App) -> u64 {
        cx.try_global::<Self>()
            .map_or(0, |catalog| catalog.names_generation.get())
    }

    pub(crate) fn listing_generation(cx: &App) -> u64 {
        cx.try_global::<Self>()
            .map_or(0, |catalog| catalog.listing_generation.get())
    }

    pub(crate) fn latest(cx: &App) -> Option<Arc<LibrarySnapshot>> {
        cx.global::<Self>().latest.borrow().clone()
    }

    pub(crate) fn is_current(snapshot: &Arc<LibrarySnapshot>, cx: &App) -> bool {
        let catalog = cx.global::<Self>();
        snapshot.invalidation == catalog.invalidation.get()
            && catalog
                .latest
                .borrow()
                .as_ref()
                .is_some_and(|latest| Arc::ptr_eq(latest, snapshot))
            && snapshot.roots == Roots::current(cx)
    }

    pub(crate) fn resolve_id(id: &str, cx: &App) -> Option<(PathBuf, ScriptIdentity)> {
        let snapshot = Self::latest(cx)?;
        if snapshot.roots != Roots::current(cx) {
            return None;
        }
        let entry = &snapshot.entries[*snapshot.by_id.get(id)?];
        Some((entry.path.clone(), entry.remote.as_ref()?.identity))
    }

    pub(crate) fn remember_inputs(id: &str, definition: Option<Definition>, cx: &App) {
        cx.global::<Self>()
            .inspected
            .borrow_mut()
            .insert(id.to_owned(), definition);
    }

    // A preview can run on every edit. Only inspect the script when loading the form or starting it.
    pub(crate) fn preview_values(id: &str, values: Values, cx: &App) -> Option<Values> {
        let inspected = cx.global::<Self>().inspected.borrow();
        match inspected.get(id)? {
            Some(definition) => definition.resolve(&values).ok(),
            None => Some(values),
        }
    }

    pub(crate) fn invalidate(cx: &App) {
        let invalidation = &cx.global::<Self>().invalidation;
        invalidation.set(invalidation.get() + 1);
    }

    pub(crate) fn refresh(cx: &mut App) -> Scan {
        cx.global::<Self>().refresh_requested.set(true);
        Self::ensure_fresh(cx)
    }

    pub(crate) fn ensure_fresh(cx: &mut App) -> Scan {
        if let Some(scan) = &*cx.global::<Self>().pending.borrow() {
            return scan.clone();
        }
        let mut work = Self::start(cx);
        let scan = cx
            .spawn(async move |cx| {
                loop {
                    let (revision, snapshot, changed) = work.await;
                    let retry = cx.update(|cx| {
                        let catalog = cx.global::<Self>();
                        let reused = catalog
                            .latest
                            .borrow()
                            .as_ref()
                            .is_some_and(|last| Arc::ptr_eq(last, &snapshot));
                        if snapshot.invalidation != catalog.invalidation.get()
                            || snapshot.roots != Roots::current(cx)
                            || catalog.refresh_requested.get()
                            || (reused && cx.background_executor().now() >= snapshot.expires)
                        {
                            return Some(Self::start(cx));
                        }
                        catalog.pending.take();
                        if !reused {
                            catalog.latest.replace(Some(snapshot.clone()));
                            if changed {
                                catalog
                                    .inspected
                                    .borrow_mut()
                                    .retain(|id, _| snapshot.by_id.contains_key(id));
                                catalog
                                    .listing_generation
                                    .set(catalog.listing_generation.get() + 1);
                            }
                            let names = snapshot
                                .entries
                                .iter()
                                .map(|entry| (entry.path.clone(), entry.name.clone()));
                            if learn_at(revision, names, cx) || changed {
                                cx.global_mut::<Self>();
                            }
                        }
                        None
                    });
                    let Some(next) = retry else { return snapshot };
                    work = next;
                }
            })
            .shared();
        cx.global::<Self>().pending.replace(Some(scan.clone()));
        scan
    }

    fn start(cx: &App) -> Task<(u64, Arc<LibrarySnapshot>, bool)> {
        let roots = Roots::current(cx);
        let now = cx.background_executor().now();
        let catalog = cx.global::<Self>();
        let reuse = !catalog.refresh_requested.take();
        let invalidation = catalog.invalidation.get();
        let previous = Self::latest(cx);
        let key = catalog.key.clone();
        let revision = catalog.next_revision();
        cx.background_executor().spawn(async move {
            let cached = previous.as_ref().filter(|last| {
                reuse
                    && last.invalidation == invalidation
                    && last.roots == roots
                    && now < last.expires
            });
            let snapshot = LibrarySnapshot::scan(roots, invalidation, key, cached, now);
            let changed = previous.as_ref().is_none_or(|last| {
                !Arc::ptr_eq(last, &snapshot)
                    && (last.entries != snapshot.entries
                        || last.sources != snapshot.sources
                        || last.importable != snapshot.importable)
            });
            (revision, snapshot, changed)
        })
    }

    #[cfg(test)]
    pub(crate) fn list_only(path: &Path, cx: &mut App) -> String {
        let id = path.display().to_string();
        let mut entry = LibraryEntry::from(CatalogEntry {
            path: path.to_owned(),
            name: file_name(path),
            description: None,
            tags: vec![],
            folder: None,
            source: None,
        });
        entry.remote = Some(RemoteScriptId {
            id: id.clone(),
            identity: script_identity(path).unwrap(),
        });
        let snapshot = LibrarySnapshot {
            roots: Roots::current(cx),
            invalidation: cx.global::<Self>().invalidation.get(),
            modified: vec![],
            expires: cx.background_executor().now(),
            sources: vec![],
            entries: vec![entry],
            importable: vec![],
            by_path: HashMap::from([(path.to_owned(), 0)]),
            by_id: HashMap::from([(id.clone(), 0)]),
        };
        cx.global_mut::<Self>()
            .latest
            .replace(Some(Arc::new(snapshot)));
        id
    }

    #[cfg(test)]
    pub(crate) fn keep_loading(cx: &mut App) {
        let scan = cx
            .background_executor()
            .spawn(std::future::pending())
            .shared();
        cx.set_global(Self {
            pending: RefCell::new(Some(scan)),
            ..Self::default()
        });
    }

    #[cfg(test)]
    pub(crate) fn supply(sources: Vec<ScriptSource>, entries: Vec<CatalogEntry>, cx: &mut App) {
        let mut by_path = HashMap::new();
        let names: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                by_path.entry(entry.path.clone()).or_insert(index);
                (entry.path.clone(), entry.name.clone().into())
            })
            .collect();
        let empty = PathBuf::new;
        let snapshot = Arc::new(LibrarySnapshot {
            roots: Roots {
                built_in: empty(),
                added: vec![],
                packages: empty(),
                skua: empty(),
            },
            invalidation: cx.global::<Self>().invalidation.get(),
            modified: vec![],
            expires: cx.background_executor().now(),
            sources,
            entries: entries.into_iter().map(LibraryEntry::from).collect(),
            importable: vec![],
            by_id: HashMap::new(),
            by_path,
        });
        let catalog = cx.global_mut::<Self>();
        catalog.latest.replace(Some(snapshot.clone()));
        catalog
            .pending
            .replace(Some(Task::ready(snapshot).shared()));
        let revision = catalog.next_revision();
        publish_names(revision, names, cx);
    }

    fn next_revision(&self) -> u64 {
        let next = self.revision.get() + 1;
        self.revision.set(next);
        next
    }
}

pub(crate) fn name(path: &Path, cx: &App) -> SharedString {
    if let Some(catalog) = cx.try_global::<ScriptCatalog>() {
        if let Some(cached) = catalog.names.borrow().get(path) {
            return cached
                .name
                .clone()
                .unwrap_or_else(|| file_name(path).into());
        }
        refresh_name(path, cx);
    }
    file_name(path).into()
}

pub(crate) fn refresh_name(path: &Path, cx: &App) {
    if packages::is_skua_script(path) {
        return;
    }
    let entry = path.to_owned();
    let read_path = entry.clone();
    resolve(entry, async move { read_name(&read_path).into() }, cx);
}

fn learn_at(
    revision: u64,
    names: impl IntoIterator<Item = (PathBuf, SharedString)>,
    cx: &App,
) -> bool {
    let catalog = cx.global::<ScriptCatalog>();
    let final_names: HashMap<PathBuf, SharedString> = names.into_iter().collect();
    let mut known = catalog.names.borrow_mut();
    let mut changed = false;
    for (path, name) in final_names {
        let cached = known.entry(path).or_default();
        if cached.revision > revision {
            continue;
        }
        cached.revision = revision;
        if cached.name.as_ref() != Some(&name) {
            cached.name = Some(name);
            changed = true;
        }
    }
    if changed {
        catalog
            .names_generation
            .set(catalog.names_generation.get() + 1);
    }
    changed
}

fn publish_names(
    revision: u64,
    names: impl IntoIterator<Item = (PathBuf, SharedString)>,
    cx: &mut App,
) {
    if learn_at(revision, names, cx) {
        cx.global_mut::<ScriptCatalog>();
    }
}

fn resolve(path: PathBuf, read: impl Future<Output = SharedString> + Send + 'static, cx: &App) {
    let Some(catalog) = cx.try_global::<ScriptCatalog>() else {
        return;
    };
    let revision = catalog.next_revision();
    catalog.names.borrow_mut().entry(path.clone()).or_default();
    let read = cx.background_executor().spawn(read);
    cx.spawn(async move |cx| {
        let name = read.await;
        cx.update(|cx| publish_names(revision, [(path, name)], cx));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs, rc::Rc};

    use super::*;

    fn learn(names: impl IntoIterator<Item = (PathBuf, SharedString)>, cx: &mut App) {
        let revision = cx.global::<ScriptCatalog>().next_revision();
        publish_names(revision, names, cx);
    }

    fn catalog(source: &str, cx: &mut gpui::TestAppContext) -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let scripts = root.join("scripts");
        fs::create_dir(&scripts).unwrap();
        let path = scripts.join("hunt.ts");
        fs::write(&path, source).unwrap();
        cx.update(|cx| {
            cx.set_global(ScriptCatalog::new(scripts));
            crate::settings::init(root.join("settings.json"), cx);
            packages::init_against(String::new(), root.join("packages"), root.join("skua"), cx);
        });
        (folder, path)
    }

    fn count_changes(cx: &mut gpui::TestAppContext) -> (Rc<Cell<usize>>, gpui::Subscription) {
        let changes = Rc::new(Cell::new(0));
        let seen = changes.clone();
        let watch =
            cx.update(|cx| cx.observe_global::<ScriptCatalog>(move |_| seen.set(seen.get() + 1)));
        (changes, watch)
    }

    #[gpui::test]
    fn refresh_only_notifies_on_changes_and_rejects_invalidated_snapshots(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_folder, path) = catalog("", cx);
        let (changes, _watch) = count_changes(cx);
        for _ in 0..2 {
            cx.update(|cx| drop(ScriptCatalog::refresh(cx)));
            cx.run_until_parked();
            assert_eq!(changes.get(), 1);
        }
        fs::write(&path, "export default function* () {}").unwrap();
        cx.update(|cx| {
            let previous = ScriptCatalog::latest(cx).unwrap();
            assert!(ScriptCatalog::is_current(&previous, cx));
            ScriptCatalog::invalidate(cx);
            drop(ScriptCatalog::ensure_fresh(cx));
            assert!(!ScriptCatalog::is_current(&previous, cx));
        });
        cx.run_until_parked();
        assert_eq!(changes.get(), 2);
    }

    #[gpui::test]
    fn skua_and_ultraslw_scripts_have_ids_and_follow_changes(cx: &mut gpui::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let commit = "1".repeat(40);
        let receipt = |repository, owner, repo, branch| {
            serde_json::json!({
                "repository": repository, "owner": owner, "repo": repo, "path": "",
                "branch": branch, "commit": commit, "tree": commit, "files": {},
            })
            .to_string()
        };
        let main = "public void ScriptMain(IScriptInterface bot) {}";
        let write = |path: &str, text: &str| {
            let path = root.join("skua").join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        };
        write(
            "Scripts/.mira-install.json",
            &receipt(1, "auqw", "Scripts", "Skua"),
        );
        write(
            "Scripts/scripts.json",
            r#"[{"name":"Boost","path":"Boost.cs"}]"#,
        );
        let boost = write("Scripts/Boost.cs", main);
        write(
            "UltrasLW/.mira-install.json",
            &receipt(2, "l0newolf12", "UltrasLW", "main"),
        );
        let dage = write("UltrasLW/UltraDage_LW.cs", main);
        cx.update(|cx| {
            cx.set_global(ScriptCatalog::new(root.join("scripts")));
            crate::settings::init(root.join("settings.json"), cx);
            packages::init_against(String::new(), root.join("packages"), root.join("skua"), cx);
        });
        let listed = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| drop(ScriptCatalog::refresh(cx)));
            cx.run_until_parked();
            cx.update(|cx| {
                let snapshot = ScriptCatalog::latest(cx).unwrap();
                let ids = snapshot.entries.iter().map(|entry| &entry.remote);
                ids.map(|remote| ScriptCatalog::resolve_id(&remote.as_ref().unwrap().id, cx))
                    .map(|resolved| resolved.unwrap().0)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(listed(cx), [boost.clone(), dage.clone()]);
        let warden = write("UltrasLW/UltraWarden_LW.cs", main);
        assert_eq!(listed(cx), [boost, dage, warden]);
    }

    #[gpui::test]
    fn a_refresh_during_a_full_scan_rescans_after_it_finishes(cx: &mut gpui::TestAppContext) {
        let (_folder, path) = catalog("export const meta = { name: 'Old' };", cx);

        cx.update(|cx| drop(ScriptCatalog::ensure_fresh(cx)));
        let dispatcher = cx.executor().dispatcher().as_test().unwrap().clone();
        while dispatcher.tick(true) {}
        assert!(cx.update(|cx| ScriptCatalog::latest(cx)).is_none());
        fs::write(&path, "export const meta = { name: 'New' };").unwrap();
        cx.update(|cx| drop(ScriptCatalog::refresh(cx)));
        cx.run_until_parked();

        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
        let snapshot = cx.update(|cx| ScriptCatalog::latest(cx)).unwrap();
        assert_eq!(snapshot.entries[0].name, "New");
    }

    #[gpui::test]
    fn a_scan_supersedes_pending_reads_even_when_the_name_is_unchanged(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("hunt.ts");
        fs::write(&path, "export const meta = { name: 'Old' };").unwrap();
        cx.update(|cx| cx.set_global(ScriptCatalog::default()));
        let (changes, _watch) = count_changes(cx);
        let scan = |cx: &mut App| learn([(path.clone(), "New".into())], cx);
        cx.update(|cx| {
            assert_eq!(name(&path, cx), "hunt.ts");
            scan(cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
        assert_eq!(changes.get(), 1);

        cx.update(|cx| {
            refresh_name(&path, cx);
            scan(cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
        assert_eq!(changes.get(), 1);
    }

    #[gpui::test]
    fn a_stale_scan_cannot_overwrite_or_invalidate_a_newer_refresh(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let hunt = dir.path().join("hunt.ts");
        let other = dir.path().join("other.ts");
        fs::write(&hunt, "export const meta = { name: 'New' };").unwrap();
        cx.update(|cx| cx.set_global(ScriptCatalog::default()));
        let (changes, _watch) = count_changes(cx);

        let scan_rev = cx.update(|cx| {
            let rev = cx.global::<ScriptCatalog>().next_revision();
            refresh_name(&hunt, cx);
            rev
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "New");
        let after_refresh = changes.get();

        cx.update(|cx| publish_names(scan_rev, [(hunt.clone(), "Old".into())], cx));
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "New");
        assert_eq!(changes.get(), after_refresh);

        cx.update(|cx| {
            publish_names(
                scan_rev,
                [
                    (hunt.clone(), "Old".into()),
                    (other.clone(), "Other".into()),
                ],
                cx,
            )
        });
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "New");
        assert_eq!(cx.update(|cx| name(&other, cx)), "Other");
        assert_eq!(changes.get(), after_refresh + 1);

        let (finish_refresh, wait_refresh) = futures::channel::oneshot::channel();
        let second_scan = cx.update(|cx| {
            let rev = cx.global::<ScriptCatalog>().next_revision();
            resolve(
                hunt.clone(),
                async move {
                    wait_refresh.await.unwrap();
                    "Newest".into()
                },
                cx,
            );
            rev
        });
        cx.update(|cx| publish_names(second_scan, [(hunt.clone(), "FromScan".into())], cx));
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "FromScan");
        finish_refresh.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "Newest");
    }

    #[gpui::test]
    fn a_late_refresh_cannot_replace_a_newer_refresh(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hunt.ts");
        fs::write(&path, "export const meta = { name: 'New' };").unwrap();
        cx.update(|cx| cx.set_global(ScriptCatalog::default()));
        let (finish, wait) = futures::channel::oneshot::channel();
        cx.update(|cx| {
            resolve(
                path.clone(),
                async move {
                    wait.await.unwrap();
                    "Old".into()
                },
                cx,
            );
            refresh_name(&path, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
        let _watch = cx.update(|cx| {
            cx.observe_global::<ScriptCatalog>(|_| panic!("stale read notified observers"))
        });
        finish.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
    }

    #[gpui::test]
    fn names_come_from_meta_once_read(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path();
        let hunt = temp.join("hunt.ts");
        let plain = temp.join("plain.ts");
        fs::write(&hunt, "export const meta = { name: \"Hunt\" };").unwrap();
        fs::write(&plain, "export default function* () {}").unwrap();
        cx.update(|cx| cx.set_global(ScriptCatalog::default()));
        let (changes, _watch) = count_changes(cx);
        let name = |path: &Path, cx: &mut gpui::TestAppContext| cx.update(|cx| name(path, cx));

        assert_eq!(name(&hunt, cx), "hunt.ts");
        cx.run_until_parked();
        assert_eq!(name(&hunt, cx), "Hunt");
        assert_eq!(name(&plain, cx), "plain.ts");
        cx.run_until_parked();
        assert_eq!(name(&plain, cx), "plain.ts");
        assert_eq!(name(&temp.join("missing.ts"), cx), "missing.ts");
        let seen = changes.get();
        assert!(seen > 0, "observers hear about resolved names");

        fs::write(&hunt, "export const meta = { name: \"Hunt Ultra\" };").unwrap();
        cx.update(|cx| refresh_name(&hunt, cx));
        assert_eq!(
            name(&hunt, cx),
            "Hunt",
            "the old name stays until the new one is read"
        );
        cx.run_until_parked();
        assert_eq!(name(&hunt, cx), "Hunt Ultra");

        let seen = changes.get();
        cx.update(|cx| learn([(hunt.clone(), "Hunt Ultra".into())], cx));
        assert_eq!(changes.get(), seen, "learning a known name changes nothing");
        cx.update(|cx| learn([(plain.clone(), "Plain".into())], cx));
        assert_eq!(name(&plain, cx), "Plain");
    }
}
