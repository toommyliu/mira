use super::*;

enum Publication {
    Published(Vec<u8>),
    AlreadyAdopted(File),
}

impl Adoption {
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
                let bytes = serde_json::to_vec_pretty(&*self.file)?;
                if File::parse(&target, &bytes).as_ref().ok() != Some(&self.file) {
                    return Err(io::Error::other("Couldn't verify saved package inputs"));
                }
                create(&target, &bytes)?;
            }
            _ => return Err(changed()),
        }
        Ok(Publication::Published(bytes))
    }
}

fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staged = data_file::stage(path, bytes, 0o600)?;
    staged.as_file().sync_all()?;
    staged.persist_noclobber(path)?;
    Ok(())
}

pub(super) fn conflict_key(filename: &Path) -> Option<PathBuf> {
    let (stem, _) = filename.file_stem()?.to_str()?.split_once(".conflict-")?;
    Some(PathBuf::from(format!("{stem}.json")))
}

fn backup(folder: &Path, key: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let hash = hex::encode(Sha256::digest(bytes));
    let path = folder.join(key.with_extension(format!("conflict-{hash}.json")));
    if read_optional(&path)?.as_deref() != Some(bytes) {
        create(&path, bytes)?;
    }
    Ok(path)
}

pub(crate) fn dismiss_conflict(script: &Path, shown: &Path, cx: &mut App) {
    let store = cx.global::<ScriptInputStore>();
    let Some(key) = store.key(script) else { return };
    if store
        .conflicts
        .get(&key.filename)
        .is_none_or(|paths| !paths.contains(shown))
    {
        return;
    }
    let shown = shown.to_owned();
    let folder = store.folder.clone();
    let job = cx.background_spawn(async move {
        let _lock = lock(&folder)?;
        if shown.try_exists()? {
            data_file::move_aside(&shown)?;
        }
        Ok::<_, io::Error>(shown)
    });
    cx.spawn(async move |cx| match job.await {
        Ok(shown) => cx.update(|cx| {
            let conflicts = &mut cx.global_mut::<ScriptInputStore>().conflicts;
            if let Some(paths) = conflicts.get_mut(&key.filename) {
                paths.remove(&shown);
                if paths.is_empty() {
                    conflicts.remove(&key.filename);
                }
            }
        }),
        Err(error) => tracing::error!(%error, "couldn't dismiss the input conflict"),
    })
    .detach();
}

#[derive(Default)]
pub(super) struct Adopted {
    pub(super) conflicts: HashMap<PathBuf, PathBuf>,
    pub(super) errors: HashMap<PathBuf, io::Error>,
    pub(super) completed: HashMap<PathBuf, File>,
}

pub(super) fn retry_adoption(
    folder: &Path,
    key: &Key,
    target: Option<File>,
    old: PathBuf,
    mut loose: Arc<File>,
    mut failure: Option<SaveFailure>,
) -> io::Result<(Adoption, Adopted)> {
    let mut adopted = Adopted::default();
    // Compare with the last successful save before choosing between retrying
    // a failed write and accepting another instance's newer loose file.
    if let Some(saved) = read_saved(&folder.join(&old)).map_err(io::Error::other)?
        && saved != *loose
        && !matches!(&failure, Some(SaveFailure::Retry(Some(expected))) if saved == **expected)
    {
        if failure.take().is_some() {
            let bytes = serde_json::to_vec_pretty(&*loose).map_err(io::Error::other)?;
            let path = backup(folder, &key.filename, &bytes)?;
            adopted.conflicts.insert(key.filename.clone(), path);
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
    adopted.publish(folder, std::slice::from_ref(&item))?;
    Ok((item, adopted))
}

pub(super) fn adopt(folder: &Path, moves: &[Adoption]) -> io::Result<Adopted> {
    let mut adopted = Adopted::default();
    adopted.publish(folder, moves)?;
    Ok(adopted)
}

impl Adopted {
    fn publish(&mut self, folder: &Path, moves: &[Adoption]) -> io::Result<()> {
        let mut archive = Vec::new();
        for item in moves {
            let conflict = match item.publish(folder) {
                Ok(Publication::Published(bytes)) => {
                    archive.push(&item.old);
                    (item.file.inputs != item.loose.inputs).then_some(bytes)
                }
                Ok(Publication::AlreadyAdopted(file)) => {
                    let dirty = item.failure.is_some() && item.loose.inputs != file.inputs;
                    self.completed.insert(item.key.clone(), file);
                    dirty
                        .then(|| serde_json::to_vec_pretty(&*item.loose))
                        .transpose()
                        .map_err(io::Error::other)?
                }
                Err(error) => {
                    tracing::error!(%error, "couldn't move saved package inputs");
                    self.errors.insert(item.old.clone(), error);
                    continue;
                }
            };
            // The loose file is archived below. Prefer the copy of unsaved edits
            // when a retry also found another instance's changes on disk.
            if let Some(bytes) = conflict
                && !self.conflicts.contains_key(&item.key)
            {
                let path = backup(folder, &item.key, &bytes)?;
                self.conflicts.insert(item.key.clone(), path);
            }
        }
        fs::File::open(folder)?.sync_all()?;
        for old in archive {
            if let Err(error) = data_file::move_aside(&folder.join(old)) {
                tracing::warn!(%error, "couldn't archive loose script inputs");
            }
        }
        Ok(())
    }
}
