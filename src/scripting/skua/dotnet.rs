use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Write as _},
    os::unix::{ffi::OsStrExt as _, fs::PermissionsExt as _},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest as _, Sha512};
use tokio::sync::OnceCell;

use super::Halt;

#[derive(Deserialize)]
pub(super) struct Pin {
    pub(super) version: Version,
    size: u64,
    pub(super) sha512: String,
}

pub(super) static PIN: LazyLock<Pin> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../skua/runtime.json")).expect("Skua runtime pin")
});

pub(super) const RECEIPT: &str = ".mira-sha512";
const STAGING: &str = ".install-";
const SUFFIX_LEN: usize = 6;
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

impl Pin {
    fn archive(&self) -> String {
        format!("dotnet-runtime-{}-osx-arm64.tar.gz", self.version)
    }

    fn url(&self, repository: &str, release: &str) -> String {
        format!(
            "{repository}/releases/download/v{release}/{}",
            self.archive()
        )
    }
}

pub(crate) async fn prefetch_runtime(app: &Path, release: &Version) -> Result<()> {
    if let Some(setup) = super::SETUP.get() {
        setup.runtime.prefetch(app, release, REPOSITORY).await?;
    }
    Ok(())
}

type Attempt = OnceCell<Result<File, String>>;

pub(super) struct Runtime {
    root: PathBuf,
    pub(super) executable: PathBuf,
    // A successful attempt holds the directory lock for the lifetime of the app.
    attempt: Mutex<Arc<Attempt>>,
}

impl Runtime {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            executable: root.join(PIN.version.to_string()).join("dotnet"),
            root,
            attempt: Mutex::default(),
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.attempt
            .lock()
            .unwrap()
            .get()
            .is_some_and(Result::is_ok)
    }

    pub(super) fn recover(&self) -> bool {
        sweep(&self.root, None)
    }

    async fn prefetch(&self, app: &Path, release: &Version, repository: &str) -> Result<()> {
        if !self.ready() {
            return Ok(());
        }
        let manifest = app.join("Contents/Resources/skua/runtime.json");
        let next: Pin = serde_json::from_slice(&fs::read(manifest)?)?;
        if next.version != PIN.version {
            let url = next.url(repository, &release.to_string());
            install(&self.root, &next, &url, None).await?;
        }
        Ok(())
    }

    pub(super) async fn ensure(&self) -> Result<(), String> {
        let local = if cfg!(debug_assertions) {
            Some(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join(PIN.archive()),
            )
        } else {
            option_env!("MIRA_LOCAL_SKUA_RUNTIME").map(PathBuf::from)
        };
        let url = PIN.url(REPOSITORY, env!("CARGO_PKG_VERSION"));
        self.ensure_from(&PIN, &url, local.as_deref()).await
    }

    async fn ensure_from(&self, pin: &Pin, url: &str, local: Option<&Path>) -> Result<(), String> {
        let attempt = {
            let mut current = self.attempt.lock().unwrap();
            if current.get().is_some_and(Result::is_err) {
                *current = Arc::default();
            }
            Arc::clone(&current)
        };
        attempt
            .get_or_init(|| async {
                let lease = install(&self.root, pin, url, local)
                    .await
                    .map_err(|error| {
                        format!("Couldn’t set up .NET for C# scripts. {error:#}. Try again.")
                    })?;
                sweep(&self.root, Some(&pin.version));
                Ok(lease)
            })
            .await
            .as_ref()
            .map(|_| ())
            .map_err(Clone::clone)
    }

    pub(super) fn wait(&self, stopped: &dyn Fn() -> bool) -> Result<(), Halt> {
        if self.ready() {
            return Ok(());
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Halt::Failed(error.to_string()))?;
        let result = runtime.block_on(async {
            tokio::select! {
                result = self.ensure() => result.map_err(Halt::Failed),
                () = async {
                    while !stopped() {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                } => Err(Halt::Stopped),
            }
        });
        runtime.shutdown_background();
        result
    }
}

fn libraries(version: &Version) -> [PathBuf; 6] {
    let shared = PathBuf::from(format!("shared/Microsoft.NETCore.App/{version}"));
    [
        PathBuf::from(format!("host/fxr/{version}/libhostfxr.dylib")),
        shared.join("libhostpolicy.dylib"),
        shared.join("libcoreclr.dylib"),
        shared.join("System.Private.CoreLib.dll"),
        shared.join("Microsoft.NETCore.App.deps.json"),
        shared.join("Microsoft.NETCore.App.runtimeconfig.json"),
    ]
}

