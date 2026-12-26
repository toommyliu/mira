mod definition;
mod migration;
mod recovery;

pub(crate) use definition::{
    Declared, Definition, ExtractError, InputField, InputKind, Meta, Supplied, Values,
    check_number, describe, extract, number, position, prepare, read_meta, resolve,
};
pub(crate) use migration::dismiss_conflict;
pub(crate) use recovery::{Recovery, RecoveryProblem, started_fresh};

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, AppContext as _, Global, Task};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::{
    data_file::{self, canonical},
    packages,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
enum Identity {
    Package {
        repository: u64,
        package: String,
        path: PathBuf,
    },
    Loose {
        path: PathBuf,
    },
}

impl Identity {
    fn filename(&self) -> io::Result<PathBuf> {
        let (Self::Loose { path } | Self::Package { path, .. }) = self;
        let stem: String = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(48)
            .collect();
        let hash = Sha256::digest(serde_json::to_vec(self)?);
        Ok(format!("{stem}-{}.json", hex::encode(&hash[..16])).into())
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScriptInputs {
    pub(crate) current: Values,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) selected_preset_id: Option<Uuid>,
    #[serde(default)]
    pub(crate) presets: Vec<Preset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Preset {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) values: Values,
}

pub(crate) const MAX_PRESET_NAME: usize = 32;

fn preset_name(name: &str) -> &str {
    let name = name.trim();
    name.char_indices()
        .nth(MAX_PRESET_NAME)
        .map_or(name, |(end, _)| name[..end].trim_end())
}

impl ScriptInputs {
    pub(crate) fn preset(&self, id: Uuid) -> Option<&Preset> {
        self.presets.iter().find(|preset| preset.id == id)
    }

    pub(crate) fn selected(&self) -> Option<&Preset> {
        self.selected_preset_id.and_then(|id| self.preset(id))
    }

    pub(crate) fn name_available(&self, name: &str, except: Option<Uuid>) -> bool {
        let name = preset_name(name);
        !name.is_empty()
            && !self
                .presets
                .iter()
                .any(|p| Some(p.id) != except && p.name.eq_ignore_ascii_case(name))
    }

    pub(crate) fn create(&mut self, name: &str, values: Values) {
        let id = Uuid::new_v4();
        self.current = values.clone();
        self.presets.push(Preset {
            id,
            name: preset_name(name).to_owned(),
            values,
        });
        self.selected_preset_id = Some(id);
    }

    pub(crate) fn rename(&mut self, id: Uuid, name: &str) {
        if let Some(preset) = self.presets.iter_mut().find(|p| p.id == id) {
            preset_name(name).clone_into(&mut preset.name);
        }
    }

    pub(crate) fn delete(&mut self, id: Uuid) {
        self.presets.retain(|preset| preset.id != id);
        if self.selected_preset_id == Some(id) {
            self.selected_preset_id = None;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct File {
    version: u32,
    script: Identity,
    #[serde(flatten)]
    inputs: ScriptInputs,
}

impl File {
    fn read(path: &Path) -> Result<Self, RecoveryProblem> {
        Self::parse(path, &fs::read(path)?)
    }

    fn parse(path: &Path, bytes: &[u8]) -> Result<Self, RecoveryProblem> {
        let mut file: Self = recovery::decode(bytes)?;
        let mut ids = HashSet::new();
        if path.file_name() != file.script.filename()?.file_name()
            || !file
                .inputs
                .presets
                .iter()
                .all(|p| ids.insert(p.id) && !p.name.trim().is_empty())
        {
            return Err(RecoveryProblem::corrupt(bytes));
        }
        file.inputs.selected_preset_id =
            file.inputs.selected_preset_id.filter(|id| ids.contains(id));
        Ok(file)
    }
}

#[derive(Clone)]
enum Package {
    Installed(u64, String),
    Unreadable(Arc<Path>),
}

#[derive(Clone, Default)]
struct Packages(HashMap<PathBuf, Package>);

impl Packages {
    fn read(home: &Path) -> Self {
        let mut packages = Self::default();
        for directory in ["packages", "skua"] {
            let Ok(entries) = fs::read_dir(home.join(directory)) else {
                continue;
            };
            for entry in entries.flatten() {
                let root = canonical(&entry.path());
                let package = match packages::Receipt::read(&root) {
                    Ok(Some(receipt)) => {
                        Package::Installed(receipt.repository, receipt.path.as_str().to_owned())
                    }
                    Ok(None) => continue,
                    Err(_) if root.is_file() => continue,
                    Err(error) => {
                        tracing::error!(%error, path = %root.display(), "couldn't read package inputs");
                        Package::Unreadable(Arc::from(root.as_path()))
                    }
                };
                packages.0.insert(root, package);
            }
        }
        packages
    }

    fn identify(&self, script: &Path) -> Result<Identity, Arc<Path>> {
        let path = canonical(script);
        for root in path.ancestors().skip(1) {
            match self.0.get(root) {
                Some(Package::Installed(repository, package)) => {
                    return Ok(Identity::Package {
                        repository: *repository,
                        package: package.clone(),
                        path: path.strip_prefix(root).unwrap().to_owned(),
                    });
                }
                Some(Package::Unreadable(root)) => {
                    return Err(root.clone());
                }
                None => continue,
            }
        }
        Ok(Identity::Loose { path })
    }
}

fn lock(folder: &Path) -> io::Result<fs::File> {
    let home = folder.parent().unwrap();
    fs::create_dir_all(home)?;
    let lock = fs::File::open(home)?;
    lock.lock()?;
    Ok(lock)
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => Ok(None),
        result => result.map(Some),
    }
}

#[derive(Clone, Copy)]
pub(crate) enum DiskChange {
    Modified,
    Deleted,
    Damaged,
    Newer,
    Unavailable,
}

impl From<RecoveryProblem> for DiskChange {
    fn from(error: RecoveryProblem) -> Self {
        match error {
            RecoveryProblem::Corrupt(_) => Self::Damaged,
            RecoveryProblem::Unsupported => Self::Newer,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone)]
enum SaveFailure {
    Retry(Option<Arc<File>>),
    Reload(DiskChange),
}

type Write = Shared<Task<Result<Arc<File>, SaveFailure>>>;

fn read_saved(path: &Path) -> Result<Option<File>, RecoveryProblem> {
    read_optional(path)?
        .map(|bytes| File::parse(path, &bytes))
        .transpose()
}

// Both ordinary saves and retries during package installation hold the store lock.
fn save_if_unchanged(
    path: &Path,
    expected: Option<Arc<File>>,
    file: Arc<File>,
) -> Result<Arc<File>, SaveFailure> {
    let retry = |error: io::Error| {
        tracing::error!(%error, path = %path.display(), "couldn't save inputs");
        SaveFailure::Retry(expected.clone())
    };
    let saved = read_saved(path).map_err(|error| match error {
        RecoveryProblem::Io(error) => retry(error),
        other => SaveFailure::Reload(other.into()),
    })?;
    if saved.as_ref() != expected.as_deref() {
        return Err(SaveFailure::Reload(if saved.is_some() {
            DiskChange::Modified
        } else {
            DiskChange::Deleted
        }));
    }
    data_file::write_json(path, &*file).map_err(retry)?;
    Ok(file)
}

struct Adoption {
    failure: Option<SaveFailure>,
    old: PathBuf,
    loose: Arc<File>,
    key: PathBuf,
    file: Arc<File>,
}

enum Publication {
    Published(Vec<u8>),
    AlreadyAdopted(File),
}

impl Adoption {
    fn new(
        old: PathBuf,
        loose: Arc<File>,
        key: PathBuf,
        script: Identity,
        existing: Option<Arc<File>>,
        failure: Option<SaveFailure>,
    ) -> Self {
        let file = existing.unwrap_or_else(|| {
            Arc::new(File {
                script,
                ..(*loose).clone()
            })
        });
        Self {
            failure,
            old,
            loose,
            key,
            file,
        }
    }

    fn publish(&self, folder: &Path) -> io::Result<Publication> {
        let changed = || io::Error::other("Saved package inputs changed. Reopen Mira.");
        let source = folder.join(&self.old);
        let target = folder.join(&self.key);
        let saved = read_saved(&target).map_err(io::Error::other)?;
        if let Some(SaveFailure::Retry(expected)) = &self.failure
            && (saved.is_none() || source.try_exists()?)
            && read_saved(&source).map_err(io::Error::other)?.as_ref() != Some(&self.loose)
        {
            save_if_unchanged(&source, expected.clone(), self.loose.clone())
                .map_err(|_| changed())?;
        }
        let Some(bytes) = read_optional(&source)? else {
            return saved.map(Publication::AlreadyAdopted).ok_or_else(changed);
        };
        if File::parse(&source, &bytes).as_ref().ok() != Some(&self.loose) {
            return Err(changed());
        }
        match saved {
            Some(file) if file == *self.file => {}
            None if self.loose.inputs == self.file.inputs => {
                migration::publish_file(&target, &self.file, None)?;
            }
            _ => return Err(changed()),
        }
        Ok(Publication::Published(bytes))
    }
}

// Remember a blocked package too. Rendering its warning must not resolve the path again.
type CachedKey = Result<Arc<Key>, Arc<Path>>;

struct Key {
    filename: PathBuf,
    script: Identity,
}

#[derive(PartialEq)]
enum RetryState {
    Idle,
    Reading,
    PackagesChanged,
}

pub(crate) struct ScriptInputStore {
    legacy: PathBuf,
    folder: PathBuf,
    packages: Packages,
    keys: RefCell<HashMap<PathBuf, CachedKey>>,
    files: HashMap<PathBuf, Arc<File>>,
    damaged: HashMap<PathBuf, Arc<RecoveryProblem>>,
    conflicts: HashMap<PathBuf, PathBuf>,
    failed: HashMap<PathBuf, SaveFailure>,
    unavailable: Option<Arc<RecoveryProblem>>,
    retry: RetryState,
    fresh: bool,
    reset: HashSet<PathBuf>,
    writes: RefCell<HashMap<PathBuf, Write>>,
    presets_generation: u64,
    preset_revisions: HashMap<PathBuf, u64>,
}

impl Global for ScriptInputStore {}

impl ScriptInputStore {
    pub(crate) fn open(legacy: PathBuf, folder: PathBuf) -> Self {
        Self::open_with_progress(legacy, folder, |_, _| {})
    }

    pub(crate) fn open_with_progress(
        legacy: PathBuf,
        folder: PathBuf,
        progress: impl FnMut(usize, usize),
    ) -> Self {
        let result = lock(&folder)
            .map_err(RecoveryProblem::from)
            .and_then(|_lock| Self::load(legacy.clone(), folder.clone(), progress));
        result.unwrap_or_else(|error| {
            tracing::error!(%error, "couldn't open script inputs");
            Self {
                unavailable: Some(Arc::new(error)),
                ..Self::empty(legacy, folder)
            }
        })
    }

    fn empty(legacy: PathBuf, folder: PathBuf) -> Self {
        Self {
            legacy,
            folder,
            packages: Packages::default(),
            keys: RefCell::default(),
            files: HashMap::new(),
            damaged: HashMap::new(),
            conflicts: HashMap::new(),
            failed: HashMap::new(),
            unavailable: None,
            retry: RetryState::Idle,
            fresh: false,
            reset: HashSet::new(),
            writes: RefCell::default(),
            presets_generation: 0,
            preset_revisions: HashMap::new(),
        }
    }

    pub(crate) fn presets_generation(cx: &App) -> u64 {
        cx.try_global::<Self>()
            .map_or(0, |store| store.presets_generation)
    }

    fn presets(&self, name: &Path) -> &[Preset] {
        if self.damaged.contains_key(name) {
            return &[];
        }
        self.files
            .get(name)
            .map_or(&[], |file| &file.inputs.presets)
    }

    fn note_presets(&mut self, name: &Path, before: &[Preset]) {
        if self.presets(name) != before {
            self.presets_changed([name.to_owned()]);
        }
    }

    fn presets_changed(&mut self, names: impl IntoIterator<Item = PathBuf>) {
        let mut names = names.into_iter().peekable();
        if names.peek().is_some() {
            self.presets_generation += 1;
            let revision = self.presets_generation;
            self.preset_revisions
                .extend(names.map(|name| (name, revision)));
        }
    }

    fn package_presets(&self, repository: u64, package: &str) -> Vec<PathBuf> {
        self.files
            .iter()
            .filter(|(name, file)| {
                matches!(&file.script, Identity::Package { repository: r, package: p, .. }
                    if *r == repository && p == package)
                    && !self.presets(name).is_empty()
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub(crate) fn open_error(&self) -> Option<&RecoveryProblem> {
        self.unavailable.as_deref()
    }

    fn load(
        legacy: PathBuf,
        folder: PathBuf,
        progress: impl FnMut(usize, usize),
    ) -> Result<Self, RecoveryProblem> {
        let mut store = Self::empty(legacy, folder);
        store.packages = Packages::read(store.folder.parent().unwrap());
        fs::create_dir_all(&store.folder)?;
        for entry in fs::read_dir(&store.folder)? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let key = PathBuf::from(path.file_name().unwrap());
            match File::read(&path) {
                Ok(file) => {
                    store.files.insert(key, Arc::new(file));
                }
                Err(error) => {
                    tracing::error!(%error, path = %path.display(), "couldn't read script inputs");
                    store.damaged.insert(key, Arc::new(error));
                }
            }
        }
        store.migrate(progress)?;
        Ok(store)
    }

    fn adoptions(&self, installed: Option<(&packages::Installed, &Path)>) -> Vec<Adoption> {
        let mut moves: Vec<_> = self
            .files
            .iter()
            .filter_map(|(old, loose)| {
                let Identity::Loose { path } = &loose.script else {
                    return None;
                };
                let script = match installed {
                    Some((package, root)) => Identity::Package {
                        repository: package.repository,
                        package: package.path.as_str().to_owned(),
                        path: path
                            .strip_prefix(root)
                            .or_else(|_| path.strip_prefix(&package.root))
                            .ok()?
                            .to_owned(),
                    },
                    None => {
                        let identity = self.packages.identify(path).ok()?;
                        // Loose identities are canonical. A link at that path
                        // now points elsewhere and must not inherit this file.
                        if matches!(identity, Identity::Loose { .. }) || path.is_symlink() {
                            return None;
                        }
                        identity
                    }
                };
                let key = script.filename().ok()?;
                if self.damaged.contains_key(&key) {
                    return None;
                }
                let existing = self.files.get(&key).cloned();
                Some(Adoption::new(
                    old.clone(),
                    loose.clone(),
                    key,
                    script,
                    existing,
                    self.failed.get(old).cloned(),
                ))
            })
            .collect();
        moves.sort_unstable_by(|a, b| (&a.key, &a.old).cmp(&(&b.key, &b.old)));
        for aliases in moves.chunk_by_mut(|a, b| a.key == b.key) {
            let (first, rest) = aliases.split_first_mut().unwrap();
            for alias in rest {
                alias.file = first.file.clone();
            }
        }
        moves
    }

    fn finish_adoptions(
        &mut self,
        moves: &[Adoption],
        result: Result<migration::Adopted, RecoveryProblem>,
    ) {
        let mut adopted = result.unwrap_or_else(|error| {
            tracing::error!(%error, "couldn't move saved package inputs");
            migration::Adopted {
                errors: moves
                    .iter()
                    .map(|item| (item.old.clone(), io::Error::other(error.to_string())))
                    .collect(),
                ..Default::default()
            }
        });
        let mut changed = HashSet::new();
        for item in moves {
            let before = self.presets(&item.key).to_vec();
            if [&item.loose, &item.file]
                .iter()
                .any(|file| !file.inputs.presets.is_empty())
            {
                changed.insert(item.key.clone());
            }
            if let Some(error) = adopted.errors.remove(&item.old) {
                if self
                    .files
                    .get(&item.key)
                    .is_none_or(|f| Arc::ptr_eq(f, &item.file))
                {
                    self.damaged.insert(
                        item.key.clone(),
                        Arc::new(RecoveryProblem::Adoption(item.old.clone(), error)),
                    );
                }
                continue;
            }
            self.files.remove(&item.old);
            self.failed.remove(&item.old);
            self.conflicts.remove(&item.old);
            let file = self
                .files
                .entry(item.key.clone())
                .or_insert_with(|| item.file.clone());
            if Arc::ptr_eq(file, &item.file)
                && let Some(saved) = adopted.completed.remove(&item.key)
            {
                *file = Arc::new(saved);
            }
            if self.presets(&item.key) != before {
                changed.insert(item.key.clone());
            }
        }
        self.conflicts.extend(adopted.conflicts);
        self.presets_changed(changed);
    }

    fn key(&self, script: &Path) -> Option<Arc<Key>> {
        self.resolve_key(script)?.ok()
    }

    fn resolve_key(&self, script: &Path) -> Option<CachedKey> {
        if self.open_error().is_some() {
            return None;
        }
        if let Some(key) = self.keys.borrow().get(script) {
            return Some(key.clone());
        }
        let key = match self.packages.identify(script) {
            Ok(script) => Ok(Arc::new(Key {
                filename: script.filename().ok()?,
                script,
            })),
            Err(root) => Err(root),
        };
        self.keys
            .borrow_mut()
            .insert(script.to_owned(), key.clone());
        Some(key)
    }

    fn inputs(&self, script: &Path) -> Option<&ScriptInputs> {
        let key = self.key(script)?;
        self.lookup(&key)
    }

    fn lookup(&self, key: &Key) -> Option<&ScriptInputs> {
        if self.damaged.contains_key(&key.filename) {
            return None;
        }
        static EMPTY: std::sync::LazyLock<ScriptInputs> =
            std::sync::LazyLock::new(ScriptInputs::default);
        Some(
            self.files
                .get(&key.filename)
                .map_or(&EMPTY, |file| &file.inputs),
        )
    }

    fn refresh_key(&self, script: &Path) -> Option<Arc<Key>> {
        self.keys.borrow_mut().remove(script);
        self.key(script)
    }

    fn for_launch(&self, script: &Path) -> Option<&ScriptInputs> {
        self.lookup(self.refresh_key(script)?.as_ref())
    }

    fn saved(&self, script: &Path) -> Supplied {
        self.for_launch(script)
            .map_or(Supplied::StoreUnreadable, |i| {
                Supplied::Values(i.current.clone())
            })
    }
}

/// Resolve library paths on the scan worker without filling the live input cache.
pub(crate) fn preset_lookup(
    cx: &App,
) -> impl Fn(&Path) -> (u64, Vec<(Uuid, String)>) + Send + use<> {
    let mut presets = HashMap::new();
    let mut packages = Packages::default();
    if let Some(store) = cx
        .try_global::<ScriptInputStore>()
        .filter(|s| s.open_error().is_none())
    {
        packages = store.packages.clone();
        for (name, file) in &store.files {
            if !file.inputs.presets.is_empty() && !store.damaged.contains_key(name) {
                presets.insert(
                    file.script.clone(),
                    (
                        store.preset_revisions.get(name).copied().unwrap_or(0),
                        file.inputs
                            .presets
                            .iter()
                            .map(|p| (p.id, p.name.clone()))
                            .collect(),
                    ),
                );
            }
        }
    }
    move |path| {
        if presets.is_empty() {
            return Default::default();
        }
        packages
            .identify(path)
            .ok()
            .and_then(|script| presets.get(&script))
            .cloned()
            .unwrap_or_default()
    }
}

pub(crate) fn changed_paths(cx: &App) -> Task<Vec<PathBuf>> {
    let Some(store) = cx
        .try_global::<ScriptInputStore>()
        .filter(|s| !s.keys.borrow().is_empty())
    else {
        return Task::ready(Vec::new());
    };
    let keys = store.keys.borrow().clone();
    let packages = store.packages.clone();
    cx.background_spawn(async move {
        keys.into_iter()
            .filter_map(|(path, key)| {
                let previous = key.as_ref().map(|key| &key.script);
                (packages.identify(&path).as_ref() != previous).then_some(path)
            })
            .collect()
    })
}

pub(crate) fn refresh_paths(paths: Vec<PathBuf>, cx: &mut App) {
    if !paths.is_empty() {
        let store = cx.global_mut::<ScriptInputStore>();
        for path in paths {
            store.refresh_key(&path);
        }
    }
}

pub(crate) const PACKAGE_HOOKS: packages::PackageHooks = packages::PackageHooks {
    on_installed: installed,
    on_uninstalled: uninstalled,
};

fn installed(package: &packages::Installed, root: PathBuf, cx: &mut App) -> Task<()> {
    let executor = cx.background_executor().clone();
    let store = cx.global_mut::<ScriptInputStore>();
    if store.recovering() {
        store.retry = RetryState::PackagesChanged;
        return Task::ready(());
    }
    store.packages.0.insert(
        root.clone(),
        Package::Installed(package.repository, package.path.as_str().to_owned()),
    );
    store.keys.get_mut().retain(|_, key| match key {
        Err(blocked) => blocked.as_ref() != root,
        Ok(key) => !matches!(&key.script, Identity::Loose { path } if path.starts_with(&root) || path.starts_with(&package.root)),
    });
    let restored = store.package_presets(package.repository, package.path.as_str());
    let mut moves = store.adoptions(Some((package, &root)));
    if moves.is_empty() {
        store.presets_changed(restored);
        return Task::ready(());
    }
    let legacy = store.legacy.clone();
    let folder = store.folder.clone();
    let writes: Vec<_> = moves
        .iter()
        .map(|item| {
            let writes = store.writes.get_mut();
            (
                writes.get(&item.old).cloned(),
                writes.get(&item.key).cloned(),
            )
        })
        .collect();
    let mut completions = Vec::new();
    for group in moves.chunk_by(|left, right| left.key == right.key) {
        let item = &group[0];
        let (done, pending) = futures::channel::oneshot::channel();
        completions.push(done);
        store.files.insert(item.key.clone(), item.file.clone());
        if let Some(revision) = group
            .iter()
            .filter_map(|step| store.preset_revisions.get(&step.old).copied())
            .max()
        {
            store
                .preset_revisions
                .entry(item.key.clone())
                .and_modify(|current| *current = (*current).max(revision))
                .or_insert(revision);
        }
        if let Some(backup) = store.conflicts.get(&item.old) {
            store.conflicts.insert(item.key.clone(), backup.clone());
        }
        let write = executor
            .spawn(async move {
                pending
                    .await
                    .unwrap_or(Err(SaveFailure::Reload(DiskChange::Unavailable)))
            })
            .shared();
        store.writes.get_mut().insert(item.key.clone(), write);
    }
    let job = cx.background_spawn(async move {
        for (item, (source, target)) in moves.iter_mut().zip(writes) {
            if let Some(write) = source {
                item.failure = write.await.err();
            }
            if let Some(write) = target {
                let _ = write.await;
            }
        }
        let result = lock(&folder)
            .map_err(RecoveryProblem::from)
            .and_then(|_lock| migration::adopt(&legacy, &folder, &moves));
        for (group, done) in moves
            .chunk_by(|left, right| left.key == right.key)
            .zip(completions)
        {
            let item = &group[0];
            let committed = result.as_ref().is_ok_and(|adopted| {
                group
                    .iter()
                    .all(|step| !adopted.errors.contains_key(&step.old))
                    && adopted
                        .completed
                        .get(&item.key)
                        .is_none_or(|saved| saved == &*item.file)
            });
            let _ = done.send(if committed {
                Ok(item.file.clone())
            } else {
                Err(SaveFailure::Reload(DiskChange::Modified))
            });
        }
        (moves, result)
    });
    cx.spawn(async move |cx| {
        let (moves, result) = job.await;
        cx.update(|cx| {
            let store = cx.global_mut::<ScriptInputStore>();
            for item in &moves {
                if store
                    .files
                    .get(&item.key)
                    .is_some_and(|f| Arc::ptr_eq(f, &item.file))
                {
                    store.writes.get_mut().remove(&item.key);
                }
            }
            store.presets_changed(restored);
            store.finish_adoptions(&moves, result);
        });
    })
}

fn uninstalled(root: &Path, cx: &mut App) {
    let store = cx.global_mut::<ScriptInputStore>();
    if store.recovering() {
        store.retry = RetryState::PackagesChanged;
        return;
    }
    let Some(package) = store.packages.0.remove(root) else {
        return;
    };
    if let Package::Installed(repo, directory) = &package {
        store.presets_changed(store.package_presets(*repo, directory));
    }
    store.keys.get_mut().retain(|_, key| match (&package, key) {
        (Package::Installed(repo, directory), Ok(key)) => {
            !matches!(&key.script, Identity::Package { repository, package, .. }
                if repository == repo && package == directory)
        }
        (_, Err(blocked)) => blocked.as_ref() != root,
        _ => true,
    });
}

pub(crate) fn install(store: ScriptInputStore, cx: &mut App) {
    cx.set_global(store);
    cx.on_app_quit(|cx| {
        let writes = cx.global::<ScriptInputStore>().writes.take();
        let executor = cx.foreground_executor().clone();
        async move {
            executor.block_on(futures::future::join_all(writes.into_values()));
        }
    })
    .detach();
}

#[cfg(test)]
pub(crate) fn init(path: PathBuf, cx: &mut App) {
    let folder = path.with_extension("d");
    cx.set_global(ScriptInputStore::open(path, folder));
}

pub(crate) fn inputs<'a>(script: &Path, cx: &'a App) -> Option<&'a ScriptInputs> {
    cx.global::<ScriptInputStore>().inputs(script)
}

pub(crate) fn for_launch<'a>(script: &Path, cx: &'a App) -> Option<&'a ScriptInputs> {
    cx.global::<ScriptInputStore>().for_launch(script)
}

pub(crate) fn saved(script: &Path, cx: &App) -> Supplied {
    cx.global::<ScriptInputStore>().saved(script)
}

pub(crate) fn values(script: &Path, cx: &App) -> anyhow::Result<Values> {
    match saved(script, cx) {
        Supplied::Values(values) => Ok(values),
        Supplied::StoreUnreadable => Err(anyhow::anyhow!(
            "couldn't queue {}: saved script inputs couldn't be read. Open Scripts to recover them.",
            script.file_name().map_or_else(
                || script.display().to_string(),
                |name| name.display().to_string()
            )
        )),
    }
}

pub(crate) fn unreadable(script: &Path, cx: &App) -> bool {
    inputs(script, cx).is_none()
}

pub(crate) fn conflict<'a>(script: &Path, cx: &'a App) -> Option<&'a Path> {
    let store = cx.global::<ScriptInputStore>();
    store
        .conflicts
        .get(&store.key(script)?.filename)
        .map(PathBuf::as_path)
}

pub(crate) fn unsaved(script: &Path, cx: &App) -> bool {
    let store = cx.global::<ScriptInputStore>();
    store
        .key(script)
        .is_some_and(|key| store.failed.contains_key(&key.filename))
}

pub(crate) fn disk_change(script: &Path, cx: &App) -> Option<DiskChange> {
    let store = cx.global::<ScriptInputStore>();
    match store.failed.get(&store.key(script)?.filename)? {
        SaveFailure::Reload(change) => Some(*change),
        SaveFailure::Retry(_) => None,
    }
}

pub(crate) fn reload(script: &Path, cx: &mut App) {
    let store = cx.global::<ScriptInputStore>();
    let Some(Ok(key)) = store.keys.borrow().get(script).cloned() else {
        return;
    };
    let name = key.filename.clone();
    let Some(SaveFailure::Reload(_)) = store.failed.get(&name) else {
        return;
    };
    let Some(local) = store.files.get(&name).cloned() else {
        return;
    };
    let path = store.folder.join(&name);
    let read = cx.background_spawn(async move {
        let _lock = lock(path.parent().unwrap())?;
        read_saved(&path)
    });
    cx.spawn(async move |cx| {
        let result = read.await;
        cx.update(|cx| {
            let store = cx.global_mut::<ScriptInputStore>();
            if !store
                .files
                .get(&name)
                .is_some_and(|latest| Arc::ptr_eq(latest, &local))
            {
                return;
            }
            let before = &local.inputs.presets;
            match result {
                Ok(Some(file)) => {
                    store.files.insert(name.clone(), Arc::new(file));
                }
                Ok(None) => {
                    store.files.remove(&name);
                }
                Err(error) => {
                    tracing::error!(%error, "couldn't reload script inputs");
                    store.failed.insert(name, SaveFailure::Reload(error.into()));
                    return;
                }
            }
            store.note_presets(&name, before);
            store.failed.remove(&name);
        });
    })
    .detach();
}

pub(crate) fn edit(script: &Path, cx: &mut App, change: impl FnOnce(&mut ScriptInputs)) {
    let store = cx.global::<ScriptInputStore>();
    let Some(key) = store.key(script) else { return };
    let Some(old) = store.lookup(&key) else {
        return;
    };
    let mut inputs = old.clone();
    change(&mut inputs);
    if &inputs == old && !store.failed.contains_key(&key.filename) {
        return;
    }
    let presets_changed = inputs.presets != old.presets;
    let file = Arc::new(File {
        version: 1,
        script: key.script.clone(),
        inputs,
    });
    let key = key.filename.clone();
    let expected = match store.failed.get(&key) {
        Some(SaveFailure::Reload(_)) => {
            let store = cx.global_mut::<ScriptInputStore>();
            store.files.insert(key.clone(), file);
            store.presets_changed(presets_changed.then_some(key));
            return;
        }
        Some(SaveFailure::Retry(expected)) => expected.clone(),
        None => store.files.get(&key).cloned(),
    };
    let path = store.folder.join(&key);
    let previous = store.writes.borrow().get(&key).cloned();
    let write = cx
        .background_spawn({
            let file = file.clone();
            async move {
                let expected = match previous {
                    Some(previous) => match previous.await {
                        Ok(saved) => Some(saved),
                        Err(SaveFailure::Retry(expected)) => expected,
                        Err(conflict) => return Err(conflict),
                    },
                    None => expected,
                };
                let _lock = lock(path.parent().unwrap()).map_err(|error| {
                    tracing::error!(%error, path = %path.display(), "couldn't lock script inputs");
                    SaveFailure::Retry(expected.clone())
                })?;
                save_if_unchanged(&path, expected, file)
            }
        })
        .shared();
    let store = cx.global_mut::<ScriptInputStore>();
    store.files.insert(key.clone(), file.clone());
    store.presets_changed(presets_changed.then(|| key.clone()));
    store.writes.get_mut().insert(key.clone(), write.clone());
    cx.spawn(async move |cx| {
        let written = write.await;
        cx.update(|cx| {
            let store = cx.global::<ScriptInputStore>();
            if !store
                .files
                .get(&key)
                .is_some_and(|latest| Arc::ptr_eq(latest, &file))
            {
                return;
            }
            store.writes.borrow_mut().remove(&key);
            if let Err(error) = written {
                cx.global_mut::<ScriptInputStore>()
                    .failed
                    .insert(key, error);
            } else if store.failed.contains_key(&key) {
                cx.global_mut::<ScriptInputStore>().failed.remove(&key);
            }
        });
    })
    .detach();
}

pub(crate) fn save(script: &Path, values: Values, cx: &mut App) {
    edit(script, cx, |inputs| inputs.current = values);
}

#[cfg(test)]
mod tests;
