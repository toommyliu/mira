use std::{collections::BTreeSet, os::unix::fs::MetadataExt as _};

use super::*;

#[derive(Serialize, Deserialize)]
struct Receipt {
    version: u32,
    source: [u8; 32],
    scripts: BTreeMap<PathBuf, Imported>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    history: BTreeMap<PathBuf, Values>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    package_baselines: BTreeMap<PathBuf, PackageBaseline>,
    conflicts: BTreeMap<PathBuf, [u8; 32]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending: BTreeMap<PathBuf, Pending>,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    before: Revision,
    values: Values,
}

// A failed write and a later deletion can leave identical contents. Mira
// replaces files atomically, so keep the original file identity as well.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Revision {
    device: u64,
    inode: u64,
    modified: (i64, i64),
}

impl Revision {
    fn read(path: &Path) -> io::Result<Self> {
        let file = fs::metadata(path)?;
        Ok(Self {
            device: file.dev(),
            inode: file.ino(),
            modified: (file.mtime(), file.mtime_nsec()),
        })
    }
}

// Multiple loose paths can be adopted into one package file.
type Owners = HashMap<Identity, Vec<PathBuf>>;

#[derive(Default, Serialize, Deserialize)]
struct PackageBaseline {
    confirmed: Values,
    // A rejected field is not new, but its value cannot authorize an overwrite.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    unconfirmed: BTreeSet<String>,
}

impl PackageBaseline {
    fn observe(&mut self, observed: &Values, saved: Option<&Values>) {
        for (name, value) in observed {
            if saved.and_then(|fields| fields.get(name)) == Some(value) {
                self.unconfirmed.remove(name);
                self.confirmed.insert(name.clone(), value.clone());
            } else if !self.confirmed.contains_key(name) {
                self.unconfirmed.insert(name.clone());
            }
        }
    }
}

impl Receipt {
    // Old clients keep fields from previous occupants of a path. Only a later
    // edit to one of those fields belongs to the new script.
    fn retire(&mut self, path: &Path, owners: &mut Owners) -> io::Result<()> {
        if let Some(previous) = self.scripts.remove(path) {
            if let Some(paths) = owners.get_mut(&previous.script) {
                paths.retain(|owner| owner != path);
                if paths.is_empty() {
                    owners.remove(&previous.script);
                }
            }
            if matches!(previous.script, Identity::Package { .. }) {
                self.package_baselines
                    .entry(previous.script.filename()?)
                    .or_default()
                    .observe(&previous.values, None);
            }
            self.history
                .entry(path.to_owned())
                .or_default()
                .extend(previous.values);
        }
        Ok(())
    }

    fn track(&mut self, path: PathBuf, script: Identity) -> &mut Values {
        &mut self
            .scripts
            .entry(path)
            .or_insert_with(|| Imported {
                script,
                values: Values::new(),
            })
            .values
    }

    // Path values tell us which legacy fields changed. The package baseline
    // follows confirmed writes across all paths, regardless of retirement order.
    fn baseline(&self, path: &Path, key: &Path) -> Option<&Values> {
        self.package_baselines
            .get(key)
            .map(|baseline| &baseline.confirmed)
            .or_else(|| self.scripts.get(path).map(|entry| &entry.values))
    }

    fn backup_conflicts(&self, legacy: &Path, digest: &[u8; 32], bytes: &[u8]) -> io::Result<()> {
        if self.conflicts.values().any(|hash| hash == digest) {
            backup(legacy, digest, bytes)?;
        }
        Ok(())
    }

    fn save(&self, path: &Path, replace: bool) -> io::Result<()> {
        publish(path, &serde_json::to_vec(self)?, replace)
    }
}

pub(crate) fn dismiss_conflict(script: &Path, shown: &Path, cx: &mut App) {
    let store = cx.global::<Store>();
    let Some(key) = store.key(script) else { return };
    let key = key.filename.clone();
    let shown = shown.to_owned();
    let folder = store.folder.clone();
    let legacy = store.legacy.clone();
    let job = cx.background_spawn(async move {
        let _lock = lock(&folder)?;
        let record = legacy.with_extension("migration.json");
        let mut receipt: Receipt = recovery::decode(&fs::read(&record)?)?;
        if receipt
            .conflicts
            .get(&key)
            .is_some_and(|hash| conflict_path(&legacy, hash) == shown)
        {
            receipt.conflicts.remove(&key);
            receipt.save(&record, true)?;
        }
        Ok::<_, Problem>((key, shown))
    });
    cx.spawn(async move |cx| match job.await {
        Ok((key, shown)) => cx.update(|cx| {
            if cx.global::<Store>().conflicts.get(&key) == Some(&shown) {
                cx.global_mut::<Store>().conflicts.remove(&key);
            }
        }),
        Err(error) => tracing::error!(%error, "couldn't dismiss the input conflict"),
    })
    .detach();
}