fn complete(dir: &Path, version: &Version) -> bool {
    dir.join("dotnet").symlink_metadata().is_ok_and(|file| {
        file.is_file() && file.len() > 0 && file.permissions().mode() & 0o111 != 0
    }) && libraries(version).iter().all(|file| {
        dir.join(file)
            .symlink_metadata()
            .is_ok_and(|file| file.is_file() && file.len() > 0)
    })
}

fn receipt(dir: &Path) -> Option<String> {
    let path = dir.join(RECEIPT);
    let file = path.symlink_metadata().ok()?;
    if !file.is_file() || file.len() != 128 {
        return None;
    }
    fs::read_to_string(path)
        .ok()
        .filter(|hash| hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn installed(dir: &Path, pin: &Pin) -> Option<File> {
    if dir.is_symlink() {
        return None;
    }
    let lease = File::open(dir).ok()?;
    lease.try_lock_shared().ok()?;
    (receipt(dir)? == pin.sha512 && complete(dir, &pin.version)).then_some(lease)
}

async fn install(root: &Path, pin: &Pin, url: &str, local: Option<&Path>) -> Result<File> {
    ensure!(
        !root.is_symlink(),
        "The .NET folder at {} is a symbolic link",
        root.display()
    );
    let dir = root.join(pin.version.to_string());
    if let Some(lease) = installed(&dir, pin) {
        return Ok(lease);
    }

    fs::create_dir_all(root)?;
    let lock = File::open(root)?;
    lock.lock()?;
    let work = tempfile::Builder::new()
        .prefix(STAGING)
        .rand_bytes(SUFFIX_LEN)
        .tempdir_in(root)?;
    let lease = File::open(work.path())?;
    lease.try_lock_shared()?;
    drop(lock);
    let archive = work.path().join("runtime.tar.gz");
    if let Some(path) = local.filter(|p| p.is_file()) {
        fs::copy(path, &archive)?;
    } else {
        download(url, &archive, pin.size)
            .await
            .context("Couldn’t download the runtime from GitHub")?;
    }
    let mut hash = Sha512::new();
    let size = io::copy(&mut File::open(&archive)?, &mut hash)?;
    ensure!(
        size == pin.size && hex::encode(hash.finalize()) == pin.sha512,
        "The runtime download didn’t match Mira’s checksum"
    );
    let status = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(work.path())
        .status()?;
    ensure!(
        status.success() && complete(work.path(), &pin.version),
        "Couldn’t unpack the runtime"
    );
    fs::write(work.path().join(RECEIPT), &pin.sha512)?;
    fs::remove_file(archive)?;
    let lock = File::open(root)?;
    lock.lock()?;
    match rename(work.path(), &dir, libc::RENAME_EXCL) {
        Ok(()) => return Ok(lease),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    if let Some(other) = installed(&dir, pin) {
        return Ok(other);
    }
    ensure!(
        !dir.is_symlink() && receipt(&dir).is_some(),
        "Move the unrecognized folder at {} aside before retrying",
        dir.display()
    );
    let damaged = File::open(&dir)?;
    damaged
        .try_lock()
        .context("Close other copies of Mira before repairing .NET")?;
    rename(work.path(), &dir, libc::RENAME_SWAP)?;
    Ok(lease)
}

fn rename(from: &Path, to: &Path, flags: libc::c_uint) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both NUL-terminated paths outlive the call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

async fn download(url: &str, archive: &Path, size: u64) -> Result<()> {
    let mut response = reqwest::Client::builder()
        .user_agent(concat!("Mira/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(120))
        .build()?
        .get(url)
        .send()
        .await?
        .error_for_status()?;
    let mut file = File::create(archive)?;
    let mut remaining = size;
    while let Some(bytes) = response.chunk().await? {
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .context("The runtime download was larger than expected")?;
        file.write_all(&bytes)?;
    }
    Ok(())
}

fn sweep(root: &Path, installed: Option<&Version>) -> bool {
    if root.is_symlink() {
        return false;
    }
    let Ok(lock) = File::open(root) else {
        return false;
    };
    if lock.lock().is_err() {
        return false;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    let mut used = false;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        if let Some(suffix) = name.strip_prefix(STAGING) {
            if suffix.len() != SUFFIX_LEN
                || !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
                || !(path.join("runtime.tar.gz").is_file()
                    || receipt(&path).is_some()
                    || fs::read_dir(&path).is_ok_and(|mut entries| entries.next().is_none()))
            {
                continue;
            }
        } else {
            let Ok(version) = Version::parse(&name) else {
                continue;
            };
            if receipt(&path).is_none() {
                continue;
            }
            used = true;
            if installed.is_none_or(|current| &version >= current) {
                continue;
            }
        }
        if let Ok(lock) = File::open(&path)
            && lock.try_lock().is_ok()
            && let Err(error) = fs::remove_dir_all(&path)
        {
            tracing::warn!(%error, "couldn’t remove unused .NET files");
        }
    }
    used
}

#[cfg(test)]
pub(super) fn fake_libraries(dir: &Path, version: &Version) {
    for file in libraries(version) {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "fixture").unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::fake::{Fake, Reply};

    fn archive(version: &Version) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("dotnet");
        fs::write(&host, "#!/bin/sh\necho private\n").unwrap();
        fs::set_permissions(host, fs::Permissions::from_mode(0o755)).unwrap();
        fake_libraries(dir.path(), version);
        let output = Command::new("/usr/bin/tar")
            .args(["-czf", "-", "-C"])
            .arg(dir.path())
            .arg(".")
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout
    }

    #[tokio::test]
    async fn only_a_verified_complete_runtime_is_published_and_reused_offline() {
        let api = Fake::start();
        let root = tempfile::tempdir().unwrap();
        let url = api.url() + "/runtime";
        let data = archive(&PIN.version);
        let pin = Pin {
            size: data.len() as u64,
            sha512: hex::encode(Sha512::digest(&data)),
            version: PIN.version.clone(),
        };
        let get = || install(root.path(), &pin, &url, None);
        for bad in [
            vec![0; data.len()],
            data[1..].to_vec(),
            vec![0; data.len() + 1],
        ] {
            api.route("/runtime", Reply::bytes(bad));
            assert!(get().await.is_err());
            assert_eq!(root.path().read_dir().unwrap().count(), 0);
        }
        api.route("/runtime", Reply::bytes(data.clone()));
        let (first, second) = tokio::join!(get(), get());
        drop((first.unwrap(), second.unwrap()));
        let dir = root.path().join(pin.version.to_string());
        assert!(!dir.join("runtime.tar.gz").exists());
        let hits = api.requests().len();
        api.route("/runtime", Reply::status(503));
        get().await.unwrap();
        assert_eq!(api.requests().len(), hits);
        let framework = dir.join("shared");
        fs::remove_dir_all(&framework).unwrap();
        assert!(get().await.is_err());
        api.route("/runtime", Reply::bytes(data.clone()));
        let lease = File::open(&dir).unwrap();
        lease.try_lock_shared().unwrap();
        assert!(get().await.is_err());
        assert!(!framework.exists());
        drop(lease);
        get().await.unwrap();
        assert!(framework.exists());
        api.route("/runtime", Reply::status(503));
        let host = dir.join("dotnet");
        fs::remove_file(&host).unwrap();
        assert!(get().await.is_err());
        api.route("/runtime", Reply::bytes(data));
        get().await.unwrap();
        assert_eq!(Command::new(host).output().unwrap().stdout, b"private\n");
    }

    #[tokio::test]
    async fn only_skua_users_prefetch_the_next_releases_runtime() {
        let api = Fake::start();
        let app = tempfile::tempdir().unwrap();
        let resources = app.path().join("Contents/Resources/skua");
        fs::create_dir_all(&resources).unwrap();
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::new(root.path().to_owned());
        let release = Version::parse("0.6.1-nightly.20261217.3").unwrap();
        let repository = api.url();
        let prefetch = || runtime.prefetch(app.path(), &release, &repository);
        let next = Version::new(PIN.version.major, PIN.version.minor, PIN.version.patch + 1);
        let data = archive(&next);
        let manifest = serde_json::json!({
            "version": next, "size": data.len(), "sha512": hex::encode(Sha512::digest(&data)),
        });
        fs::write(resources.join("runtime.json"), manifest.to_string()).unwrap();
        let path = format!("/releases/download/v{release}/dotnet-runtime-{next}-osx-arm64.tar.gz");
        api.route(&path, Reply::bytes(data.clone()));
        prefetch().await.unwrap();
        assert!(api.requests().is_empty());

        let data = archive(&PIN.version);
        let current = Pin {
            version: PIN.version.clone(),
            size: data.len() as u64,
            sha512: hex::encode(Sha512::digest(&data)),
        };
        let local = app.path().join("current.tar.gz");
        fs::write(&local, data).unwrap();
        runtime
            .ensure_from(&current, "", Some(&local))
            .await
            .unwrap();
        prefetch().await.unwrap();
        prefetch().await.unwrap();
        assert_eq!(api.requests().len(), 1);
        assert!(runtime.executable.is_file());
        assert!(complete(&root.path().join(next.to_string()), &next));
    }

    #[tokio::test]
    async fn simultaneous_starts_share_a_failed_download_and_can_retry() {
        let api = Fake::start();
        let url = api.url() + "/runtime";
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::new(root.path().to_owned());
        let data = archive(&PIN.version);
        let pin = Pin {
            version: PIN.version.clone(),
            size: data.len() as u64,
            sha512: hex::encode(Sha512::digest(&data)),
        };
        let start = || runtime.ensure_from(&pin, &url, None);
        api.route("/runtime", Reply::status(503));
        let (first, second) = tokio::join!(start(), start());
        assert!(first.is_err());
        assert_eq!(first, second);
        assert_eq!(api.requests().len(), 1);
        assert!(!runtime.ready());

        api.route("/runtime", Reply::bytes(data));
        let (first, second) = tokio::join!(start(), start());
        first.unwrap();
        second.unwrap();
        assert!(runtime.ready());
        start().await.unwrap();
        assert_eq!(api.requests().len(), 2);
    }

    #[test]
    fn startup_clears_interrupted_first_installs_without_enabling_skua() {
        let root = tempfile::tempdir().unwrap();
        let runtime = Runtime::new(root.path().to_owned());
        let work = root.path().join(".install-abCd12");
        fs::create_dir(&work).unwrap();
        fs::write(work.join("runtime.tar.gz"), "partial").unwrap();
        let lease = File::open(&work).unwrap();
        lease.try_lock_shared().unwrap();
        assert!(!runtime.recover());
        assert!(work.exists());
        drop(lease);
        assert!(!runtime.recover());
        assert!(!work.exists());
    }

    #[tokio::test]
    async fn cancelling_a_pending_download_leaves_no_partial_install() {
        let root = tempfile::tempdir().unwrap();
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/runtime", server.local_addr().unwrap());
        tokio::select! {
            incoming = server.accept() => { incoming.unwrap(); }
            result = install(root.path(), &PIN, &url, None) => panic!("unexpected result {result:?}"),
        }
        assert_eq!(root.path().read_dir().unwrap().count(), 0);
    }

    #[tokio::test]
    async fn unrecognized_directories_and_links_are_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let bytes = archive(&PIN.version);
        let local = root.path().join("fixture.tar.gz");
        let pin = Pin {
            version: PIN.version.clone(),
            size: bytes.len() as u64,
            sha512: hex::encode(Sha512::digest(&bytes)),
        };
        fs::write(&local, bytes).unwrap();
        let dir = root.path().join(pin.version.to_string());
        fs::create_dir(&dir).unwrap();
        let get = || install(root.path(), &pin, "", Some(&local));
        assert!(get().await.is_err());
        assert!(dir.read_dir().unwrap().next().is_none());
        let other = root.path().join(".install-photos");
        fs::rename(&dir, &other).unwrap();
        fs::write(other.join("photo"), "image").unwrap();
        std::os::unix::fs::symlink(&other, &dir).unwrap();
        assert!(get().await.is_err());
        sweep(root.path(), None);
        assert!(dir.is_symlink());
        assert_eq!(fs::read(dir.join("photo")).unwrap(), b"image");
    }

    #[test]
    fn cleanup_respects_running_mira_versions_and_unrelated_files() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("10.0.1");
        let unrelated = root.path().join("10.0.0");
        let partial = root.path().join(".install-stale1");
        for dir in [&old, &unrelated, &partial] {
            fs::create_dir(dir).unwrap();
        }
        let newer = Version::new(10, 0, 2);
        fs::write(old.join(RECEIPT), &PIN.sha512).unwrap();
        let lease = File::open(&old).unwrap();
        lease.try_lock_shared().unwrap();
        assert!(sweep(root.path(), Some(&newer)));
        assert!(old.exists());
        assert!(!partial.exists());
        drop(lease);
        assert!(sweep(root.path(), None));
        assert!(old.exists());
        sweep(root.path(), Some(&newer));
        assert!(!old.exists());
        assert!(unrelated.exists());
    }
}
