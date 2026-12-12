use std::{
    fs::{self, File, Permissions},
    io::{self, Write as _},
    os::unix::fs::{MetadataExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use tokio::{
    io::AsyncReadExt as _,
    process::ChildStdout,
    signal::unix::{SignalKind, signal},
};

use super::{
    PackagePath,
    archive::{self, Files, Layout, Limits},
    github::GitHub,
    store::{Directory, Staged, Trash, random_name},
};

const ASSET: &str = "Mira.Skua-osx-arm64.zip";
const HOST: &str = "Mira.Skua";
const RECORD: &str = ".mira-runner.json";
const REQUIRED: [&str; 8] = [
    HOST,
    "Mira.Skua.dll",
    "Mira.Skua.deps.json",
    "Mira.Skua.runtimeconfig.json",
    "libcoreclr.dylib",
    "libhostfxr.dylib",
    "libhostpolicy.dylib",
    "System.Private.CoreLib.dll",
];
const LIMITS: Limits = Limits {
    download: 128 << 20,
    unpacked: 512 << 20,
    file: 128 << 20,
    files: 4096,
};

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Identity {
    name: String,
    build: String,
    protocol: u32,
    rid: String,
    runtime: String,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Manifest {
    #[serde(flatten)]
    identity: Identity,
    asset: String,
    bytes: u64,
    sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    directory: Option<u64>,
    manifest: Manifest,
    files: Files,
}

impl Record {
    fn owns(&self, dir: &Path, inode: u64) -> bool {
        match self.directory {
            Some(expected) => inode == expected,
            None => REQUIRED.iter().any(|name| {
                let file = dir.join(name);
                file.symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() <= LIMITS.file)
                    && archive::hash(&file)
                        .is_ok_and(|hash| self.files[&PackagePath::parse(name).unwrap()] == hash)
            }),
        }
    }

    fn write(&self, mut file: File) -> io::Result<()> {
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()
    }
}

pub(crate) struct Runner {
    trash: Trash,
    root: PathBuf,
    manifest: Manifest,
}

#[derive(Clone)]
pub(crate) struct Source {
    pub(super) trash: Trash,
    pub(super) resources: Option<PathBuf>,
    pub(super) data: PathBuf,
}

impl Source {
    pub(crate) fn load(&self) -> Result<Option<Runner>> {
        let Some(resources) = &self.resources else {
            return Ok(None);
        };
        let path = resources.join("skua/manifest.json");
        let Some(metadata) = path.symlink_metadata().map(Some).or_else(missing)? else {
            return Ok(None);
        };
        ensure!(
            metadata.is_file()
                && metadata.len() <= 16 * 1024
                && !resources.join("skua").is_symlink(),
            "Mira's C# support manifest must be a small file in the app"
        );
        ensure!(
            self.data.is_absolute(),
            "Mira’s application data folder is unavailable"
        );
        let manifest: Manifest = serde_json::from_slice(&fs::read(path)?)
            .context("Mira's C# support manifest is damaged")?;
        let identity = &manifest.identity;
        ensure!(
            identity.name == HOST
                && !identity.build.trim().is_empty()
                && identity.rid == "osx-arm64"
                && identity.protocol == 1
                && semver::Version::parse(&identity.runtime).is_ok_and(|v| {
                    v.major == 10 && v.minor == 0 && v.pre.is_empty() && v.build.is_empty()
                })
                && manifest.asset == ASSET
                && (1..=LIMITS.download).contains(&manifest.bytes)
                && manifest.sha256.len() == 64
                && manifest
                    .sha256
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "Mira's C# support manifest is incompatible"
        );
        Ok(Some(Runner {
            trash: self.trash.clone(),
            root: self.data.join("runners/skua"),
            manifest,
        }))
    }
}

impl Runner {
    pub(super) fn directory(&self) -> PathBuf {
        self.root.join(&self.manifest.sha256)
    }

    pub(super) fn managed(&self) -> Result<bool> {
        self.check_root()?;
        Ok(self
            .directory()
            .symlink_metadata()
            .map(Some)
            .or_else(missing)?
            .is_some())
    }

    fn check_root(&self) -> Result<()> {
        for path in [self.root.parent().unwrap(), &self.root] {
            ensure!(
                !path.is_symlink(),
                "The C# support folder at {} is a symbolic link. Restore the original folder there and try again.",
                path.display()
            );
        }
        Ok(())
    }

    pub(crate) fn ready(&self) -> Result<Option<PathBuf>> {
        self.check_root()?;
        let dir = self.directory();
        let Some(folder) = open_runner(&dir)? else {
            return Ok(None);
        };
        let Some(record) = self.record(&dir)? else {
            return Ok(None);
        };
        let intact = inspect(&dir, &record.files)?;
        folder.check(&dir)?;
        Ok(intact.then(|| dir.join(HOST)))
    }

    fn record(&self, dir: &Path) -> Result<Option<Record>> {
        let path = dir.join(RECORD);
        let read_error = || format!("Couldn’t read the C# support record at {}", path.display());
        let Some(metadata) = path
            .symlink_metadata()
            .map(Some)
            .or_else(missing)
            .with_context(read_error)?
        else {
            return Ok(None);
        };
        if !metadata.is_file() || metadata.len() > 4 << 20 {
            return Ok(None);
        }
        let Ok(record) =
            serde_json::from_slice::<Record>(&fs::read(&path).with_context(read_error)?)
        else {
            return Ok(None);
        };
        if record.manifest != self.manifest || !complete(&record.files) {
            return Ok(None);
        }
        Ok(Some(record))
    }

    fn refresh_record(
        &self,
        target: &Path,
        original: &Directory,
        mut record: Record,
    ) -> Result<()> {
        let inode = original.ino()?;
        if record.directory == Some(inode) {
            return Ok(());
        }
        let previous = record.directory.replace(inode);
        let next = self.root.join(format!(".runner-{}.tmp", random_name()?));
        let file = File::create_new(&next)?;
        let result = (|| {
            record.write(file)?;
            ensure!(
                self.record(target)?.is_some_and(
                    |current| current.directory == previous && current.files == record.files
                ),
                "The C# support record at {} changed during verification",
                target.join(RECORD).display()
            );
            original.check(target)?;
            fs::rename(&next, target.join(RECORD))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(next);
        }
        result
    }

    fn staging(&self) -> Result<Option<PathBuf>> {
        let mut available = None;
        for name in [".staging", ".installing"] {
            let path = self.root.join(name);
            let Some(metadata) = path.symlink_metadata().map(Some).or_else(missing)? else {
                available.get_or_insert(path);
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            let folder = Directory::open(&path).with_context(|| {
                format!("Couldn’t open the staging folder at {}", path.display())
            })?;
            let archive = path.join(ASSET);
            let pinned = || {
                archive
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == self.manifest.bytes)
                    && archive::hash(&archive).is_ok_and(|hash| hash == self.manifest.sha256)
            };
            if Staged::marked(&path, &metadata) || pinned() {
                folder.check(&path)?;
                (self.trash)(&path).with_context(|| {
                    format!(
                        "Couldn’t move the interrupted C# download at {} to the Trash",
                        path.display()
                    )
                })?;
                available.get_or_insert(path);
            }
        }
        Ok(available)
    }

    pub(crate) async fn ensure(&self, github: &GitHub) -> Result<bool> {
        self.check_root()?;
        fs::create_dir_all(&self.root)?;
        let root = Directory::open(&self.root)?;
        let lock = File::open(&self.root)?;
        let _lock = match lock.try_lock() {
            Ok(()) => lock,
            Err(fs::TryLockError::WouldBlock) => {
                tokio::task::spawn_blocking(move || lock.lock().map(|()| lock)).await??
            }
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        };
        root.check(&self.root)?;
        let target = self.directory();
        let original = open_runner(&target)?;
        if let Some(original) = &original {
            let unmanaged = || {
                format!(
                    "Mira can’t replace an unmanaged folder at {}. Move it aside and try again.",
                    target.display()
                )
            };
            let record = self.record(&target)?.with_context(unmanaged)?;
            if inspect(&target, &record.files)? {
                root.check(&self.root)?;
                self.refresh_record(&target, original, record)
                    .with_context(|| {
                        format!("Couldn’t refresh {}", target.join(RECORD).display())
                    })?;
                if let Err(error) = self.staging() {
                    tracing::warn!(error = %format!("{error:#}"), "couldn't clean up an interrupted C# download");
                }
                original.check(&target)?;
                return Ok(false);
            }
            ensure!(record.owns(&target, original.ino()?), unmanaged());
        }
        let staging = self.staging()?.with_context(|| {
            format!(
                "Move the unrecognized staging folders at {} and {} aside and try again.",
                self.root.join(".staging").display(),
                self.root.join(".installing").display()
            )
        })?;
        let mut staged = Staged::new(staging)?;
        let archive = staged.file(ASSET);
        tokio::task::yield_now().await;
        crate::updates::download_pinned(
            github,
            ASSET,
            self.manifest.bytes,
            &self.manifest.sha256,
            &archive,
        )
        .await?;
        let dir = staged.unpacked();
        let files = archive::extract(&archive, Layout::Runner, &dir, LIMITS)
            .context("Couldn’t unpack C# support")?;
        for path in files.keys() {
            if executable(path) {
                fs::set_permissions(dir.join(path.as_str()), Permissions::from_mode(0o755))?;
            }
        }
        ensure!(complete(&files), "The C# runner is incomplete");
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("Mira.Skua.runtimeconfig.json"))?)
                .context("The C# runner runtime configuration is damaged")?;
        ensure!(
            config["runtimeOptions"]["includedFrameworks"]
                == serde_json::json!([{
                    "name": "Microsoft.NETCore.App",
                    "version": self.manifest.identity.runtime
                }]),
            "The C# runner doesn’t include the expected .NET runtime"
        );
        tokio::task::yield_now().await;
        self.verify_identity(&dir).await?;
        let record = File::create_new(dir.join(RECORD))?;
        ensure!(
            inspect(&dir, &files)?,
            "The C# runner files changed during verification"
        );
        let verified = Record {
            directory: Some(dir.symlink_metadata()?.ino()),
            manifest: self.manifest.clone(),
            files,
        };
        verified.write(record)?;
        tokio::task::yield_now().await;
        self.check_root()?;
        root.check(&self.root)?;
        if let Some(original) = original {
            let inode = original.ino()?;
            let owned = |path: &Path| -> Result<()> {
                ensure!(
                    self.record(path)?.is_some_and(
                        |record| record.files == verified.files && record.owns(path, inode)
                    ),
                    "Mira can’t verify the previous C# installation at {}",
                    path.display()
                );
                Ok(())
            };
            original.check(&target)?;
            owned(&target)?;
            staged.swap(&target, original, owned)?;
            staged.trash_previous(&self.trash);
        } else {
            staged
                .publish(&target)
                .context("Couldn’t install C# support")?;
        }
        Ok(true)
    }

    async fn verify_identity(&self, dir: &Path) -> Result<()> {
        const MAX: u64 = 4096;
        let mut exits = signal(SignalKind::child())?;
        let mut probe = Probe(
            Command::new(dir.join(HOST))
                .arg("identity")
                .current_dir(dir)
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .context("Couldn’t start the C# runner")?,
        );
        let child = &mut probe.0;
        let check = async {
            let mut output = Vec::new();
            ChildStdout::from_std(child.stdout.take().unwrap())?
                .take(MAX + 1)
                .read_to_end(&mut output)
                .await?;
            ensure!(
                output.len() <= MAX as usize,
                "The C# runner identity is too long"
            );
            let status = loop {
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                exits
                    .recv()
                    .await
                    .context("Couldn’t observe the C# runner")?;
            };
            ensure!(status.success(), "The C# runner identity check failed");
            let identity: Identity = serde_json::from_slice(&output)?;
            ensure!(
                identity == self.manifest.identity,
                "The C# runner is incompatible with this copy of Mira"
            );
            Ok(())
        };
        tokio::time::timeout(Duration::from_secs(5), check)
            .await
            .context("The C# runner identity check timed out")?
    }
}

struct Probe(Child);

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn open_runner(path: &Path) -> Result<Option<Directory>> {
    Directory::open(path)
        .map(Some)
        .or_else(missing)
        .with_context(|| format!("Couldn’t open the C# support folder at {}", path.display()))
}

fn missing<T>(error: io::Error) -> io::Result<Option<T>> {
    match error.kind() {
        io::ErrorKind::NotFound => Ok(None),
        _ => Err(error),
    }
}

fn executable(path: &PackagePath) -> bool {
    matches!(path.as_str(), HOST | "createdump")
}

fn complete(files: &Files) -> bool {
    files.len() <= LIMITS.files
        && !files.contains_key(&PackagePath::parse(RECORD).unwrap())
        && REQUIRED
            .iter()
            .all(|name| files.contains_key(&PackagePath::parse(name).unwrap()))
}

fn inspect(dir: &Path, files: &Files) -> io::Result<bool> {
    match verify_files(dir, files) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(false),
        result => result,
    }
}