#[derive(Serialize, Deserialize)]
struct Imported {
    script: Identity,
    values: Values,
}

struct Import {
    path: PathBuf,
    key: PathBuf,
    script: Option<Identity>,
    values: Values,
    file: Option<File>,
    conflict: bool,
}

fn publish(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    persist(path, bytes, replace)?;
    fs::File::open(path.parent().unwrap())?.sync_all()
}

fn persist(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let staged = data_file::stage(path, bytes, 0o600)?;
    staged.as_file().sync_all()?;
    if fs::read(staged.path())? != bytes {
        return Err(io::Error::other("Couldn't verify saved inputs"));
    }
    if replace {
        staged.persist(path)?;
    } else {
        staged.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) fn publish_file(path: &Path, file: &File, expected: Option<&File>) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(file)?;
    if File::parse(path, &bytes).as_ref().ok() != Some(file) {
        return Err(io::Error::other("Couldn't verify migrated inputs"));
    }
    if let Some(expected) = expected
        && File::read(path).as_ref().ok() != Some(expected)
    {
        return Err(io::Error::other("Saved inputs changed during migration"));
    }
    persist(path, &bytes, expected.is_some())
}

fn reset_keys(folder: &Path) -> io::Result<HashSet<PathBuf>> {
    let mut keys = HashSet::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(mut stem) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".json.bad"))
        else {
            continue;
        };
        let bytes = fs::read(entry.path()).ok();
        // move_aside appends a timestamp and an optional collision counter.
        for _ in 0..2 {
            let Some((key, suffix)) = stem.rsplit_once('-') else {
                break;
            };
            if suffix.parse::<u64>().is_err() {
                break;
            }
            let original = PathBuf::from(format!("{key}.json"));
            // Adoption also archives loose inputs, but only Start Fresh archives corrupt ones.
            if bytes
                .as_ref()
                .is_some_and(|bytes| File::parse(&original, bytes).is_ok())
            {
                break;
            }
            keys.insert(original);
            stem = key;
        }
    }
    Ok(keys)
}

impl Receipt {
    fn read(record: &Path, prior: Option<&[u8]>) -> Result<Self, Problem> {
        Ok(match prior {
            None => Receipt {
                version: 1,
                source: [0; 32],
                scripts: BTreeMap::new(),
                history: BTreeMap::new(),
                package_baselines: BTreeMap::new(),
                conflicts: BTreeMap::new(),
                pending: BTreeMap::new(),
            },
            Some(bytes) => match recovery::decode::<Receipt>(bytes) {
                Ok(receipt) if receipt.version == 1 => receipt,
                Err(Problem::Unsupported) => return Err(Problem::Unsupported),
                _ => return Err(Problem::Record(record.to_owned())),
            },
        })
    }
}

fn conflict_path(legacy: &Path, hash: &[u8; 32]) -> PathBuf {
    legacy.with_extension(format!("conflict-{}.json", hex::encode(hash)))
}

