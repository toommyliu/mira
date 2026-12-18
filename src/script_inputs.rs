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
    data_file, packages,
    scripting::{Supplied, Values},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
pub(crate) struct Inputs {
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

impl Inputs {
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

    fn shorten_preset_names(&mut self) {
        let mut next_suffix = HashMap::new();
        for index in 0..self.presets.len() {
            let preset = &self.presets[index];
            let base = preset_name(&preset.name);
            if base == preset.name {
                continue;
            }
            let mut name = base.to_owned();
            let number = next_suffix.entry(base.to_ascii_lowercase()).or_insert(2);
            while !self.name_available(&name, Some(preset.id)) {
                let suffix = format!(" {number}");
                let prefix: String = base.chars().take(MAX_PRESET_NAME - suffix.len()).collect();
                name = format!("{}{suffix}", prefix.trim_end());
                *number += 1;
            }
            self.presets[index].name = name;
        }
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
    inputs: Inputs,
}

impl File {
    fn read(path: &Path) -> io::Result<Self> {
        let mut file: Self = serde_json::from_slice(&fs::read(path)?)?;
        let mut ids = HashSet::new();
        if file.version != 1
            || path.file_name() != file.script.filename()?.file_name()
            || !file
                .inputs
                .presets
                .iter()
                .all(|p| ids.insert(p.id) && !p.name.trim().is_empty())
        {
            return Err(io::Error::other("invalid script input file"));
        }
        file.inputs.shorten_preset_names();
        file.inputs.selected_preset_id =
            file.inputs.selected_preset_id.filter(|id| ids.contains(id));
        Ok(file)
    }
}

#[derive(Clone, Default)]
struct Packages(HashMap<PathBuf, (u64, String)>);

impl Packages {
    fn read(home: &Path) -> Self {
        let mut packages = Self::default();
        for directory in ["packages", "skua"] {
            let Ok(entries) = fs::read_dir(home.join(directory)) else {
                continue;
            };
            for entry in entries.flatten() {
                let root = entry.path();
                if let Ok(Some(receipt)) = packages::Receipt::read(&root) {
                    packages.0.insert(
                        canonical(&root),
                        (receipt.repository, receipt.path.as_str().to_owned()),
                    );
                }
            }
        }
        packages
    }

