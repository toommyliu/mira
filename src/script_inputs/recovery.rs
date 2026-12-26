use super::*;

#[derive(Debug, thiserror::Error)]
pub(crate) enum RecoveryProblem {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{1}")]
    Adoption(PathBuf, io::Error),
    #[error("Invalid saved inputs")]
    Corrupt(Corruption),
    #[error("These inputs require a newer version of Mira")]
    Unsupported,
    #[error("Restore the damaged migration record at {0} from backup")]
    Record(PathBuf),
    #[error("Check {} or restore it from a backup.", .0.join(packages::RECEIPT).display())]
    Package(Arc<Path>),
}

#[derive(Debug)]
pub(crate) struct Corruption {
    digest: [u8; 32],
    adoption: Option<PathBuf>,
}

impl RecoveryProblem {
    fn adoption(&self) -> Option<&PathBuf> {
        match self {
            Self::Adoption(old, _) => Some(old),
            Self::Corrupt(damage) => damage.adoption.as_ref(),
            _ => None,
        }
    }

    pub(super) fn corrupt(bytes: &[u8]) -> Self {
        Self::Corrupt(Corruption {
            digest: Sha256::digest(bytes).into(),
            adoption: None,
        })
    }
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, RecoveryProblem> {
    let json: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| RecoveryProblem::corrupt(bytes))?;
    if json.get("version").is_some_and(|v| v.is_number() && v != 1) {
        return Err(RecoveryProblem::Unsupported);
    }
    serde_json::from_value(json).map_err(|_| RecoveryProblem::corrupt(bytes))
}

pub(crate) struct Recovery {
    key: Option<Arc<Key>>,
    problem: Arc<RecoveryProblem>,
}

impl ScriptInputStore {
    pub(crate) fn recovery_path(&self) -> Option<&Path> {
        self.open_error().map(|_| self.legacy.as_path())
    }

    pub(crate) fn recovering(&self) -> bool {
        self.retry != RetryState::Idle
    }

    pub(crate) fn begin_retry(cx: &mut App) -> Option<(PathBuf, PathBuf)> {
        let store = cx.global::<Self>();
        if store.recovering() || store.open_error().is_none() {
            return None;
        }
        let store = cx.global_mut::<Self>();
        store.retry = RetryState::Reading;
        Some((store.legacy.clone(), store.folder.clone()))
    }

    pub(crate) fn finish_retry(mut loaded: Self, cx: &mut App) {
        // An install or removal can finish after the worker scanned package receipts.
        // Keep schedules paused until a single read covers the current identities.
        if cx.global::<Self>().retry == RetryState::PackagesChanged && loaded.open_error().is_none()
        {
            cx.global_mut::<Self>().retry = RetryState::Reading;
            let job = cx.background_spawn(async move {
                let mut updated = Self::open(loaded.legacy, loaded.folder);
                updated.fresh = loaded.fresh;
                updated
            });
            cx.spawn(async move |cx| {
                let updated = job.await;
                cx.update(|cx| Self::finish_retry(updated, cx));
            })
            .detach();
        } else {
            let old = cx.global::<Self>();
            loaded.presets_generation = old.presets_generation;
            if old.may_have_presets() || loaded.may_have_presets() {
                loaded.presets_generation += 1;
                let revision = loaded.presets_generation;
                let names = loaded.files.keys().cloned();
                loaded.preset_revisions = names.map(|name| (name, revision)).collect();
            }
            cx.set_global(loaded);
        }
    }

    fn may_have_presets(&self) -> bool {
        !self.damaged.is_empty()
            || self
                .files
                .values()
                .any(|file| !file.inputs.presets.is_empty())
    }

    fn problem(&self, key: Option<&Key>) -> Option<&Arc<RecoveryProblem>> {
        self.unavailable
            .as_ref()
            .or_else(|| self.damaged.get(&key?.filename))
    }
}

impl Recovery {
    pub(crate) fn shown(script: &Path, cx: &App) -> Self {
        let store = cx.global::<ScriptInputStore>();
        let key = match store.resolve_key(script) {
            Some(Err(root)) => {
                return Self {
                    key: None,
                    problem: Arc::new(RecoveryProblem::Package(root)),
                };
            }
            Some(Ok(key)) => Some(key),
            None => None,
        };
        let problem = store.problem(key.as_deref()).cloned().unwrap_or_else(|| {
            Arc::new(RecoveryProblem::Io(io::Error::other(
                "Couldn't identify script",
            )))
        });
        Self { key, problem }
    }

    pub(crate) fn problem(&self) -> &RecoveryProblem {
        &self.problem
    }

