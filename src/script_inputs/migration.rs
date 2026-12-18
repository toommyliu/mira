use super::*;

#[derive(Serialize, Deserialize)]
struct Receipt {
    version: u32,
    source: [u8; 32],
    scripts: BTreeMap<PathBuf, Imported>,
    conflicts: BTreeMap<PathBuf, [u8; 32]>,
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

impl Store {
    pub(super) fn migrate(&mut self, progress: impl FnMut(usize, usize)) -> Result<(), Problem> {
        let record = self.legacy.with_extension("migration.json");
        let prior = read_optional(&record)?;
        let mut receipt = match prior.as_deref() {
            None => Receipt {
                version: 1,
                source: [0; 32],
                scripts: BTreeMap::new(),
                conflicts: BTreeMap::new(),
            },
            Some(bytes) => match recovery::decode::<Receipt>(bytes) {
                Ok(receipt) if receipt.version == 1 => receipt,
                Err(Problem::Unsupported) => return Err(Problem::Unsupported),
                _ => return Err(Problem::Record(record)),
            },
        };
        let legacy = self.legacy.clone();
        let backup =
            |hash: &[u8; 32]| legacy.with_extension(format!("conflict-{}.json", hex::encode(hash)));
        if let Some(bytes) = read_optional(&self.legacy)? {
            let digest = Sha256::digest(&bytes).into();
            if digest != receipt.source {
                let old = recovery::decode(&bytes)?;
                self.import(&mut receipt, old, digest, progress)?;
                if receipt.conflicts.values().any(|hash| *hash == digest) {
                    let path = backup(&digest);
                    if read_optional(&path)?.as_deref() != Some(&bytes) {
                        publish(&path, &bytes, false)?;
                    }
                }
                receipt.source = digest;
                if read_optional(&self.legacy)?.as_ref() != Some(&bytes) {
                    return Err(io::Error::other(
                        "Legacy inputs changed during migration. Retry to import them.",
                    )
                    .into());
                }
                fs::File::open(&self.folder)?.sync_all()?;
                publish(
                    &record,
                    &serde_json::to_vec(&receipt).map_err(io::Error::other)?,
                    prior.is_some(),
                )?;
            }
        }
        for (key, hash) in receipt.conflicts {
            let path = backup(&hash);
            if path.try_exists()? {
                self.conflicts.insert(key, path);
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
        let mut assigned = HashSet::new();
        for imported in receipt.scripts.values() {
            assigned.insert(imported.script.filename()?);
        }
        while let Some((path, current)) = old.pop_first() {
            let before = receipt.scripts.remove(&path);
            let seen = before.is_some();
            let mut imported = if let Some(mut previous) = before {
                if let Identity::Loose { path } = &previous.script
                    && !self.files.contains_key(&previous.script.filename()?)
                    && let package @ Identity::Package { .. } = self.packages.identify(path)
                {
                    previous.script = package;
                }
                previous
            } else {
                let script = self.packages.identify(&path);
                let script = if matches!(&script, Identity::Loose { path } if old.contains_key(path))
                    || assigned.contains(&script.filename()?)
                {
                    Identity::Loose { path: path.clone() }
                } else {
                    script
                };
                Imported {
                    script,
                    values: Values::new(),
                }
            };
            let key = imported.script.filename()?;
            let collision = !assigned.insert(key.clone()) && !seen;
            if collision
                || (!seen && reset.contains(&key))
                || self.merge(&key, &imported, seen, &current)?
            {
                receipt.conflicts.insert(key, digest);
            }
            // Keep previously seen fields even if an older client omits them on save.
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
}