    fn identify(&self, script: &Path) -> Identity {
        let path = canonical(script);
        for root in path.ancestors().skip(1) {
            if let Some((repository, package)) = self.0.get(root) {
                return Identity::Package {
                    repository: *repository,
                    package: package.clone(),
                    path: path.strip_prefix(root).unwrap().to_owned(),
                };
            }
        }
        Identity::Loose { path }
    }
}

pub(crate) fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

fn migrate(legacy: &Path, folder: &Path, packages: &Packages) -> io::Result<()> {
    if folder.try_exists()? {
        return Ok(());
    }
    let mut old = data_file::read_json::<BTreeMap<PathBuf, Values>>(legacy)?.unwrap_or_default();
    let staging = folder.with_file_name(format!(".inputs-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging)?;
    let mut publish = || {
        while let Some((path, current)) = old.pop_first() {
            let mut script = packages.identify(&path);
            // Prefer the original file's entry over an alias that now points to it.
            if let Identity::Loose { path: target } = &script
                && old.contains_key(target)
            {
                script = Identity::Loose { path: path.clone() };
            }
            let mut file = File {
                version: 1,
                script,
                inputs: Inputs {
                    current,
                    ..Inputs::default()
                },
            };
            let mut target = staging.join(file.script.filename()?);
            if target.try_exists()? {
                file.script = Identity::Loose { path };
                target = staging.join(file.script.filename()?);
                if target.try_exists()? {
                    tracing::warn!(script = ?file.script, "kept duplicate inputs in the original file");
                    continue;
                }
            }
            data_file::write_json(&target, &file)?;
            if File::read(&target)? != file {
                return Err(io::Error::other("couldn't verify migrated inputs"));
            }
        }
        fs::rename(&staging, folder)
    };
    let result = publish();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

type Write = Shared<Task<bool>>;

struct Key {
    filename: PathBuf,
    script: Identity,
}

pub(crate) struct Store {
    legacy: PathBuf,
    folder: PathBuf,
    packages: Packages,
    keys: RefCell<HashMap<PathBuf, Arc<Key>>>,
    files: HashMap<PathBuf, Arc<File>>,
    damaged: HashSet<PathBuf>,
    failed: HashSet<PathBuf>,
    unavailable: bool,
    writes: RefCell<HashMap<PathBuf, Write>>,
}

impl Global for Store {}

impl Store {
    pub(crate) fn open(legacy: PathBuf, folder: PathBuf) -> Self {
        let packages = Packages::read(folder.parent().unwrap_or(Path::new(".")));
        let mut store = Self {
            legacy,
            folder,
            packages,
            keys: RefCell::default(),
            files: HashMap::new(),
            damaged: HashSet::new(),
            failed: HashSet::new(),
            unavailable: false,
            writes: RefCell::default(),
        };
        if let Err(error) = store.load() {
            tracing::error!(%error, "couldn't open script inputs");
            store.unavailable = true;
        }
        store
    }

    fn load(&mut self) -> io::Result<()> {
        migrate(&self.legacy, &self.folder, &self.packages)?;
        for entry in fs::read_dir(&self.folder)? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let key = PathBuf::from(path.file_name().unwrap());
            match File::read(&path) {
                Ok(file) => {
                    self.files.insert(key, Arc::new(file));
                }
                Err(error) => {
                    tracing::error!(%error, path = %path.display(), "couldn't read script inputs");
                    self.damaged.insert(key);
                }
            }
        }
        self.adopt(None);
        Ok(())
    }

    fn adopt(&mut self, root: Option<&Path>) {
        let mut moved = Vec::new();
        for (old, file) in &self.files {
            let Identity::Loose { path } = &file.script else {
                continue;
            };
            if root.is_some_and(|root| !path.starts_with(root)) {
                continue;
            }
            let script @ Identity::Package { .. } = self.packages.identify(path) else {
                continue;
            };
            moved.push((old.clone(), script));
        }
        for (old, script) in moved {
            let Ok(key) = script.filename() else { continue };
            if self.files.contains_key(&key) || self.damaged.contains(&key) {
                tracing::warn!(?old, ?key, "kept conflicting loose script inputs");
                continue;
            }
            let mut file = (*self.files[&old]).clone();
            file.script = script;
            if let Err(error) = data_file::write_json(&self.folder.join(&key), &file) {
                tracing::error!(%error, "couldn't move saved package inputs");
                self.damaged.insert(key);
                continue;
            }
            self.files.insert(key, Arc::new(file));
            self.files.remove(&old);
            let _ = data_file::move_aside(&self.folder.join(old));
        }
    }

    fn key(&self, script: &Path) -> Option<Arc<Key>> {
        if self.unavailable {
            return None;
        }
        if let Some(key) = self.keys.borrow().get(script) {
            return Some(key.clone());
        }
        let identity = self.packages.identify(script);
        let filename = identity.filename().ok()?;
        if self
            .files
            .get(&filename)
            .is_some_and(|file| file.script != identity)
        {
            return None;
        }
        let key = Arc::new(Key {
            filename,
            script: identity,
        });
        self.keys
            .borrow_mut()
            .insert(script.to_owned(), key.clone());
        Some(key)
    }

    fn inputs(&self, script: &Path) -> Option<&Inputs> {
        let key = self.key(script)?;
        self.lookup(&key)
    }

    fn lookup(&self, key: &Key) -> Option<&Inputs> {
        if self.damaged.contains(&key.filename) {
            return None;
        }
        static EMPTY: std::sync::LazyLock<Inputs> = std::sync::LazyLock::new(Inputs::default);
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

    fn for_launch(&self, script: &Path) -> Option<&Inputs> {
        self.lookup(self.refresh_key(script)?.as_ref())
    }

    fn saved(&self, script: &Path) -> Supplied {
        self.for_launch(script)
            .map_or(Supplied::StoreUnreadable, |i| {
                Supplied::Values(i.current.clone())
            })
    }

    fn start_fresh(&mut self, script: &Path, shown: Option<&Key>) -> io::Result<()> {
        if self.unavailable {
            if self.folder.try_exists()? {
                return Err(io::Error::other("couldn't read inputs directory"));
            }
            data_file::move_aside(&self.legacy)?;
            self.load()?;
            self.unavailable = false;
        } else if let Some(shown) = shown
            && let Some(key) = self.refresh_key(script)
            && shown.script == key.script
            && self.damaged.contains(&key.filename)
        {
            data_file::move_aside(&self.folder.join(&key.filename))?;
            self.damaged.remove(&key.filename);
        }
        Ok(())
    }
}

pub(crate) fn changed_paths(cx: &App) -> Task<Vec<PathBuf>> {
    let Some(store) = cx
        .try_global::<Store>()
        .filter(|s| !s.keys.borrow().is_empty())
    else {
        return Task::ready(Vec::new());
    };
    let keys = store.keys.borrow().clone();
    let packages = store.packages.clone();
    cx.background_spawn(async move {
        keys.into_iter()
            .filter_map(|(path, key)| (packages.identify(&path) != key.script).then_some(path))
            .collect()
    })
}

pub(crate) fn refresh_paths(paths: Vec<PathBuf>, cx: &mut App) {
    if !paths.is_empty() {
        let store = cx.global_mut::<Store>();
        for path in paths {
            store.refresh_key(&path);
        }
    }
}

pub(crate) fn installed(package: &packages::Installed, cx: &mut App) {
    if !cx.has_global::<Store>() {
        return;
    }
    let store = cx.global_mut::<Store>();
    let root = canonical(&package.root);
    store.packages.0.insert(
        root.clone(),
        (package.repository, package.path.as_str().to_owned()),
    );
    store.keys.get_mut().retain(
        |_, key| !matches!(&key.script, Identity::Loose { path } if path.starts_with(&root)),
    );
    store.adopt(Some(&root));
}

pub(crate) fn uninstalled(root: &Path, cx: &mut App) {
    if !cx.has_global::<Store>() {
        return;
    }
    let store = cx.global_mut::<Store>();
    if let Some((repo, directory)) = store.packages.0.remove(root) {
        store.keys.get_mut().retain(|_, key| {
            !matches!(&key.script, Identity::Package { repository, package, .. }
                if *repository == repo && *package == directory)
        });
    }
}

pub(crate) fn install(store: Store, cx: &mut App) {
    cx.set_global(store);
    cx.on_app_quit(|cx| {
        let writes = cx.global::<Store>().writes.take();
        let executor = cx.foreground_executor().clone();
        async move {
            executor.block_on(futures::future::join_all(writes.into_values()));
        }
    })
    .detach();
}

#[cfg(any(test, feature = "storyboard"))]
pub(crate) fn init(path: PathBuf, cx: &mut App) {
    let folder = path.with_extension("d");
    cx.set_global(Store::open(path, folder));
}

pub(crate) fn accounts_path(cx: &App) -> PathBuf {
    cx.global::<Store>().legacy.with_file_name("accounts.json")
}

pub(crate) fn inputs<'a>(script: &Path, cx: &'a App) -> Option<&'a Inputs> {
    cx.global::<Store>().inputs(script)
}

pub(crate) fn cached_inputs<'a>(script: &Path, cx: &'a App) -> Option<&'a Inputs> {
    let store = cx.try_global::<Store>()?;
    store.lookup(store.keys.borrow().get(script)?)
}

pub(crate) fn for_launch<'a>(script: &Path, cx: &'a App) -> Option<&'a Inputs> {
    cx.global::<Store>().for_launch(script)
}

