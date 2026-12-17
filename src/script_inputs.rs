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

pub(crate) fn copy_for_preview(home: &Path, preview: &Path) -> io::Result<()> {
    let inputs = home.join("inputs");
    if !inputs.try_exists()? {
        return Ok(());
    }
    let target = preview.join("inputs");
    fs::create_dir(&target)?;
    let roots = ["scripts", "packages", "skua"]
        .map(|name| (canonical(&home.join(name)), canonical(&preview.join(name))));
    for entry in fs::read_dir(inputs)? {
        let entry = entry?;
        let source = entry.path();
        if source.extension().is_none_or(|ext| ext != "json") || !entry.file_type()?.is_file() {
            continue;
        }
        // Loose scripts include their absolute path in both the file and its name.
        if let Ok(mut file) = File::read(&source)
            && let Identity::Loose { path } = &mut file.script
            && let Some(new) = roots
                .iter()
                .find_map(|(from, to)| path.strip_prefix(from).ok().map(|suffix| to.join(suffix)))
        {
            *path = new;
            data_file::write_json(&target.join(file.script.filename()?), &file)?;
        } else {
            fs::copy(&source, target.join(entry.file_name()))?;
        }
    }
    Ok(())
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
    fn preview_preserves_settings_for_copied_and_external_scripts() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("Mira");
        let preview = temp.path().join("preview");
        let external = temp.path().join("external.ts");
        let selected = Uuid::new_v4();
        for folder in [&home, &preview] {
            fs::create_dir_all(folder.join("scripts")).unwrap();
            fs::write(folder.join("scripts/farm.ts"), "").unwrap();
        }
        fs::write(&external, "").unwrap();
        let inputs = home.join("inputs");
        fs::create_dir(&inputs).unwrap();
        for path in [&home.join("scripts/farm.ts"), &external] {
            let script = Identity::Loose {
                path: canonical(path),
            };
            data_file::write_json(
                &inputs.join(script.filename().unwrap()),
                &json!({
                    "version": 1, "script": script, "current": {"quantity": 500},
                    "selectedPresetId": selected,
                    "presets": [{"id": selected, "name": "Daily", "values": {"quantity": 500}}]
                }),
            )
            .unwrap();
        }
        copy_for_preview(&home, &preview).unwrap();
        for folder in [&home, &preview] {
            let store = Store::open(folder.join("legacy"), folder.join("inputs"));
            for path in [&folder.join("scripts/farm.ts"), &external] {
                let inputs = store.for_launch(path).unwrap();
                assert_eq!(inputs.current["quantity"], 500);
                assert_eq!(inputs.selected().unwrap().name, "Daily");
            }
        }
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
        let mut broken = open(&legacy);
        assert_eq!(broken.saved(&farm), Supplied::StoreUnreadable);
        assert_eq!(broken.saved(&missing), reopened.saved(&missing));
        broken
            .start_fresh(&farm, broken.key(&farm).as_deref())
            .unwrap();
        assert!(data_file::backed_up(&broken.folder, "{"));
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

    #[test]
    fn an_unreadable_file_is_kept_until_the_user_starts_fresh() {
        let folder = scratch();
        let path = folder.join("script-inputs.json");
        let hunt = folder.join("hunt.ts");
        fs::write(&path, "{ \"oops\": ").unwrap();
        let mut store = open(&path);
        assert_eq!(store.saved(&hunt), Supplied::StoreUnreadable);

        assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"oops\": ");

        store.start_fresh(&folder.join("hunt.ts"), None).unwrap();
        assert_eq!(store.saved(&hunt), Supplied::Values(Values::new()));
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

    #[test]
    fn a_failed_backup_leaves_the_unreadable_file_alone() {
        let folder = scratch();
        let path = folder.join("script-inputs.json");
        fs::write(&path, "[]").unwrap();
        let mut store = open(&path);
        let writable = fs::metadata(&folder).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&folder, locked).unwrap();

        assert!(store.start_fresh(&folder.join("hunt.ts"), None).is_err());
        assert_eq!(
            store.saved(&folder.join("hunt.ts")),
            Supplied::StoreUnreadable
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "[]");

        fs::set_permissions(&folder, writable).unwrap();
        fs::remove_dir_all(folder).unwrap();
    }
}
