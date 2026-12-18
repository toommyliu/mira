use super::*;

#[derive(Serialize, Deserialize)]
struct Receipt {
    version: u32,
    source: [u8; 32],
    scripts: BTreeMap<PathBuf, Imported>,
    conflicts: BTreeMap<PathBuf, [u8; 32]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending: BTreeMap<PathBuf, Values>,
}

impl Receipt {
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

fn publish(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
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
    fs::File::open(path.parent().unwrap())?.sync_all()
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
    publish(path, &bytes, expected.is_some())
}

fn reset_keys(folder: &Path) -> io::Result<HashSet<PathBuf>> {
    let mut keys = HashSet::new();
    for entry in fs::read_dir(folder)? {
        let name = entry?.file_name();
        let Some(mut stem) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".json.bad"))
        else {
            continue;
        };
        // move_aside appends a timestamp and an optional collision counter.
        for _ in 0..2 {
            let Some((key, suffix)) = stem.rsplit_once('-') else {
                break;
            };
            if suffix.parse::<u64>().is_err() {
                break;
            }
            keys.insert(PathBuf::from(format!("{key}.json")));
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
}

pub(super) fn adopt(legacy: &Path, folder: &Path, moves: &[Adoption]) -> Result<Adopted, Problem> {
    let record = legacy.with_extension("migration.json");
    let prior = read_optional(&record)?;
    let mut receipt = Receipt::read(&record, prior.as_deref())?;
    let mut adopted = Adopted::default();
    let mut changed = false;
    let mut targets = HashMap::new();
    for item in moves {
        let bytes = match item.publish(folder) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::error!(%error, "couldn't move saved package inputs");
                adopted.errors.insert(item.old.clone(), error);
                continue;
            }
        };
        targets.insert(&item.loose.script, &item.file.script);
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
        if let Some(hash) = receipt.conflicts.get(&item.key) {
            adopted
                .conflicts
                .insert(item.key.clone(), conflict_path(legacy, hash));
        }
    }
    for imported in receipt.scripts.values_mut() {
        if let Some(&script) = targets.get(&imported.script) {
            imported.script = script.clone();
            changed = true;
        }
    }
    if changed {
        receipt.save(&record, prior.is_some())?;
    }
    for item in moves {
        if !adopted.errors.contains_key(&item.old)
            && let Err(error) = data_file::move_aside(&folder.join(&item.old))
        {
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
                self.prepare_import(&mut receipt, &old, digest)?;
                if !receipt.pending.is_empty() {
                    receipt.save(&record, true)?;
                    receipt.pending.clear();
                }
                self.import(&mut receipt, old, digest, progress)?;
                if receipt.conflicts.values().any(|hash| *hash == digest) {
                    backup(&self.legacy, &digest, &bytes)?;
                }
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

    fn prepare_import(
        &self,
        receipt: &mut Receipt,
        old: &BTreeMap<PathBuf, Values>,
        digest: [u8; 32],
    ) -> Result<(), Problem> {
        let mut interrupted = std::mem::take(&mut receipt.pending);
        for (path, previous) in &mut receipt.scripts {
            let incoming = old.get(path);
            if incoming.is_none() && !interrupted.contains_key(path) {
                continue;
            }
            // Adoption updates receipt identities before preparing the import.
            // A replacement at the same path must not inherit a pending write.
            if self.packages.identify(path) != previous.script {
                continue;
            }
            let key = previous.script.filename()?;
            let Some(file) = self.files.get(&key) else {
                continue;
            };
            let current = &file.inputs.current;
            if let Some(pending) = interrupted.remove(path) {
                for (name, value) in pending {
                    if current.get(&name) == Some(&value) {
                        previous.values.insert(name, value);
                    } else if current.get(&name) != previous.values.get(&name)
                        && let Some(latest) = incoming.and_then(|values| values.get(&name))
                        && current.get(&name) != Some(latest)
                    {
                        receipt.conflicts.insert(key.clone(), digest);
                    }
                }
            }
            let Some(incoming) = incoming else { continue };
            for (name, value) in incoming {
                let before = previous.values.get(name);
                if before != Some(value) && current.get(name) == before {
                    receipt
                        .pending
                        .entry(path.clone())
                        .or_default()
                        .insert(name.clone(), value.clone());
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
        mut progress: impl FnMut(usize, usize),
    ) -> Result<(), Problem> {
        let total = old.len();
        if total == 0 {
            return Ok(());
        }
        progress(0, total);
        let reset = reset_keys(&self.folder)?;
        let mut assigned = HashMap::new();
        for (path, imported) in &receipt.scripts {
            assigned.insert(imported.script.filename()?, path.clone());
        }
        while let Some((path, mut current)) = old.pop_first() {
            let before = receipt.scripts.get(&path);
            if let Some(previous) = before {
                current.retain(|name, value| previous.values.get(name) != Some(value));
                if current.is_empty() {
                    progress(total - old.len(), total);
                    continue;
                }
            }
            let mut script = self.packages.identify(&path);
            if let Identity::Loose { path: target } = &script {
                if let Some(previous) =
                    before.filter(|p| matches!(p.script, Identity::Loose { .. }))
                {
                    script = previous.script.clone();
                } else if old.contains_key(target) || assigned.contains_key(&script.filename()?) {
                    script = Identity::Loose { path: path.clone() };
                }
            }
            let key = script.filename()?;
            let owner = assigned.insert(key.clone(), path.clone());
            let mut prior = before.filter(|p| p.script == script);
            if prior.is_none()
                && matches!(script, Identity::Package { .. })
                && let Some(owner) = &owner
                && !owner.try_exists()?
            {
                prior = receipt.scripts.get(owner).filter(|p| p.script == script);
            }
            let seen = prior.is_some();
            let mut imported = Imported {
                script,
                values: prior.map_or_else(Values::new, |p| p.values.clone()),
            };
            let collision = owner.is_some() && !seen;
            if collision
                || (!seen && reset.contains(&key))
                || self.merge(&key, &imported, seen, &current)?
            {
                receipt.conflicts.insert(key, digest);
            }
            // Keep previously seen fields even if an older client omits them on save.
            if let Some(previous) = before.filter(|_| !seen) {
                imported.values = previous.values.clone();
            }
            imported.values.extend(current);
            receipt.scripts.insert(path, imported);
            progress(total - old.len(), total);
        }
        Ok(())
    }

    fn merge(
        &mut self,
        key: &Path,
        prior: &Imported,
        seen: bool,
        incoming: &Values,
    ) -> Result<bool, Problem> {
        if seen
            && incoming
                .iter()
                .all(|(name, value)| prior.values.get(name) == Some(value))
        {
            return Ok(false);
        }
        if let Some(problem) = self.damaged.get(key) {
            if let Problem::Io(error) | Problem::Adoption(_, error) = problem.as_ref() {
                return Err(io::Error::new(error.kind(), error.to_string()).into());
            }
            return Ok(true);
        }
        let existing = self.files.get(key).map(Arc::as_ref);
        if (seen && existing.is_none()) || existing.is_some_and(|file| file.script != prior.script)
        {
            return Ok(true);
        }
        let mut file = existing.cloned().unwrap_or_else(|| File {
            version: 1,
            script: prior.script.clone(),
            inputs: Inputs::default(),
        });
        let mut conflict = false;
        let current = &mut file.inputs.current;
        for (name, value) in incoming {
            let previous = prior.values.get(name);
            if previous == Some(value) || current.get(name) == Some(value) {
                continue;
            }
            if current.get(name) == previous {
                current.insert(name.clone(), value.clone());
            } else {
                conflict = true;
            }
        }
        if existing != Some(&file) {
            publish_file(&self.folder.join(key), &file, existing)?;
            self.files.insert(key.to_owned(), Arc::new(file));
        }
        Ok(conflict)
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