pub(crate) fn saved(script: &Path, cx: &App) -> Supplied {
    cx.global::<Store>().saved(script)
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

pub(crate) fn unsaved(script: &Path, cx: &App) -> bool {
    let store = cx.global::<Store>();
    store
        .key(script)
        .is_some_and(|key| store.failed.contains(&key.filename))
}

pub(crate) fn edit(script: &Path, cx: &mut App, change: impl FnOnce(&mut Inputs)) {
    let store = cx.global::<Store>();
    let Some(key) = store.key(script) else { return };
    let Some(old) = store.lookup(&key) else {
        return;
    };
    let mut inputs = old.clone();
    change(&mut inputs);
    if &inputs == old && !store.failed.contains(&key.filename) {
        return;
    }
    let file = Arc::new(File {
        version: 1,
        script: key.script.clone(),
        inputs,
    });
    let key = key.filename.clone();
    let path = store.folder.join(&key);
    let previous = store.writes.borrow().get(&key).cloned();
    let write = cx
        .background_spawn({
            let file = file.clone();
            async move {
                if let Some(previous) = previous {
                    previous.await;
                }
                if let Err(error) = data_file::write_json(&path, &*file) {
                    tracing::error!(%error, path = %path.display(), "couldn't save inputs");
                    return false;
                }
                true
            }
        })
        .shared();
    let store = cx.global_mut::<Store>();
    store.files.insert(key.clone(), file.clone());
    store.writes.get_mut().insert(key.clone(), write.clone());
    cx.spawn(async move |cx| {
        let written = write.await;
        cx.update(|cx| {
            let store = cx.global::<Store>();
            if !store
                .files
                .get(&key)
                .is_some_and(|latest| Arc::ptr_eq(latest, &file))
            {
                return;
            }
            store.writes.borrow_mut().remove(&key);
            if written && store.failed.contains(&key) {
                cx.global_mut::<Store>().failed.remove(&key);
            } else if !written {
                cx.global_mut::<Store>().failed.insert(key);
            }
        });
    })
    .detach();
}

pub(crate) fn save(script: &Path, values: Values, cx: &mut App) {
    edit(script, cx, |inputs| inputs.current = values);
}

pub(crate) struct Recovery(Option<Arc<Key>>);

impl Recovery {
    pub(crate) fn shown(script: &Path, cx: &App) -> Self {
        Self(cx.global::<Store>().key(script))
    }

    pub(crate) fn start_fresh(&self, entry: &Path, cx: &mut App) {
        if let Err(error) = cx
            .global_mut::<Store>()
            .start_fresh(entry, self.0.as_deref())
        {
            tracing::error!(%error, "couldn't move unreadable script inputs aside");
        }
    }
}

#[cfg(test)]
mod tests;