    pub(crate) fn run(&self, entry: &Path, cx: &mut App) {
        let store = cx.global::<ScriptInputStore>();
        if store.open_error().is_none()
            && let RecoveryProblem::Package(root) = self.problem()
        {
            retry_package(root.clone(), cx);
            return;
        }
        let key = self.key.clone();
        if !store
            .problem(key.as_deref())
            .is_some_and(|p| Arc::ptr_eq(p, &self.problem))
        {
            return;
        }
        let entry = entry.to_owned();
        let target = entry.clone();
        let packages = store.packages.clone();
        let problem = self.problem.clone();
        let loose = problem.adoption().map(|old| {
            (
                old.clone(),
                store.files.get(old).cloned(),
                store.failed.get(old).cloned(),
            )
        });
        let (legacy, folder) = if key.is_some() {
            (store.legacy.clone(), store.folder.clone())
        } else if let Some(paths) = ScriptInputStore::begin_retry(cx) {
            paths
        } else {
            return;
        };
        let job = cx.background_spawn(async move {
            let _lock = lock(&folder)?;
            if let Some(key) = &key
                && packages.identify(&target).ok().as_ref() != Some(&key.script)
            {
                return Ok((Reload::Retargeted, false));
            }
            let path = key
                .as_ref()
                .map_or_else(|| legacy.clone(), |key| folder.join(&key.filename));
            let mut fresh = false;
            if let RecoveryProblem::Corrupt(expected) = &*problem
                && let Some(bytes) = read_optional(&path)?
                && <[u8; 32]>::from(Sha256::digest(&bytes)) == expected.digest
            {
                data_file::move_aside(&path)?;
                fs::File::open(path.parent().unwrap())?.sync_all()?;
                fresh = true;
            }
            let result = if let Some(key) = key {
                let file = read_optional(&path)?
                    .map(|bytes| File::parse(&path, &bytes))
                    .transpose()?;
                if let Some((old, expected, failure)) = loose {
                    let expected = expected.ok_or_else(|| {
                        io::Error::other("Saved package inputs moved. Reopen Mira.")
                    })?;
                    let (item, result) = migration::retry_adoption(
                        &legacy, &folder, &key, file, old, expected, failure,
                    )?;
                    Reload::Adopted(item, result)
                } else {
                    Reload::Single(file)
                }
            } else {
                Reload::All(Box::new(ScriptInputStore::load(legacy, folder, |_, _| {})?))
            };
            Ok::<_, RecoveryProblem>((result, fresh))
        });
        let key = self.key.clone();
        let problem = self.problem.clone();
        cx.spawn(async move |cx| {
            let result = job.await;
            cx.update(|cx| {
                let store = cx.global_mut::<ScriptInputStore>();
                if !store
                    .problem(key.as_deref())
                    .is_some_and(|p| Arc::ptr_eq(p, &problem))
                {
                    return;
                }
                match result {
                    Ok((Reload::Retargeted, _)) => {
                        store.keys.get_mut().remove(&entry);
                    }
                    Ok((Reload::All(mut new), fresh)) => {
                        new.fresh = fresh;
                        ScriptInputStore::finish_retry(*new, cx);
                    }
                    Ok((Reload::Adopted(item, result), _)) => {
                        store.damaged.remove(&item.key);
                        store.files.insert(item.key.clone(), item.file.clone());
                        store.finish_adoptions(&[item], Ok(result));
                    }
                    Ok((Reload::Single(file), fresh)) => {
                        let name = &key.unwrap().filename;
                        store.damaged.remove(name);
                        if let Some(file) = file {
                            store.files.insert(name.clone(), Arc::new(file));
                        } else {
                            store.files.remove(name);
                            if fresh {
                                store.reset.insert(name.clone());
                            }
                        }
                        store.note_presets(name, &[]);
                    }
                    Err(error) => {
                        tracing::error!(%error, "couldn't recover saved inputs");
                        if let Some(key) = key {
                            let error = match (problem.adoption(), error) {
                                (Some(old), RecoveryProblem::Io(error)) => {
                                    RecoveryProblem::Adoption(old.clone(), error)
                                }
                                (Some(old), RecoveryProblem::Corrupt(mut damage)) => {
                                    damage.adoption = Some(old.clone());
                                    RecoveryProblem::Corrupt(damage)
                                }
                                (Some(old), error @ RecoveryProblem::Record(_)) => {
                                    RecoveryProblem::Adoption(old.clone(), io::Error::other(error))
                                }
                                (_, error) => error,
                            };
                            store.damaged.insert(key.filename.clone(), Arc::new(error));
                        } else {
                            store.retry = RetryState::Idle;
                            store.unavailable = Some(Arc::new(error));
                        }
                    }
                }
            });
        })
        .detach();
    }
}

fn retry_package(root: Arc<Path>, cx: &mut App) {
    let read = cx.background_spawn(async move {
        let receipt = packages::Receipt::read(&root);
        (root, receipt)
    });
    cx.spawn(async move |cx| {
        let (root, result) = read.await;
        let receipt = match result {
            Ok(Some(receipt)) => receipt,
            Ok(None) => return,
            Err(error) => {
                tracing::error!(%error, path = %root.display(), "couldn't reload package inputs");
                return;
            }
        };
        cx.update(|cx| {
            // An install or removal may have replaced this package during the read.
            let store = cx.global::<ScriptInputStore>();
            let Some(Package::Unreadable(shown)) = store.packages.0.get(root.as_ref()) else {
                return;
            };
            if !Arc::ptr_eq(shown, &root) {
                return;
            }
            let package = packages::Installed {
                root: root.to_path_buf(),
                name: receipt.repo,
                repository: receipt.repository,
                path: receipt.path,
            };
            installed(&package, root.to_path_buf(), cx).detach();
        });
    })
    .detach();
}

enum Reload {
    Retargeted,
    All(Box<ScriptInputStore>),
    Single(Option<File>),
    Adopted(Adoption, migration::Adopted),
}

pub(crate) fn started_fresh(script: &Path, cx: &App) -> bool {
    let store = cx.global::<ScriptInputStore>();
    store.key(script).is_some_and(|key| {
        !store.files.contains_key(&key.filename)
            && (store.fresh || store.reset.contains(&key.filename))
    })
}
