use std::{
    fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use sha2::{Digest as _, Sha256};

use super::{Compiled, Halt, SourceStamp, parse};
use crate::scripting::skua::{Dotnet, Runner};

#[derive(PartialEq, Eq)]
pub(in crate::scripting::skua) struct Stamp {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

impl From<fs::Metadata> for Stamp {
    fn from(file: fs::Metadata) -> Self {
        Self {
            device: file.dev(),
            inode: file.ino(),
            changed: (file.ctime(), file.ctime_nsec()),
        }
    }
}

impl Stamp {
    fn update(&self, hash: &mut Sha256) {
        hash.update(self.device.to_le_bytes());
        hash.update(self.inode.to_le_bytes());
        hash.update(self.changed.0.to_le_bytes());
        hash.update(self.changed.1.to_le_bytes());
    }
}

fn verified_file(path: &Path, expected: &str) -> Result<fs::Metadata, Halt> {
    let mut file = fs::File::open(path).map_err(|_| Halt::changed())?;
    let before = file.metadata().map_err(|_| Halt::changed())?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash).map_err(|_| Halt::changed())?;
    if hex::encode(hash.finalize()) != expected {
        return Err(Halt::changed());
    }
    Ok(before)
}

struct Developer {
    dotnet: Arc<Dotnet>,
    dll: PathBuf,
    watched: Vec<(PathBuf, Option<Stamp>)>,
    identity: String,
}

static DEVELOPER: Mutex<Option<Arc<Developer>>> = Mutex::new(None);

fn stamp(path: &Path) -> io::Result<Option<Stamp>> {
    match fs::metadata(path) {
        Ok(file) => Ok(Some(file.into())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(in crate::scripting::skua) fn developer_id(
    dotnet: &Arc<Dotnet>,
    dll: &Path,
) -> io::Result<Option<String>> {
    let Some(frameworks) = &dotnet.frameworks else {
        return Ok(None);
    };
    let cached = DEVELOPER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(previous) = cached
        && Arc::ptr_eq(&previous.dotnet, dotnet)
        && previous.dll == dll
        && previous
            .watched
            .iter()
            .all(|(path, expected)| stamp(path).is_ok_and(|file| file == *expected))
    {
        return Ok(Some(previous.identity.clone()));
    }

    let host = fs::canonicalize(&dotnet.path)?;
    let mut files = vec![(host.clone(), stamp(&host)?)];
    let mut directories = vec![dll.parent().unwrap().to_owned()];
    let mut roots = frameworks.clone();
    roots.push(host.parent().unwrap().join("host/fxr"));
    for framework in frameworks {
        if let Some(shared) = framework.parent().filter(|path| path.ends_with("shared"))
            && let Some(root) = shared.parent()
        {
            roots.push(root.join("host/fxr"));
        }
    }
    roots.sort_unstable();
    roots.dedup();
    let mut hash = Sha256::new();
    let mut watched = Vec::new();
    for versions in roots {
        hash.update(versions.as_os_str().as_encoded_bytes());
        hash.update([0]);
        let state = stamp(&versions)?;
        if state.is_none() && frameworks.contains(&versions) {
            return Ok(None);
        }
        if state.is_some() {
            for version in fs::read_dir(&versions)? {
                let version = version?.path();
                if version.is_dir() {
                    directories.push(version);
                }
            }
        }
        watched.push((versions, state));
    }
    for directory in directories {
        watched.push((directory.clone(), stamp(&directory)?));
        for file in fs::read_dir(directory)? {
            let path = file?.path();
            if matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("dll" | "json" | "dylib")
            ) {
                files.push((path.clone(), stamp(&path)?));
            }
        }
    }
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for (path, file) in &files {
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update([0]);
        if let Some(file) = file {
            file.update(&mut hash);
        }
    }
    let identity = hex::encode(hash.finalize());
    watched.extend(files);
    let developer = Developer {
        dotnet: dotnet.clone(),
        dll: dll.into(),
        watched,
        identity: identity.clone(),
    };
    *DEVELOPER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(developer));
    Ok(Some(identity))
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Request {
    pub(super) entry: PathBuf,
    pub(super) root: PathBuf,
    pub(super) cache: PathBuf,
    pub(super) runner: Runner,
    context: [u8; 32],
    record: PathBuf,
}

impl Request {
    pub(super) fn new(
        entry: &Path,
        root: &Path,
        cache: PathBuf,
        runner: Runner,
    ) -> Result<Self, Halt> {
        let mut hash = Sha256::new();
        hash.update(runner.compiler_id().unwrap_or_default());
        hash.update(root.as_os_str().as_encoded_bytes());
        hash.update([0]);
        if let Some(folder) = SourceStamp::read(root)? {
            hash.update(folder.target.as_os_str().as_encoded_bytes());
            hash.update(folder.identity.0.to_le_bytes());
            hash.update(folder.identity.1.to_le_bytes());
        }
        let key = hex::encode(Sha256::digest(entry.as_os_str().as_encoded_bytes()));
        Ok(Self {
            entry: entry.into(),
            root: root.into(),
            record: cache.join(format!("launch-{key}")),
            cache,
            runner,
            context: hash.finalize().into(),
        })
    }

    pub(super) fn load(&self) -> Option<Compiled> {
        self.runner.compiler_id()?;
        let record = fs::read_to_string(&self.record).ok()?;
        let (expected, output) = record.split_once('\n')?;
        let compiled = parse(output).ok()?;
        if compiled.outputs.is_empty()
            || compiled.source_hashes.is_none()
            || compiled.unread.is_some()
            || !compiled.sources.contains_key(&self.entry)
            || self
                .signature(&compiled, output, SystemTime::now(), None)
                .ok()?
                != expected
        {
            return None;
        }
        for assembly in compiled.core.iter().chain([&compiled.assembly]) {
            let folder = assembly.parent()?;
            if fs::metadata(folder)
                .ok()?
                .modified()
                .ok()?
                .elapsed()
                .is_ok_and(|age| age >= Duration::from_secs(24 * 60 * 60))
            {
                fs::File::open(folder)
                    .ok()?
                    .set_modified(SystemTime::now())
                    .ok()?;
            }
        }
        Some(compiled)
    }

    pub(super) fn save(
        &self,
        compiled: &Compiled,
        output: &str,
        started: SystemTime,
    ) -> Result<(), Halt> {
        if compiled.outputs.is_empty() {
            for (path, target) in &compiled.sources {
                SourceStamp::checked(path, target.as_deref(), started)?;
            }
            return Ok(());
        }
        let mut verified = Vec::with_capacity(compiled.outputs.len());
        for (path, expected) in &compiled.outputs {
            if !path.starts_with(&self.cache) {
                return Err(Halt::changed());
            }
            verified.push(Stamp::from(verified_file(path, expected)?));
        }
        let signature = self.signature(compiled, output, started, Some(&verified))?;
        if self.runner.compiler_id().is_none()
            || compiled.source_hashes.is_none()
            || compiled.unread.is_some()
            || !compiled.sources.contains_key(&self.entry)
        {
            return Ok(());
        }
        let temp = self.record.with_extension(uuid::Uuid::new_v4().to_string());
        if fs::write(&temp, format!("{signature}\n{output}"))
            .and_then(|()| fs::rename(&temp, &self.record))
            .is_err()
        {
            let _ = fs::remove_file(temp);
        }
        Ok(())
    }

    fn signature(
        &self,
        compiled: &Compiled,
        output: &str,
        started: SystemTime,
        verified: Option<&[Stamp]>,
    ) -> Result<String, Halt> {
        let mut hash = Sha256::new();
        hash.update(self.context);
        hash.update(self.entry.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(output);
        for (path, target) in &compiled.sources {
            let proof = match (verified, &compiled.source_hashes, target) {
                (Some(_), Some(hashes), Some(target)) => {
                    let digest = hashes.get(path).ok_or_else(Halt::changed)?;
                    Some(SourceStamp::new(
                        target.clone(),
                        verified_file(path, digest)?,
                    )?)
                }
                _ => None,
            };
            let file = SourceStamp::checked(path, target.as_deref(), started)?;
            if proof.is_some() && proof != file {
                return Err(Halt::changed());
            }
            hash.update(serde_json::to_vec(&file).map_err(|_| Halt::changed())?);
        }
        for assembly in compiled.core.iter().chain([&compiled.assembly]) {
            if !compiled.outputs.contains_key(assembly) {
                return Err(Halt::changed());
            }
        }
        for (index, path) in compiled.outputs.keys().enumerate() {
            let file = Stamp::from(fs::metadata(path).map_err(|_| Halt::changed())?);
            if verified.is_some_and(|before| file != before[index]) {
                return Err(Halt::changed());
            }
            file.update(&mut hash);
        }
        Ok(hex::encode(hash.finalize()))
    }
}
