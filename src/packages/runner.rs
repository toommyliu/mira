use std::{
    fs::{self, File, Permissions},
    io::{self, Write as _},
    os::unix::fs::PermissionsExt as _,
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
    store::{self, Staged},
};

const ASSET: &str = "Mira.Skua-osx-arm64.zip";
const HOST: &str = "Mira.Skua";
const RECORD: &str = ".mira-runner.json";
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
struct Record {
    manifest: Manifest,
    files: Files,
}

pub(crate) struct Runner {
    root: PathBuf,
    manifest: Manifest,
}

pub(crate) struct Source {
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
            root: self.data.join("runners/skua"),
            manifest,
        }))
    }
}

impl Runner {
    pub(super) fn directory(&self) -> PathBuf {
        self.root.join(&self.manifest.sha256)
    }

    fn check_root(&self) -> Result<()> {
        ensure!(
            !self.root.parent().unwrap().is_symlink() && !self.root.is_symlink(),
            "Mira can’t use a symbolic link for C# support"
        );
        Ok(())
    }

    pub(crate) fn ready(&self) -> Result<Option<PathBuf>> {
        self.check_root()?;
        let dir = self.directory();
        let Some(metadata) = dir.symlink_metadata().map(Some).or_else(missing)? else {
            return Ok(None);
        };
        ensure!(metadata.is_dir(), "{} isn't a runner folder", dir.display());
        let path = dir.join(RECORD);
        let Some(metadata) = path.symlink_metadata().map(Some).or_else(missing)? else {
            return Ok(None);
        };
        ensure!(
            metadata.is_file(),
            "{} isn't a runner record",
            path.display()
        );
        if metadata.len() > 4 << 20 {
            return Ok(None);
        }
        let Ok(record) = serde_json::from_slice::<Record>(&fs::read(path)?) else {
            return Ok(None);
        };
        if record.manifest != self.manifest
            || !complete(&record.files)
            || !intact(&dir, &record.files)?
        {
            return Ok(None);
        }
        Ok(Some(dir.join(HOST)))
    }

    pub(crate) async fn ensure(&self, github: &GitHub) -> Result<bool> {
        self.check_root()?;
        fs::create_dir_all(&self.root)?;
        let lock = File::open(&self.root)?;
        let _lock = match lock.try_lock() {
            Ok(()) => lock,
            Err(fs::TryLockError::WouldBlock) => {
                tokio::task::spawn_blocking(move || lock.lock().map(|()| lock)).await??
            }
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        };
        let staging = self.root.join(".staging");
        match fs::remove_dir_all(&staging) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
        if self.ready()?.is_some() {
            return Ok(false);
        }
        let target = self.directory();
        let publish = if target.try_exists()? {
            ensure!(
                target.join(RECORD).try_exists()?,
                "Mira can’t replace an unmanaged folder at {}",
                target.display()
            );
            libc::RENAME_SWAP
        } else {
            libc::RENAME_EXCL
        };
        let staged = Staged::new(staging)?;
        let archive = staged.file(ASSET);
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
        self.verify_identity(&dir).await?;
        let mut record = File::create_new(dir.join(RECORD))?;
        ensure!(
            intact(&dir, &files)?,
            "The C# runner files changed during verification"
        );
        record.write_all(&serde_json::to_vec(&Record {
            manifest: self.manifest.clone(),
            files,
        })?)?;
        record.sync_all()?;
        tokio::task::yield_now().await;
        store::rename(&dir, &target, publish).context("Couldn’t install C# support")?;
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
        && [
            HOST,
            "Mira.Skua.dll",
            "Mira.Skua.deps.json",
            "Mira.Skua.runtimeconfig.json",
            "libcoreclr.dylib",
            "libhostfxr.dylib",
            "libhostpolicy.dylib",
            "System.Private.CoreLib.dll",
        ]
        .iter()
        .all(|name| files.contains_key(&PackagePath::parse(name).unwrap()))
}

fn intact(dir: &Path, files: &Files) -> io::Result<bool> {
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
                return Ok(false);
            };
            let mode = if executable(&path) { 0o111 } else { 0 };
            if !metadata.is_file()
                || metadata.len() > LIMITS.file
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