fn verify_files(dir: &Path, files: &Files) -> io::Result<bool> {
    let mut folders = vec![dir.to_owned()];
    let mut found = 0;
    let mut bytes = 0;
    while let Some(folder) = folders.pop() {
        for item in fs::read_dir(folder)? {
            let item = item?;
            let file = item.path();
            let Some(path) = file
                .strip_prefix(dir)
                .unwrap()
                .to_str()
                .and_then(PackagePath::parse)
            else {
                return Ok(false);
            };
            if path.as_str() == RECORD {
                continue;
            }
            let metadata = item.metadata()?;
            if metadata.is_dir() {
                if !files.keys().any(|p| p.strip_prefix(&path).is_some()) {
                    return Ok(false);
                }
                folders.push(file);
                continue;
            }
            let Some(hash) = files.get(&path) else {
                if item.file_name() == ".DS_Store"
                    && metadata.is_file()
                    && metadata.permissions().mode() & 0o7111 == 0
                {
                    continue;
                }
                return Ok(false);
            };
            let readable = metadata.is_file()
                && metadata.len() <= LIMITS.file
                && metadata.permissions().mode() & 0o444 != 0;
            let mode = if executable(&path) { 0o111 } else { 0 };
            if !readable
                || bytes + metadata.len() > LIMITS.unpacked
                || metadata.permissions().mode() & 0o7111 != mode
                || archive::hash(&file)? != *hash
            {
                return Ok(false);
            }
            bytes += metadata.len();
            found += 1;
        }
    }
    Ok(found == files.len())
}
