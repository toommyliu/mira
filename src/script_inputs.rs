mod recovery;

pub(crate) use recovery::{Problem, Recovery, started_fresh};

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
    fn read(path: &Path) -> Result<Self, Problem> {
        Self::parse(path, &fs::read(path)?)
    }

    fn parse(path: &Path, bytes: &[u8]) -> Result<Self, Problem> {
        let mut file: Self = recovery::decode(bytes)?;
        let mut ids = HashSet::new();
        if file.version != 1
            || path.file_name() != file.script.filename()?.file_name()
            || !file
                .inputs
                .presets
                .iter()
                .all(|p| ids.insert(p.id) && !p.name.trim().is_empty())
        {
            return Err(Problem::corrupt(bytes));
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

fn lock(folder: &Path) -> io::Result<fs::File> {
    let home = folder.parent().unwrap_or(Path::new("."));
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

fn migrate(legacy: &Path, folder: &Path, packages: &Packages) -> Result<(), Problem> {
    if folder.try_exists()? {
        return Ok(());
    }
    let mut old: BTreeMap<PathBuf, Values> = read_optional(legacy)?
        .as_deref()
        .map(recovery::decode)
        .transpose()?
        .unwrap_or_default();
    let staging = folder.with_file_name(format!(".inputs-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging)?;
    let mut publish = || -> Result<(), Problem> {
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
                return Err(io::Error::other("couldn't verify migrated inputs").into());
            }
        }
        Ok(fs::rename(&staging, folder)?)
    };
    let result = publish();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

type Write = Shared<Task<Option<Arc<File>>>>;

fn save_if_unchanged(path: &Path, expected: Option<&File>, file: &File) -> Result<(), Problem> {
    let _lock = lock(path.parent().unwrap())?;
    let saved = read_optional(path)?
        .map(|bytes| File::parse(path, &bytes))
        .transpose()?;
    if saved.as_ref() != expected {
        return Err(io::Error::other("Saved inputs changed in another window").into());
    }
    Ok(data_file::write_json(path, file)?)
}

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
    damaged: HashMap<PathBuf, Arc<Problem>>,
    failed: HashMap<PathBuf, Option<Arc<File>>>,
    unavailable: Option<Arc<Problem>>,
    fresh: bool,
    reset: HashSet<PathBuf>,
    writes: RefCell<HashMap<PathBuf, Write>>,
}

impl Global for Store {}

impl Store {
    pub(crate) fn open(legacy: PathBuf, folder: PathBuf) -> Self {
        let result = lock(&folder)
            .map_err(Problem::from)
            .and_then(|_lock| Self::load(legacy.clone(), folder.clone()));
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
            failed: HashMap::new(),
            unavailable: None,
            fresh: false,
            reset: HashSet::new(),
            writes: RefCell::default(),
        }
    }

    fn load(legacy: PathBuf, folder: PathBuf) -> Result<Self, Problem> {
        let mut store = Self::empty(legacy, folder);
        store.packages = Packages::read(store.folder.parent().unwrap_or(Path::new(".")));
        migrate(&store.legacy, &store.folder, &store.packages)?;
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
        store.adopt(None);
        Ok(store)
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
            if self.files.contains_key(&key) || self.damaged.contains_key(&key) {
                tracing::warn!(?old, ?key, "kept conflicting loose script inputs");
                continue;
            }
            let mut file = (*self.files[&old]).clone();
            file.script = script;
            if let Err(error) = data_file::write_json(&self.folder.join(&key), &file) {
                tracing::error!(%error, "couldn't move saved package inputs");
                self.damaged.insert(key, Arc::new(error.into()));
                continue;
            }
            self.files.insert(key, Arc::new(file));
            self.files.remove(&old);
            let _ = data_file::move_aside(&self.folder.join(old));
        }
    }

    fn key(&self, script: &Path) -> Option<Arc<Key>> {
        if self.unavailable.is_some() {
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
        if self.damaged.contains_key(&key.filename) {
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
        .is_some_and(|key| store.failed.contains_key(&key.filename))
}

pub(crate) fn edit(script: &Path, cx: &mut App, change: impl FnOnce(&mut Inputs)) {
    let store = cx.global::<Store>();
    let Some(key) = store.key(script) else { return };
    let Some(old) = store.lookup(&key) else {
        return;
    };
    let mut inputs = old.clone();
    change(&mut inputs);
    if &inputs == old && !store.failed.contains_key(&key.filename) {
        return;
    }
    let file = Arc::new(File {
        version: 1,
        script: key.script.clone(),
        inputs,
    });
    let key = key.filename.clone();
    let path = store.folder.join(&key);
    let expected = store
        .failed
        .get(&key)
        .cloned()
        .unwrap_or_else(|| store.files.get(&key).cloned());
    let previous = store.writes.borrow().get(&key).cloned();
    let write = cx
        .background_spawn({
            let file = file.clone();
            async move {
                let expected = match previous {
                    Some(previous) => previous.await,
                    None => expected,
                };
                if let Err(error) = save_if_unchanged(&path, expected.as_deref(), &file) {
                    tracing::error!(%error, path = %path.display(), "couldn't save inputs");
                    return expected;
                }
                Some(file)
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
            if !written
                .as_ref()
                .is_some_and(|saved| Arc::ptr_eq(saved, &file))
            {
                cx.global_mut::<Store>().failed.insert(key, written);
            } else if store.failed.contains_key(&key) {
                cx.global_mut::<Store>().failed.remove(&key);
            }
        });
    })
    .detach();
}

pub(crate) fn save(script: &Path, values: Values, cx: &mut App) {
    edit(script, cx, |inputs| inputs.current = values);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn open(path: &Path) -> Store {
        Store::open(path.to_owned(), path.with_extension("d"))
    }

    fn scratch() -> PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let folder = std::env::temp_dir().join(format!(
            "mira-script-inputs-{:x}",
            u64::from_ne_bytes(random)
        ));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn values(value: serde_json::Value) -> Values {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn long_preset_names_stay_distinct_when_reopened() {
        let dir = scratch();
        let script = Identity::Loose {
            path: dir.join("farm.ts"),
        };
        let path = dir.join(script.filename().unwrap());
        let prefix = "a".repeat(32);
        let selected = Uuid::new_v4();
        data_file::write_json(
            &path,
            &json!({
                "version": 1, "script": script, "current": {}, "selectedPresetId": selected,
                "presets": [
                    {"id": Uuid::new_v4(), "name": format!("{prefix} one"), "values": {}},
                    {"id": selected, "name": format!("{prefix} two"), "values": {"quantity": 500}},
                    {"id": Uuid::new_v4(), "name": prefix.to_uppercase(), "values": {}}
                ]
            }),
        )
        .unwrap();

        let saved = File::read(&path).unwrap().inputs;
        assert_eq!(saved.presets[0].name, format!("{} 2", "a".repeat(30)));
        assert_eq!(
            saved.selected().unwrap().name,
            format!("{} 3", "a".repeat(30))
        );
        assert_eq!(saved.selected().unwrap().values["quantity"], 500);
        assert_eq!(saved.presets[2].name, prefix.to_uppercase());
        fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn migration_and_edits_preserve_unopened_scripts_and_selection(cx: &mut gpui::TestAppContext) {
        let dir = scratch();
        let legacy = dir.join("script-inputs.json");
        let farm = dir.join("farm.ts");
        let missing = dir.join("missing.ts");
        fs::write(&farm, "").unwrap();
        let old = json!({ (farm.display().to_string()): { "quantity": 500 }, (missing.display().to_string()): { "keys": ["a","b"] } });
        data_file::write_json(&legacy, &old).unwrap();
        fs::create_dir(dir.join(".inputs-interrupted")).unwrap();
        let id = cx.update(|cx| {
            init(legacy.clone(), cx);
            assert_eq!(inputs(&farm, cx).unwrap().current["quantity"], 500);
            edit(&farm, cx, |i| i.create("Daily", i.current.clone()));
            let id = inputs(&farm, cx).unwrap().selected_preset_id.unwrap();
            assert_eq!(id.get_version_num(), 4);
            for quantity in [600, 700, 750] {
                save(&farm, values(json!({"quantity":quantity})), cx);
            }
            id
        });
        cx.run_until_parked();
        let reopened = open(&legacy);
        let farm_inputs = reopened.inputs(&dir.join("./farm.ts")).unwrap();
        assert_eq!(farm_inputs.current["quantity"], 750);
        assert_eq!(farm_inputs.selected().unwrap().id, id);
        assert_eq!(farm_inputs.selected().unwrap().values["quantity"], 500);
        assert_eq!(
            reopened.inputs(&missing).unwrap().current["keys"],
            json!(["a", "b"])
        );
        assert_eq!(data_file::read_json(&legacy).unwrap(), Some(old));
        let file = reopened.folder.join(&reopened.key(&farm).unwrap().filename);
        fs::write(&file, "{").unwrap();
        let broken = open(&legacy);
        assert_eq!(broken.saved(&farm), Supplied::StoreUnreadable);
        assert_eq!(broken.saved(&missing), reopened.saved(&missing));
        cx.update(|cx| {
            cx.set_global(broken);
            Recovery::shown(&farm, cx).run(&farm, cx);
        });
        cx.run_until_parked();
        assert!(data_file::backed_up(&legacy.with_extension("d"), "{"));
        assert!(open(&legacy).inputs(&farm).unwrap().current.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migrating_an_alias_preserves_both_the_original_and_unrelated_scripts() {
        let dir = canonical(&scratch());
        let legacy = dir.join("script-inputs.json");
        let original = dir.join("farm.ts");
        let alias = dir.join("active.ts");
        let other = dir.join("hunt.ts");
        fs::write(&original, "").unwrap();
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        let old = BTreeMap::from([
            (alias.clone(), values(json!({"count": 1}))),
            (original.clone(), values(json!({"count": 2}))),
            (other.clone(), values(json!({"count": 3}))),
        ]);
        data_file::write_json(&legacy, &old).unwrap();
        let store = open(&legacy);
        assert_eq!(store.inputs(&original).unwrap().current, old[&original]);
        assert_eq!(store.inputs(&other).unwrap().current, old[&other]);
        fs::remove_file(&alias).unwrap();
        assert_eq!(store.inputs(&alias).unwrap().current, old[&alias]);
        assert_eq!(data_file::read_json(&legacy).unwrap(), Some(old));
        fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn a_retargeted_link_loads_and_edits_only_its_new_target(cx: &mut gpui::TestAppContext) {
        use std::os::unix::fs::symlink;

        let dir = scratch();
        let legacy = dir.join("script-inputs.json");
        let (a, b, link) = (dir.join("a.ts"), dir.join("b.ts"), dir.join("active.ts"));
        fs::write(&a, "").unwrap();
        fs::write(&b, "").unwrap();
        symlink(&a, &link).unwrap();
        cx.update(|cx| {
            init(legacy.clone(), cx);
            edit(&a, cx, |i| i.create("Daily", values(json!({"count": 1}))));
            assert_eq!(for_launch(&link, cx).unwrap().current["count"], 1);
            fs::remove_file(&link).unwrap();
            symlink(&b, &link).unwrap();
            assert!(for_launch(&link, cx).unwrap().presets.is_empty());
            save(&link, values(json!({"count": 2})), cx);
            assert_eq!(cached_inputs(&link, cx).unwrap().current["count"], 2);
        });
        cx.run_until_parked();
        let reopened = open(&legacy);
        assert_eq!(reopened.inputs(&a).unwrap().current["count"], 1);
        assert_eq!(reopened.inputs(&a).unwrap().presets.len(), 1);
        assert_eq!(reopened.inputs(&b).unwrap().current["count"], 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn a_failed_write_is_local_and_a_retry_persists_the_last_edit(cx: &mut gpui::TestAppContext) {
        let dir = scratch();
        let legacy = dir.join("inputs.json");
        let farm = dir.join("farm.ts");
        let folder = legacy.with_extension("d");
        cx.update(|cx| init(legacy.clone(), cx));
        let writable = fs::metadata(&folder).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&folder, locked).unwrap();
        let change = |cx: &mut App| save(&farm, values(json!({"quantity":750})), cx);
        cx.update(change);
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(unsaved(&farm, cx));
            assert!(!unsaved(&dir.join("other.ts"), cx));
            assert_eq!(inputs(&farm, cx).unwrap().current["quantity"], 750);
        });
        fs::set_permissions(&folder, writable).unwrap();
        cx.update(change);
        cx.run_until_parked();
        assert!(!cx.update(|cx| unsaved(&farm, cx)));
        assert_eq!(
            open(&legacy).inputs(&farm).unwrap().current["quantity"],
            750
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn package_inputs_follow_the_repository_but_never_a_copy(cx: &mut gpui::TestAppContext) {
        let dir = scratch();
        let legacy = dir.join("inputs.json");
        let root = dir.join("packages/old-owner-dailies");
        let script = root.join("scripts/farm.ts");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, "").unwrap();
        let receipt: packages::Receipt = serde_json::from_value(json!({
            "repository":7,"owner":"old-owner","repo":"scripts","path":"dailies","branch":"main",
            "commit":"1".repeat(40),"tree":"2".repeat(40),"files":{}
        }))
        .unwrap();
        data_file::write_json(
            &legacy,
            &json!({(canonical(&script).display().to_string()):{"quantity":500}}),
        )
        .unwrap();
        cx.update(|cx| {
            init(legacy.clone(), cx);
            installed(
                &packages::Installed {
                    root: root.clone(),
                    name: "Dailies".into(),
                    repository: receipt.repository,
                    path: receipt.path.clone(),
                },
                cx,
            );
            assert_eq!(inputs(&script, cx).unwrap().current["quantity"], 500);
            edit(&script, cx, |i| i.create("Daily", i.current.clone()));
        });
        cx.run_until_parked();
        let renamed = dir.join("packages/new-owner-dailies");
        fs::rename(root, &renamed).unwrap();
        data_file::write_json(&renamed.join(packages::RECEIPT), &receipt).unwrap();
        let reopened = open(&legacy);
        assert_eq!(
            reopened
                .inputs(&renamed.join("scripts/farm.ts"))
                .unwrap()
                .selected()
                .unwrap()
                .name,
            "Daily"
        );
        assert!(
            reopened
                .inputs(&renamed.join("scripts/copy.ts"))
                .unwrap()
                .presets
                .is_empty()
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn an_unreadable_file_is_kept_until_the_user_starts_fresh(cx: &mut gpui::TestAppContext) {
        let folder = scratch();
        let path = folder.join("script-inputs.json");
        let hunt = folder.join("hunt.ts");
        fs::write(&path, "{ \"oops\": ").unwrap();
        let store = open(&path);
        assert_eq!(store.saved(&hunt), Supplied::StoreUnreadable);

        assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"oops\": ");

        cx.update(|cx| {
            cx.set_global(store);
            Recovery::shown(&hunt, cx).run(&hunt, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| saved(&hunt, cx)),
            Supplied::Values(Values::new())
        );
        assert!(!path.exists());
        let backups: Vec<String> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with(".json.bad"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read_to_string(folder.join(&backups[0])).unwrap(),
            "{ \"oops\": "
        );

        assert_eq!(open(&path).saved(&hunt), Supplied::Values(Values::new()));
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_failed_backup_leaves_the_unreadable_file_alone(cx: &mut gpui::TestAppContext) {
        let folder = scratch();
        let path = folder.join("script-inputs.json");
        fs::write(&path, "[]").unwrap();
        let store = open(&path);
        let writable = fs::metadata(&folder).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&folder, locked).unwrap();

        let hunt = folder.join("hunt.ts");
        cx.update(|cx| {
            cx.set_global(store);
            Recovery::shown(&hunt, cx).run(&hunt, cx);
        });
        cx.run_until_parked();
        assert!(cx.read(|cx| matches!(Recovery::shown(&hunt, cx).problem(), Problem::Io(_))));
        assert_eq!(cx.read(|cx| saved(&hunt, cx)), Supplied::StoreUnreadable);
        assert_eq!(fs::read_to_string(&path).unwrap(), "[]");

        fs::set_permissions(&folder, writable).unwrap();
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn retry_reads_repaired_inputs_without_resetting_other_edits(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let a = dir.path().join("hunt.ts");
        let b = dir.path().join("daily.ts");
        let store = open(&legacy);
        let key = store.key(&a).unwrap();
        let file = store.folder.join(&key.filename);
        fs::create_dir(&file).unwrap();
        cx.update(|cx| {
            init(legacy.clone(), cx);
            assert_eq!(saved(&a, cx), Supplied::StoreUnreadable);
            let recovery = Recovery::shown(&a, cx);
            assert!(matches!(recovery.problem(), Problem::Io(_)));
            fs::remove_dir(&file).unwrap();
            data_file::write_json(
                &file,
                &json!({"version":1, "script":key.script, "current":{"count":3}}),
            )
            .unwrap();
            recovery.run(&a, cx);
            save(&b, values(json!({"count":4})), cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(inputs(&a, cx).unwrap().current["count"], 3);
            assert_eq!(inputs(&b, cx).unwrap().current["count"], 4);
        });
    }

    #[gpui::test]
    fn recovery_rechecks_a_damaged_file_and_preserves_newer_schemas(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let script = dir.path().join("hunt.ts");
        let store = open(&legacy);
        let key = store.key(&script).unwrap();
        let path = store.folder.join(&key.filename);
        for replacement in [
            json!({"version": 1, "script": key.script, "current":{"count":12}}),
            json!({"version": 2, "new": []}),
        ] {
            fs::write(&path, "{").unwrap();
            cx.update(|cx| {
                init(legacy.clone(), cx);
                let stale = Recovery::shown(&script, cx);
                assert!(matches!(stale.problem(), Problem::Corrupt(_)));
                data_file::write_json(&path, &replacement).unwrap();
                stale.run(&script, cx);
            });
            cx.run_until_parked();
            cx.read(|cx| {
                if replacement["version"] == 1 {
                    assert_eq!(inputs(&script, cx).unwrap().current["count"], 12);
                } else {
                    assert!(matches!(
                        Recovery::shown(&script, cx).problem(),
                        Problem::Unsupported
                    ));
                }
            });
            assert_eq!(data_file::read_json(&path).unwrap(), Some(replacement));
        }
    }

    #[gpui::test]
    fn a_stale_writer_cannot_replace_another_copys_inputs(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let script = dir.path().join("hunt.ts");
        let stale = open(&legacy);
        cx.update(|cx| {
            init(legacy.clone(), cx);
            save(&script, values(json!({"count":10})), cx);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            cx.set_global(stale);
            save(&script, values(json!({"count":11})), cx);
            save(&script, values(json!({"count":12})), cx);
        });
        cx.run_until_parked();
        assert!(cx.read(|cx| unsaved(&script, cx)));
        assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 10);
    }
}
