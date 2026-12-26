use std::os::unix::fs::MetadataExt as _;

use super::*;

type Digest = [u8; 32];

// Legacy clients save by absolute path. A path can outlive its script, and
// several paths can eventually point at the same package input file.
#[derive(Default, Serialize, Deserialize)]
struct LegacySource {
    owner: Option<Identity>,
    seen: Values,
}

#[derive(Serialize, Deserialize)]
enum LegacyField {
    Imported(serde_json::Value),
    Protected,
}

type Baseline = BTreeMap<String, LegacyField>;

#[derive(Serialize, Deserialize)]
struct Receipt {
    version: u32,
    source: Option<Digest>,
    paths: BTreeMap<PathBuf, LegacySource>,
    // Only values confirmed at the destination can authorize a later update.
    baselines: BTreeMap<PathBuf, Baseline>,
    conflicts: BTreeMap<PathBuf, Digest>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending: BTreeMap<PathBuf, PendingMigration>,
}

#[derive(Serialize, Deserialize)]
struct PendingMigration {
    paths: Vec<PathBuf>,
    before: Option<Revision>,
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

impl Receipt {
    fn read(record: &Path) -> Result<Self, RecoveryProblem> {
        let Some(bytes) = read_optional(record)? else {
            return Ok(Self {
                version: 1,
                source: None,
                paths: BTreeMap::new(),
                baselines: BTreeMap::new(),
                conflicts: BTreeMap::new(),
                pending: BTreeMap::new(),
            });
        };
        match recovery::decode::<Self>(&bytes) {
            Ok(receipt) => Ok(receipt),
            Err(RecoveryProblem::Unsupported) => Err(RecoveryProblem::Unsupported),
            _ => Err(RecoveryProblem::Record(record.to_owned())),
        }
    }

    fn save(&self, record: &Path) -> io::Result<()> {
        publish(record, &serde_json::to_vec(self)?, record.try_exists()?)
    }

    // Check the original destination before adoption can change its identity.
    // A new revision with the old contents may be a deliberate local restore.
    fn reconcile(&mut self, store: &ScriptInputStore) -> Result<(), RecoveryProblem> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.refresh_owners(&store.packages)?;
        for (key, pending) in std::mem::take(&mut self.pending) {
            let invalid = || RecoveryProblem::Record(store.legacy.with_extension("migration.json"));
            let file = store.files.get(&key);
            let revision = file
                .map(|_| Revision::read(&store.folder.join(&key)))
                .transpose()?;
            let current = file.map(|f| &f.inputs.current);
            let baseline = self.baselines.entry(key.clone()).or_default();
            let mut retry = Vec::new();
            for (name, value) in pending.values {
                if current.and_then(|v| v.get(&name)) == Some(&value) {
                    // A first import has no prior version to compare. Recheck
                    // equality against the latest legacy file before trusting it.
                    if pending.before.is_some() {
                        baseline.insert(name, LegacyField::Imported(value));
                        continue;
                    }
                } else if revision != pending.before || store.damaged.contains_key(&key) {
                    baseline.insert(name.clone(), LegacyField::Protected);
                }
                retry.push(name);
            }
            if pending.before.is_none() && file.is_none() && baseline.is_empty() {
                self.baselines.remove(&key);
            }
            // Replay an unpublished edit only for the original script. A
            // surviving alias can still supply it after another path moves.
            for path in pending.paths {
                let source = self.paths.get_mut(&path).ok_or_else(invalid)?;
                let Some(owner) = &source.owner else { continue };
                if owner.filename()? != key {
                    return Err(invalid());
                }
                for name in &retry {
                    source.seen.remove(name);
                }
            }
        }
        Ok(())
    }

    // Resolve canonical owners first. A second legacy path can keep its own
    // file when the canonical target belongs to another path, including a link.
    fn refresh_owners(
        &mut self,
        packages: &Packages,
    ) -> Result<HashSet<Identity>, RecoveryProblem> {
        let mut owners = HashSet::new();
        let mut aliases = Vec::new();
        for (path, source) in &mut self.paths {
            let Some(owner) = &source.owner else { continue };
            let resolved = packages.identify(path).map_err(RecoveryProblem::Package)?;
            let active = match (owner, &resolved) {
                (Identity::Package { .. }, _) => owner == &resolved && path.try_exists()?,
                // A loose file can be adopted right after replay.
                (Identity::Loose { path: original }, Identity::Package { .. }) => {
                    !original.is_symlink()
                        && packages
                            .identify(original)
                            .map_err(RecoveryProblem::Package)?
                            == resolved
                }
                (Identity::Loose { path: original }, _)
                    if original == path && owner != &resolved =>
                {
                    aliases.push((source, resolved));
                    continue;
                }
                _ => owner == &resolved,
            };
            if active {
                owners.insert(owner.clone());
            } else {
                source.owner = None;
            }
        }
        for (source, target) in aliases {
            if owners.contains(&target) {
                owners.insert(source.owner.clone().unwrap());
            } else {
                source.owner = None;
            }
        }
        Ok(owners)
    }