fn backup(legacy: &Path, hash: &[u8; 32], bytes: &[u8]) -> io::Result<()> {
    let path = conflict_path(legacy, hash);
    if read_optional(&path)?.as_deref() != Some(bytes) {
        publish(&path, bytes, false)?;
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Adopted {
    pub(super) conflicts: HashMap<PathBuf, PathBuf>,
    pub(super) errors: HashMap<PathBuf, io::Error>,
    pub(super) completed: HashMap<PathBuf, File>,
}

pub(super) fn adopt(legacy: &Path, folder: &Path, moves: &[Adoption]) -> Result<Adopted, Problem> {
    let record = legacy.with_extension("migration.json");
    let prior = read_optional(&record)?;
    let mut receipt = Receipt::read(&record, prior.as_deref())?;
    let mut adopted = Adopted::default();
    let mut changed = false;
    let mut targets = HashMap::new();
    let mut archive = Vec::new();
    for item in moves {
        match item.publish(folder) {
            Ok(Publication::Published(bytes)) => {
                archive.push(&item.old);
                targets.insert(&item.loose.script, item);
                if let Some(hash) = receipt.conflicts.remove(&item.old) {
                    receipt.conflicts.insert(item.key.clone(), hash);
                    changed = true;
                }
                if item.file.inputs != item.loose.inputs {
                    let hash = Sha256::digest(&bytes).into();
                    backup(legacy, &hash, &bytes)?;
                    receipt.conflicts.insert(item.key.clone(), hash);
                    changed = true;
                }
            }
            Ok(Publication::AlreadyAdopted(file)) => {
                if item.unsaved && item.loose.inputs != file.inputs {
                    let bytes =
                        serde_json::to_vec_pretty(&*item.loose).map_err(io::Error::other)?;
                    let hash = Sha256::digest(&bytes).into();
                    backup(legacy, &hash, &bytes)?;
                    receipt.conflicts.insert(item.key.clone(), hash);
                    changed = true;
                }
                adopted.completed.insert(item.key.clone(), file);
            }
            Err(error) => {
                tracing::error!(%error, "couldn't move saved package inputs");
                adopted.errors.insert(item.old.clone(), error);
                continue;
            }
        }
        if let Some(hash) = receipt.conflicts.get(&item.key) {
            adopted
                .conflicts
                .insert(item.key.clone(), conflict_path(legacy, hash));
        }
    }
    for imported in receipt.scripts.values_mut() {
        if let Some(item) = targets.get(&imported.script) {
            receipt
                .package_baselines
                .entry(item.key.clone())
                .or_default()
                .observe(&imported.values, Some(&item.file.inputs.current));
            imported.script = item.file.script.clone();
            changed = true;
        }
    }
    if !archive.is_empty() {
        fs::File::open(folder)?.sync_all()?;
    }
    if changed {
        receipt.save(&record, prior.is_some())?;
    }
    for old in archive {
        if let Err(error) = data_file::move_aside(&folder.join(old)) {
            tracing::warn!(%error, "couldn't archive loose script inputs");
        }
    }
    Ok(adopted)
}

impl Store {
    pub(super) fn migrate(&mut self, progress: impl FnMut(usize, usize)) -> Result<(), Problem> {
        let record = self.legacy.with_extension("migration.json");
        let prior = read_optional(&record)?;
        let mut receipt = Receipt::read(&record, prior.as_deref())?;
        if let Some(bytes) = read_optional(&self.legacy)? {
            let digest = Sha256::digest(&bytes).into();
            if digest != receipt.source || !receipt.pending.is_empty() {
                let old = recovery::decode(&bytes)?;
                self.import(&mut receipt, old, digest, &bytes, progress)?;
                receipt.backup_conflicts(&self.legacy, &digest, &bytes)?;
                receipt.source = digest;
                if read_optional(&self.legacy)?.as_ref() != Some(&bytes) {
                    return Err(io::Error::other(
                        "Legacy inputs changed during migration. Retry to import them.",
                    )
                    .into());
                }
                fs::File::open(&self.folder)?.sync_all()?;
                receipt.save(&record, prior.is_some())?;
            }
        }
        for (key, hash) in receipt.conflicts {
            let path = conflict_path(&self.legacy, &hash);
            if path.try_exists()? {
                self.conflicts.insert(key, path);
            }
        }
        Ok(())
    }

    fn legacy_identity(
        &self,
        path: &Path,
        previous: Option<&Imported>,
        old: &BTreeMap<PathBuf, Values>,
        owners: &Owners,
    ) -> Identity {
        let script = self.packages.identify(path);
        if let Identity::Loose { path: target } = &script
            && previous.is_none_or(|entry| entry.script != script)
            && (old.contains_key(target) || owners.contains_key(&script))
        {
            return Identity::Loose {
                path: path.to_owned(),
            };
        }
        script
    }

    fn reconcile_pending(
        &self,
        receipt: &mut Receipt,
        old: &BTreeMap<PathBuf, Values>,
        owners: &mut Owners,
        digest: [u8; 32],
    ) -> Result<(), Problem> {
        let mut edited = HashMap::new();
        for (path, pending) in std::mem::take(&mut receipt.pending) {
            let Some(previous) = receipt.scripts.get_mut(&path) else {
                continue;
            };
            let key = previous.script.filename()?;
            let moved = self.legacy_identity(&path, Some(previous), old, owners) != previous.script;
            let observed = moved.then(|| pending.values.clone());
            if let Some(file) = self.files.get(&key) {
                let changed = Revision::read(&self.folder.join(&key))? != pending.before;
                let mut observed_fields = pending.values;
                let baseline = receipt
                    .package_baselines
                    .get(&key)
                    .map(|baseline| &baseline.confirmed)
                    .unwrap_or(&previous.values);
                let current = &file.inputs.current;
                observed_fields.retain(|name, value| {
                    if current.get(name) == Some(value) {
                        return true;
                    }
                    let deleted = changed && !current.contains_key(name);
                    if deleted || current.get(name) != baseline.get(name) {
                        edited
                            .entry(&file.script)
                            .or_insert_with(Vec::new)
                            .push((name.clone(), current.get(name)));
                    }
                    // Remember a deletion without confirming the pending value.
                    deleted
                });
                if matches!(previous.script, Identity::Package { .. }) {
                    receipt
                        .package_baselines
                        .entry(key)
                        .or_default()
                        .observe(&observed_fields, Some(current));
                }
                previous.values.extend(observed_fields);
            }
            if let Some(observed) = observed {
                // Only confirmed writes advance the package baseline, but every
                // pending field was already present at the old legacy path.
                receipt.retire(&path, owners)?;
                receipt.history.entry(path).or_default().extend(observed);
            }
        }
        if !edited.is_empty() {
            for (path, incoming) in old {
                let script = self.legacy_identity(path, receipt.scripts.get(path), old, owners);
                if let Some(fields) = edited.get(&script)
                    && fields.iter().any(|(name, current)| {
                        incoming
                            .get(name)
                            .is_some_and(|value| Some(value) != *current)
                    })
                {
                    receipt.conflicts.insert(script.filename()?, digest);
                }
            }
        }
        Ok(())
    }

    fn import(
        &mut self,
        receipt: &mut Receipt,
        mut old: BTreeMap<PathBuf, Values>,
        digest: [u8; 32],
        bytes: &[u8],
        mut progress: impl FnMut(usize, usize),
    ) -> Result<(), Problem> {
        let mut owners = Owners::new();
        for (path, imported) in &receipt.scripts {
            owners
                .entry(imported.script.clone())
                .or_default()
                .push(path.clone());
        }
        self.reconcile_pending(receipt, &old, &mut owners, digest)?;
        let total = old.len();
        if total == 0 {
            return Ok(());
        }
        progress(0, total);
        let reset = reset_keys(&self.folder)?;
        let mut plan: Vec<Import> = Vec::new();
        let mut destinations: HashMap<PathBuf, usize> = HashMap::new();
        let mut done = 0;
        while let Some((path, mut incoming)) = old.pop_first() {
            let before = receipt.scripts.get(&path);
            let history = receipt.history.get(&path);
            if before.is_some() || history.is_some() {
                incoming.retain(|name, value| {
                    before
                        .and_then(|p| p.values.get(name))
                        .or_else(|| history?.get(name))
                        != Some(value)
                });
                if incoming.is_empty() {
                    done += 1;
                    progress(done, total);
                    continue;
                }
            }
            let script = self.legacy_identity(&path, before, &old, &owners);
            if let Some(previous) = before
                && previous.script != script
            {
                receipt.retire(&path, &mut owners)?;
            }
            let key = script.filename()?;
            let tracked = receipt.scripts.contains_key(&path);
            if matches!(script, Identity::Package { .. })
                && let Some(paths) = owners.get(&script)
            {
                let mut retired = Vec::new();
                for owner in paths {
                    if owner != &path
                        && receipt.scripts.contains_key(owner)
                        && (!owner.try_exists()? || self.packages.identify(owner) != script)
                    {
                        retired.push(owner.clone());
                    }
                }
                for owner in retired {
                    receipt.retire(&owner, &mut owners)?;
                }
            }
            let collision = !tracked && owners.contains_key(&script);
            if !tracked && !collision {
                owners.insert(script.clone(), vec![path.clone()]);
            }
            let baseline = receipt.baseline(&path, &key);
            let values = incoming.clone();
            let (mut file, mut conflict) =
                if collision || (baseline.is_none() && reset.contains(&key)) {
                    (None, true)
                } else {
                    self.merge(
                        &key,
                        &script,
                        baseline,
                        receipt.package_baselines.get(&key).map(|b| &b.unconfirmed),
                        &mut incoming,
                    )?
                };
            // Two adopted paths can share a package file. Both merges read the
            // same original, so publishing a second result would undo the first.
            if file.is_some() {
                let first = *destinations.entry(key.clone()).or_insert(plan.len());
                if let Some(planned) = plan.get(first) {
                    conflict |= planned.file != file;
                    file = None;
                }
            }
            if baseline.is_some() && file.is_some() {
                if !tracked {
                    receipt.track(path.clone(), script.clone());
                }
                let before = Revision::read(&self.folder.join(&key))?;
                receipt.pending.insert(
                    path.clone(),
                    Pending {
                        before,
                        values: incoming,
                    },
                );
            }
            plan.push(Import {
                path,
                key,
                script: (!collision).then_some(script),
                values,
                file,
                conflict,
            });
        }

        if !receipt.pending.is_empty() {
            // A retry can itself be interrupted. Persist any conflicts found
            // during reconciliation before the journal marks those edits seen.
            receipt.backup_conflicts(&self.legacy, &digest, bytes)?;
            receipt.save(&self.legacy.with_extension("migration.json"), true)?;
            receipt.pending.clear();
        }
        for import in plan {
            let key = import.key;
            if let Some(file) = import.file {
                let saved = self.files.get(&key).map(Arc::as_ref);
                publish_file(&self.folder.join(&key), &file, saved)?;
                self.files.insert(key.clone(), Arc::new(file));
            }
            if import.conflict {
                receipt.conflicts.insert(key.clone(), digest);
            }
            if let Some(script) = import.script {
                if matches!(script, Identity::Package { .. }) {
                    let saved = self.files.get(&key).map(|file| &file.inputs.current);
                    receipt
                        .package_baselines
                        .entry(key)
                        .or_default()
                        .observe(&import.values, saved);
                }
                receipt.track(import.path, script).extend(import.values);
            } else {
                receipt
                    .history
                    .entry(import.path)
                    .or_default()
                    .extend(import.values);
            }
            done += 1;
            progress(done, total);
        }
        Ok(())
    }

    fn merge(
        &self,
        key: &Path,
        script: &Identity,
        baseline: Option<&Values>,
        unconfirmed: Option<&BTreeSet<String>>,
        incoming: &mut Values,
    ) -> Result<(Option<File>, bool), Problem> {
        if let Some(problem) = self.damaged.get(key) {
            if let Problem::Io(error) | Problem::Adoption(_, error) = problem.as_ref() {
                return Err(io::Error::new(error.kind(), error.to_string()).into());
            }
            return Ok((None, true));
        }
        let Some(existing) = self.files.get(key) else {
            if baseline.is_some() {
                return Ok((None, true));
            }
            let file = File {
                version: 1,
                script: script.clone(),
                inputs: Inputs {
                    current: std::mem::take(incoming),
                    ..Inputs::default()
                },
            };
            return Ok((Some(file), false));
        };
        if existing.script != *script {
            return Ok((None, true));
        }
        let mut file = (**existing).clone();
        let current = &mut file.inputs.current;
        let mut conflict = false;
        incoming.retain(|name, value| {
            let previous = baseline.and_then(|values| values.get(name));
            if previous == Some(value) || current.get(name) == Some(value) {
                return false;
            }
            if current.get(name) != previous
                || unconfirmed.is_some_and(|fields| fields.contains(name))
            {
                conflict = true;
                return false;
            }
            current.insert(name.clone(), value.clone());
            true
        });
        Ok(((!incoming.is_empty()).then_some(file), conflict))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn first_receipt_respects_start_fresh_and_imports_unrelated_missing_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let folder = legacy.with_extension("d");
        let reset = dir.path().join("daily-hunt.ts");
        let missing = dir.path().join("daily.ts");
        let open = || Store::open(legacy.clone(), folder.clone());
        let key = open().key(&reset).unwrap().filename.clone();
        let file = folder.join(&key);
        fs::write(&file, "{").unwrap();
        let backup = data_file::move_aside(&file).unwrap();
        data_file::write_json(
            &legacy,
            &json!({(reset.display().to_string()): {"count":1}, (missing.display().to_string()): {"count":2}}),
        )
        .unwrap();

        for _ in 0..2 {
            let store = open();
            assert!(store.inputs(&reset).unwrap().current.is_empty());
            assert_eq!(store.inputs(&missing).unwrap().current["count"], 2);
            assert_eq!(
                fs::read(&store.conflicts[&key]).unwrap(),
                fs::read(&legacy).unwrap()
            );
        }
        assert_eq!(fs::read(&backup).unwrap(), b"{");
        assert!(!file.exists());
    }

    #[test]
    fn a_second_interruption_keeps_the_first_scripts_conflict_backup() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let folder = legacy.with_extension("d");
        let first = dir.path().join("a.ts");
        let last = dir.path().join("b.ts");
        let open = || Store::open(legacy.clone(), folder.clone());
        let write = |a, b| {
            data_file::write_json(
                &legacy,
                &BTreeMap::from([(&first, json!({"count":a})), (&last, json!({"count":b}))]),
            )
            .unwrap();
        };
        write(1, 1);
        let store = open();
        let key = &store.key(&first).unwrap().filename;
        let target = folder.join(key);
        let blocked =
            data_file::block_replacement(folder.join(&store.key(&last).unwrap().filename));
        write(2, 2);
        let conflicting = fs::read(&legacy).unwrap();
        assert!(matches!(open().open_error(), Some(Problem::Io(_))));
        let mut local = File::read(&target).unwrap();
        assert_eq!(local.inputs.current.remove("count"), Some(json!(2)));
        data_file::write_json(&target, &local).unwrap();
        assert!(matches!(open().open_error(), Some(Problem::Io(_))));
        drop(blocked);
        write(2, 3);
        let retry = open();
        assert_eq!(retry.inputs(&first).unwrap(), &local.inputs);
        assert_eq!(retry.inputs(&last).unwrap().current["count"], 3);
        assert_eq!(fs::read(&retry.conflicts[key]).unwrap(), conflicting);
    }

    #[test]
    fn retry_reconciles_a_reverted_source_after_partial_or_complete_publication() {
        for interrupt in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let legacy = dir.path().join("inputs.json");
            let folder = legacy.with_extension("d");
            let open = || Store::open(legacy.clone(), folder.clone());
            let first = dir.path().join("a.ts");
            let last = dir.path().join("b.ts");
            let write = |count| {
                let values = json!({"count": count, "local": count, "edited": count});
                data_file::write_json(
                    &legacy,
                    &BTreeMap::from([(&first, &values), (&last, &values)]),
                )
                .unwrap();
            };
            write(1);
            let original = fs::read(&legacy).unwrap();
            let store = open();
            let key = &store.key(&first).unwrap().filename;
            let path = folder.join(key);
            let mut local = File::read(&path).unwrap();
            local.inputs.current.insert("local".into(), json!(2));
            data_file::write_json(&path, &local).unwrap();
            let last_path = folder.join(&store.key(&last).unwrap().filename);
            write(2);
            let blocked = interrupt.then(|| data_file::block_replacement(&last_path));
            let failed =
                Store::open_with_progress(legacy.clone(), folder.clone(), |done, total| {
                    let revert_at = if interrupt { 1 } else { total };
                    if done == revert_at {
                        let mut published = File::read(&path).unwrap();
                        assert_eq!(published.inputs.current["count"], 2);
                        published.inputs.current.insert("edited".into(), json!(9));
                        data_file::write_json(&path, &published).unwrap();
                        fs::write(&legacy, &original).unwrap();
                    }
                });
            assert!(matches!(failed.open_error(), Some(Problem::Io(_))));
            drop(blocked);

            local.inputs.current.insert("edited".into(), json!(9));
            for _ in 0..2 {
                let retry = open();
                assert_eq!(retry.inputs(&first).unwrap(), &local.inputs);
                assert_eq!(fs::read(&retry.conflicts[key]).unwrap(), original);
                assert_eq!(retry.inputs(&last).unwrap().current["count"], 1);
            }
        }
    }
}