    fn transfer(&mut self, item: &Adoption) {
        if let Some(loose) = self.baselines.remove(&item.old) {
            let target = self.baselines.entry(item.key.clone()).or_default();
            for (name, field) in loose {
                match field {
                    LegacyField::Imported(value)
                        if item.file.inputs.current.get(&name) == Some(&value) =>
                    {
                        target.insert(name, LegacyField::Imported(value));
                    }
                    _ => {
                        target.entry(name).or_insert(LegacyField::Protected);
                    }
                }
            }
        }
    }
}

pub(crate) fn dismiss_conflict(script: &Path, shown: &Path, cx: &mut App) {
    let store = cx.global::<ScriptInputStore>();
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
            receipt.save(&record)?;
        }
        Ok::<_, RecoveryProblem>((key, shown))
    });
    cx.spawn(async move |cx| match job.await {
        Ok((key, shown)) => cx.update(|cx| {
            if cx.global::<ScriptInputStore>().conflicts.get(&key) == Some(&shown) {
                cx.global_mut::<ScriptInputStore>().conflicts.remove(&key);
            }
        }),
        Err(error) => tracing::error!(%error, "couldn't dismiss the input conflict"),
    })
    .detach();
}

fn publish(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    persist(path, bytes, replace)?;
    fs::File::open(path.parent().unwrap())?.sync_all()
}

fn persist(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let staged = data_file::stage(path, bytes, 0o600)?;
    staged.as_file().sync_all()?;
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

pub(super) fn adopt(
    legacy: &Path,
    folder: &Path,
    moves: &[Adoption],
) -> Result<Adopted, RecoveryProblem> {
    let mut receipt = Receipt::read(&legacy.with_extension("migration.json"))?;
    receipt.adopt(legacy, folder, moves)
}

pub(super) fn retry_adoption(
    legacy: &Path,
    folder: &Path,
    key: &Key,
    target: Option<File>,
    old: PathBuf,
    mut loose: Arc<File>,
    mut failure: Option<SaveFailure>,
) -> Result<(Adoption, Adopted), RecoveryProblem> {
    let mut receipt = Receipt::read(&legacy.with_extension("migration.json"))?;
    // Compare with the last successful save before choosing between retrying
    // a failed write and accepting another instance's newer loose file.
    if let Some(saved) = read_saved(&folder.join(&old)).map_err(io::Error::other)?
        && saved != *loose
        && !matches!(&failure, Some(SaveFailure::Retry(Some(expected))) if saved == **expected)
    {
        if failure.take().is_some() {
            let bytes = serde_json::to_vec_pretty(&*loose).map_err(io::Error::other)?;
            let hash = Sha256::digest(&bytes).into();
            backup(legacy, &hash, &bytes)?;
            receipt.conflicts.insert(old.clone(), hash);
        }
        loose = Arc::new(saved);
    }
    let item = Adoption::new(
        old,
        loose,
        key.filename.clone(),
        key.script.clone(),
        target.map(Arc::new),
        failure,
    );
    let result = receipt.adopt(legacy, folder, std::slice::from_ref(&item))?;
    Ok((item, result))
}

impl Receipt {
    fn adopt(
        &mut self,
        legacy: &Path,
        folder: &Path,
        moves: &[Adoption],
    ) -> Result<Adopted, RecoveryProblem> {
        let mut adopted = Adopted::default();
        let mut targets = HashMap::new();
        let mut archive = Vec::new();
        let mut changed = false;
        for item in moves {
            // Another instance may have stopped in the middle of an import.
            // Leave both files in place until startup reconciles that write.
            if self.pending.contains_key(&item.old) || self.pending.contains_key(&item.key) {
                adopted.errors.insert(
                    item.old.clone(),
                    io::Error::other("Reopen Mira to finish importing saved inputs."),
                );
                continue;
            }
            let conflict = match item.publish(folder) {
                Ok(Publication::Published(bytes)) => {
                    archive.push(&item.old);
                    targets.insert(&item.loose.script, &item.file.script);
                    if self.baselines.contains_key(&item.old) {
                        self.transfer(item);
                        changed = true;
                    }
                    (item.file.inputs != item.loose.inputs).then_some(bytes)
                }
                Ok(Publication::AlreadyAdopted(file)) => {
                    let dirty = item.failure.is_some() && item.loose.inputs != file.inputs;
                    adopted.completed.insert(item.key.clone(), file);
                    dirty
                        .then(|| serde_json::to_vec_pretty(&*item.loose))
                        .transpose()
                        .map_err(io::Error::other)?
                }
                Err(error) => {
                    tracing::error!(%error, "couldn't move saved package inputs");
                    adopted.errors.insert(item.old.clone(), error);
                    continue;
                }
            };
            if let Some(bytes) = conflict {
                let hash = Sha256::digest(&bytes).into();
                backup(legacy, &hash, &bytes)?;
                self.conflicts.insert(item.key.clone(), hash);
                changed = true;
            }
            // The loose file is also archived. Prefer a separate backup of
            // any unsaved preset when both copies differ from the package.
            if let Some(hash) = self.conflicts.remove(&item.old) {
                self.conflicts.insert(item.key.clone(), hash);
                changed = true;
            }
            if let Some(hash) = self.conflicts.get(&item.key) {
                adopted
                    .conflicts
                    .insert(item.key.clone(), conflict_path(legacy, hash));
            }
        }
        for source in self.paths.values_mut() {
            if let Some(target) = source.owner.as_ref().and_then(|old| targets.get(old)) {
                source.owner = Some((*target).clone());
                changed = true;
            }
        }
        if !archive.is_empty() {
            fs::File::open(folder)?.sync_all()?;
        }
        if changed {
            self.save(&legacy.with_extension("migration.json"))?;
        }
        for old in archive {
            if let Err(error) = data_file::move_aside(&folder.join(old)) {
                tracing::warn!(%error, "couldn't archive loose script inputs");
            }
        }
        Ok(adopted)
    }
}

impl ScriptInputStore {
    pub(super) fn migrate(
        &mut self,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<(), RecoveryProblem> {
        let record = self.legacy.with_extension("migration.json");
        let mut receipt = Receipt::read(&record)?;
        receipt.reconcile(self)?;
        let moves = self.adoptions(None);
        if !moves.is_empty() {
            let adopted = receipt.adopt(&self.legacy, &self.folder, &moves)?;
            self.finish_adoptions(&moves, Ok(adopted));
        }
        if let Some(bytes) = read_optional(&self.legacy)? {
            let digest = Sha256::digest(&bytes).into();
            if receipt.source != Some(digest) {
                self.import(&mut receipt, digest, &bytes, &mut progress)?;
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

    fn import(
        &mut self,
        receipt: &mut Receipt,
        digest: Digest,
        bytes: &[u8],
        mut progress: impl FnMut(usize, usize),
    ) -> Result<(), RecoveryProblem> {
        let record = self.legacy.with_extension("migration.json");
        let old: BTreeMap<PathBuf, Values> = recovery::decode(bytes)?;
        let total = old.len();
        if total > 0 {
            progress(0, total);
        }
        let updates = self.plan(receipt, old, digest)?;
        if receipt.conflicts.values().any(|hash| *hash == digest) {
            backup(&self.legacy, &digest, bytes)?;
        }
        if !receipt.pending.is_empty() {
            receipt.source = None;
            receipt.save(&record)?;
        }
        let mut done = total - updates.len();
        for index in 1..=done {
            progress(index, total);
        }
        for (key, file) in updates {
            let expected = self.files.get(&key).map(Arc::as_ref);
            publish_file(&self.folder.join(&key), &file, expected)?;
            self.files.insert(key.clone(), Arc::new(file));
            let pending = receipt.pending.remove(&key).unwrap();
            receipt.baselines.entry(key).or_default().extend(
                pending
                    .values
                    .into_iter()
                    .map(|(k, v)| (k, LegacyField::Imported(v))),
            );
            done += 1;
            progress(done, total);
        }
        if read_optional(&self.legacy)?.as_deref() != Some(bytes) {
            return Err(io::Error::other(
                "Legacy inputs changed during migration. Retry to import them.",
            )
            .into());
        }
        fs::File::open(&self.folder)?.sync_all()?;
        receipt.source = Some(digest);
        receipt.save(&record)?;
        Ok(())
    }

    // Resolve ownership before merging so that renames and replacements are
    // independent of the order in which their paths appear in the legacy file.
    fn plan(
        &self,
        receipt: &mut Receipt,
        old: BTreeMap<PathBuf, Values>,
        digest: Digest,
    ) -> Result<Vec<(PathBuf, File)>, RecoveryProblem> {
        let mut owners = receipt.refresh_owners(&self.packages)?;
        let reset = reset_keys(&self.folder)?;
        let mut updates = Vec::new();
        let mut paths = old;
        while let Some((path, mut values)) = paths.pop_first() {
            let source = receipt.paths.entry(path.clone()).or_default();
            values.retain(|name, value| source.seen.get(name) != Some(value));
            if values.is_empty() {
                continue;
            }
            source.seen.extend(values.clone());
            let mut script = self
                .packages
                .identify(&path)
                .map_err(RecoveryProblem::Package)?;
            if let Identity::Loose { path: target } = &script
                && source.owner.as_ref() != Some(&script)
                && (paths.contains_key(target) || owners.contains(&script))
            {
                script = Identity::Loose { path: path.clone() };
            }
            let key = script.filename()?;
            if source.owner.as_ref() != Some(&script) && !owners.insert(script.clone()) {
                source.owner = None;
                receipt.conflicts.insert(key, digest);
                continue;
            }
            source.owner = Some(script.clone());
            let saved = self.files.get(&key);
            if let Some(RecoveryProblem::Io(error) | RecoveryProblem::Adoption(_, error)) =
                self.damaged.get(&key).map(Arc::as_ref)
            {
                return Err(io::Error::new(error.kind(), error.to_string()).into());
            }
            if self.damaged.contains_key(&key)
                || (saved.is_none()
                    && (receipt.baselines.contains_key(&key) || reset.contains(&key)))
            {
                receipt.conflicts.insert(key.clone(), digest);
                let baseline = receipt.baselines.entry(key).or_default();
                for name in values.keys() {
                    baseline.insert(name.clone(), LegacyField::Protected);
                }
                continue;
            }
            let baseline = receipt.baselines.entry(key.clone()).or_default();
            let current = saved.map(|f| &f.inputs.current);
            if merge(baseline, current, &mut values) {
                receipt.conflicts.insert(key.clone(), digest);
            }
            if values.is_empty() {
                continue;
            }
            // Aliases may propose the same update. Never publish two different
            // snapshots of a single destination.
            if let Some(first) = receipt.pending.get_mut(&key) {
                if first.values == values {
                    first.paths.push(path);
                } else {
                    receipt.conflicts.insert(key, digest);
                }
                continue;
            }
            let (mut file, before) = match saved {
                Some(file) => (
                    (**file).clone(),
                    Some(Revision::read(&self.folder.join(&key))?),
                ),
                None => (
                    File {
                        version: 1,
                        script,
                        inputs: ScriptInputs::default(),
                    },
                    None,
                ),
            };
            file.inputs.current.extend(values.clone());
            receipt.pending.insert(
                key.clone(),
                PendingMigration {
                    paths: vec![path],
                    before,
                    values,
                },
            );
            updates.push((key, file));
        }
        Ok(updates)
    }
}

// Retain just the fields to publish. A rejected value is still observed at
// its source, but cannot give a future import permission to overwrite a field.
fn merge(baseline: &mut Baseline, current: Option<&Values>, values: &mut Values) -> bool {
    let mut conflict = false;
    values.retain(|name, value| {
        let saved = current.and_then(|v| v.get(name));
        let prior = baseline.get(name);
        if saved == Some(value) {
            baseline
                .entry(name.clone())
                .or_insert_with(|| LegacyField::Imported(value.clone()));
            return false;
        }
        match prior {
            Some(LegacyField::Imported(previous)) if previous == value => false,
            Some(LegacyField::Imported(previous)) if saved == Some(previous) => true,
            None if saved.is_none() => true,
            _ => {
                baseline
                    .entry(name.clone())
                    .or_insert(LegacyField::Protected);
                conflict = true;
                false
            }
        }
    });
    conflict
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
        let open = || ScriptInputStore::open(legacy.clone(), folder.clone());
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
        let open = || ScriptInputStore::open(legacy.clone(), folder.clone());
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
        assert!(matches!(open().open_error(), Some(RecoveryProblem::Io(_))));
        let mut local = File::read(&target).unwrap();
        assert_eq!(local.inputs.current.remove("count"), Some(json!(2)));
        data_file::write_json(&target, &local).unwrap();
        assert!(matches!(open().open_error(), Some(RecoveryProblem::Io(_))));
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
            let open = || ScriptInputStore::open(legacy.clone(), folder.clone());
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
            let failed = ScriptInputStore::open_with_progress(
                legacy.clone(),
                folder.clone(),
                |done, total| {
                    let revert_at = if interrupt { 1 } else { total };
                    if done == revert_at {
                        let mut published = File::read(&path).unwrap();
                        assert_eq!(published.inputs.current["count"], 2);
                        published.inputs.current.insert("edited".into(), json!(9));
                        data_file::write_json(&path, &published).unwrap();
                        fs::write(&legacy, &original).unwrap();
                    }
                },
            );
            assert!(matches!(failed.open_error(), Some(RecoveryProblem::Io(_))));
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
