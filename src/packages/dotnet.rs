use std::{
    ffi::CString,
    fs::{self, File},
    io,
    os::unix::ffi::OsStrExt as _,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, LazyLock, Mutex, OnceLock},
};

use anyhow::{Context as _, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest as _, Sha512};
use tokio::sync::watch;

use crate::{
    packages::{Plain, github::Account},
    worker::AppIoRuntime,
};

#[derive(Clone, Deserialize)]
pub(crate) struct Pin {
    pub(crate) version: Version,
    size: u64,
    pub(crate) sha512: String,
}

pub(crate) static PIN: LazyLock<Pin> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../skua/runtime.json")).expect("Skua runtime pin")
});

const RUNTIME_RECEIPT: &str = ".mira-sha512";
const STAGING: &str = ".install-";
const SUFFIX_LEN: usize = 6;
const RELEASE: &str = env!("CARGO_PKG_VERSION");

impl Pin {
    fn archive(&self) -> String {
        format!("dotnet-runtime-{}-osx-arm64.tar.gz", self.version)
    }
}

pub(crate) const RUNNER_DIR: &str = "skua/Mira.Skua.app/Contents";
pub(crate) const HOST: &str = "MacOS/Mira.Skua";
pub(crate) const REPAIR: &str =
    "Reinstall Mira. If you built Mira from source, run scripts/build-skua.";
const SYMLINKED: &str =
    "Mira's .NET folder is a symbolic link. Replace it with a regular folder and try again.";
const UNREACHABLE: &str =
    "Couldn't download .NET from GitHub. Check your internet connection and try again.";
const UNVERIFIED: &str = "The .NET download didn't pass verification. Try again.";
const NOT_UNPACKED: &str =
    "Couldn't unpack .NET. Free up disk space or check your Mira folder, then try again.";
const BLOCKED: &str =
    "Another folder is blocking Mira's .NET folder. Move or remove it, then try again.";
const REPAIR_BUSY: &str =
    "Another copy of Mira is installing .NET. Close other copies of Mira and try again.";
static RUNTIME: OnceLock<Arc<DotnetProgress>> = OnceLock::new();

pub(crate) fn init(
    resources: &Path,
    root: PathBuf,
    github: Account,
    io: Arc<AppIoRuntime>,
) -> Arc<DotnetProgress> {
    RUNTIME
        .get_or_init(|| DotnetProgress::new(resources.join(RUNNER_DIR), root, github, io))
        .clone()
}

pub(crate) fn progress() -> Option<watch::Receiver<RuntimeState>> {
    Some(RUNTIME.get()?.progress.subscribe())
}

pub(crate) async fn install_for_skua() -> Result<(), String> {
    if let Some(runtime) = RUNTIME.get()
        && runtime.has_host()
    {
        runtime.ensure(true).await?;
    }
    Ok(())
}

pub(crate) fn retry() {
    let Some(runtime) = RUNTIME.get() else {
        return;
    };
    if runtime.has_host() {
        runtime.start(true);
    } else {
        runtime.progress.send_if_modified(|state| {
            if !matches!(state, RuntimeState::Failed(_)) {
                return false;
            }
            *state = RuntimeState::Failed(format!("The C# runner is missing. {REPAIR}"));
            true
        });
    }
}

pub(crate) async fn prefetch(app: &Path, release: &Version) -> Result<()> {
    if let Some(runtime) = RUNTIME.get() {
        runtime.prefetch(app, release).await?;
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DotnetError {
    Stopped,
    Setup(String),
    Runner(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RuntimeState {
    Idle,
    Checking,
    Downloading { received: u64, total: u64 },
    Verifying,
    Extracting,
    Ready,
    Failed(String),
}

// Each caller keeps the result of its own attempt, even across an immediate retry.
// The successful result holds the shared directory lock for the lifetime of Mira.
type Attempt = watch::Receiver<Option<Result<Lease, String>>>;

#[derive(Debug)]
struct Lease(File);

impl Lease {
    fn open(dir: &Path) -> io::Result<Self> {
        let dir = File::open(dir)?;
        dir.try_lock_shared()?;
        Ok(Self(dir))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // A concurrently forked child can hold a duplicate until exec.
        let _ = self.0.unlock();
    }
}

pub(crate) struct DotnetProgress {
    io: Arc<AppIoRuntime>,
    pub(crate) bundle: PathBuf,
    root: PathBuf,
    pub(crate) runtime_dir: PathBuf,
    pin: Pin,
    github: Account,
    local: Option<PathBuf>,
    progress: watch::Sender<RuntimeState>,
    attempt: Mutex<Option<Attempt>>,
}

impl DotnetProgress {
    fn new(bundle: PathBuf, root: PathBuf, github: Account, io: Arc<AppIoRuntime>) -> Arc<Self> {
        let local = if cfg!(debug_assertions) {
            Some(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join(PIN.archive()),
            )
        } else {
            option_env!("MIRA_LOCAL_SKUA_RUNTIME").map(PathBuf::from)
        };
        Self::from_source(bundle, root, PIN.clone(), github, local, io)
    }

    fn from_source(
        bundle: PathBuf,
        root: PathBuf,
        pin: Pin,
        github: Account,
        local: Option<PathBuf>,
        io: Arc<AppIoRuntime>,
    ) -> Arc<Self> {
        Arc::new(Self {
            io,
            bundle,
            runtime_dir: root.join(pin.version.to_string()),
            root,
            pin,
            github,
            local,
            progress: watch::Sender::new(RuntimeState::Idle),
            attempt: Mutex::default(),
        })
    }

    pub(crate) fn ready(&self) -> bool {
        matches!(*self.progress.borrow(), RuntimeState::Ready)
    }

    pub(crate) fn has_host(&self) -> bool {
        self.bundle.join(HOST).is_file()
    }

    pub(crate) fn startup(self: &Arc<Self>, home: &Path) {
        if !self.has_host() {
            return;
        }
        sweep(&self.root, None);
        let scripts = home.join(super::SKUA.folder);
        if !scripts.is_symlink()
            && scripts
                .join(super::RECEIPT)
                .symlink_metadata()
                .is_ok_and(|file| file.is_file())
        {
            self.start(false);
        }
    }

    async fn prefetch(&self, app: &Path, release: &Version) -> Result<()> {
        if !self.ready() {
            return Ok(());
        }
        let manifest = app.join("Contents/Resources/skua/runtime.json");
        let next: Pin = serde_json::from_slice(&fs::read(manifest)?)?;
        if next.version != self.pin.version {
            install(
                &self.root,
                &next,
                &self.github,
                &release.to_string(),
                None,
                |_| {},
            )
            .await?;
        }
        Ok(())
    }

    fn start(self: &Arc<Self>, retry: bool) -> Attempt {
        let mut current = self.attempt.lock().unwrap();
        if let Some(attempt) = current.as_ref()
            && !(retry && matches!(*self.progress.borrow(), RuntimeState::Failed(_)))
        {
            return attempt.clone();
        }
        let (done, attempt) = watch::channel(None);
        *current = Some(attempt.clone());
        self.progress.send_replace(RuntimeState::Checking);
        let runtime = self.clone();
        let finished = done.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("mira-dotnet".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| runtime.provision())
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Setup stopped unexpectedly")));
                runtime.finish(finished, result);
            })
        {
            self.finish(done, Err(error.into()));
        }
        attempt
    }

    fn provision(&self) -> Result<Lease> {
        let runtime = self.io.handle()?;
        let lease = runtime.block_on(install(
            &self.root,
            &self.pin,
            &self.github,
            RELEASE,
            self.local.as_deref(),
            |state| {
                self.progress.send_replace(state);
            },
        ))?;
        sweep(&self.root, Some(&self.pin.version));
        Ok(lease)
    }

    fn finish(&self, done: watch::Sender<Option<Result<Lease, String>>>, result: Result<Lease>) {
        let result = result.map_err(|error| {
            let cause = format!("{error:#}");
            tracing::warn!(error = cause, "couldn't set up .NET for C# scripts");
            match error.downcast_ref() {
                Some(Plain(message)) => (*message).into(),
                None => cause,
            }
        });
        let state = match &result {
            Ok(_) => RuntimeState::Ready,
            Err(message) => RuntimeState::Failed(message.clone()),
        };
        self.progress.send_replace(state);
        done.send_replace(Some(result));
    }

    async fn ensure(self: &Arc<Self>, retry: bool) -> Result<(), String> {
        let mut attempt = self.start(retry);
        let result = attempt.wait_for(Option::is_some).await.map_err(|_| {
            "The .NET installer stopped unexpectedly. Restart Mira and try again.".to_string()
        })?;
        match &*result {
            Some(Ok(_)) => Ok(()),
            Some(Err(message)) => Err(setup_error(message)),
            None => unreachable!(),
        }
    }

    pub(crate) fn wait(
        self: &Arc<Self>,
        retry: bool,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), DotnetError> {
        match &*self.progress.borrow() {
            RuntimeState::Ready => return Ok(()),
            RuntimeState::Failed(message) if !retry => {
                return Err(DotnetError::Setup(setup_error(message)));
            }
            _ => {}
        }
        let runtime = self
            .io
            .handle()
            .map_err(|error| DotnetError::Runner(error.to_string()))?;
        runtime.block_on(async {
            tokio::select! {
                biased;
                () = cancelled => Err(DotnetError::Stopped),
                result = self.ensure(retry) => result.map_err(DotnetError::Setup),
            }
        })
    }
}

fn setup_error(reason: &str) -> String {
    let complete = [
        SYMLINKED,
        UNREACHABLE,
        UNVERIFIED,
        NOT_UNPACKED,
        BLOCKED,
        REPAIR_BUSY,
    ];
    if complete.contains(&reason) {
        return reason.into();
    }
    format!("Couldn't set up .NET for C# scripts. {reason}. Try again.")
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
    libraries(version).iter().all(|file| {
        dir.join(file)
            .symlink_metadata()
            .is_ok_and(|file| file.is_file() && file.len() > 0)
    })
}

fn receipt(dir: &Path) -> Option<String> {
    let path = dir.join(RUNTIME_RECEIPT);
    let file = path.symlink_metadata().ok()?;
    if !file.is_file() || file.len() != 128 {
        return None;
    }
    fs::read_to_string(path)
        .ok()
        .filter(|hash| hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn installed(dir: &Path, pin: &Pin) -> Option<Lease> {
    if !dir.symlink_metadata().is_ok_and(|entry| entry.is_dir()) {
        return None;
    }
    let lease = Lease::open(dir).ok()?;
    (receipt(dir)? == pin.sha512 && complete(dir, &pin.version)).then_some(lease)
}

async fn install(
    root: &Path,
    pin: &Pin,
    github: &Account,
    release: &str,
    local: Option<&Path>,
    progress: impl Fn(RuntimeState),
) -> Result<Lease> {
    if root.is_symlink() {
        tracing::warn!(path = %root.display(), "the .NET folder is a symbolic link");
        return Err(Plain(SYMLINKED).into());
    }
    let dir = root.join(pin.version.to_string());
    fs::create_dir_all(root)?;
    let lock = File::open(root)?;
    lock.lock()?;
    if let Some(lease) = installed(&dir, pin) {
        return Ok(lease);
    }
    let work = tempfile::Builder::new()
        .prefix(STAGING)
        .rand_bytes(SUFFIX_LEN)
        .tempdir_in(root)?;
    let lease = Lease::open(work.path())?;
    drop(lock);
    let archive = work.path().join("runtime.tar.gz");
    if let Some(path) = local.filter(|p| p.is_file()) {
        fs::copy(path, &archive)?;
    } else {
        let total = pin.size;
        progress(RuntimeState::Downloading { received: 0, total });
        let mut reported = 0;
        github
            .download_release_asset(release, &pin.archive(), &archive, total, |received| {
                if reported == 0 || received == total || received - reported >= total.div_ceil(100)
                {
                    progress(RuntimeState::Downloading { received, total });
                    reported = received;
                }
            })
            .await
            .context(Plain(UNREACHABLE))?;
    }
    progress(RuntimeState::Verifying);
    let mut hash = Sha512::new();
    let size = io::copy(&mut File::open(&archive)?, &mut hash)?;
    ensure!(
        size == pin.size && hex::encode(hash.finalize()) == pin.sha512,
        Plain(UNVERIFIED)
    );
    progress(RuntimeState::Extracting);
    let status = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(work.path())
        .status()?;
    ensure!(
        status.success() && complete(work.path(), &pin.version),
        Plain(NOT_UNPACKED)
    );
    fs::write(work.path().join(RUNTIME_RECEIPT), &pin.sha512)?;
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
    if dir.is_symlink() || receipt(&dir).is_none() {
        tracing::warn!(path = %dir.display(), "an unrecognized folder blocks the .NET install");
        return Err(Plain(BLOCKED).into());
    }
    let damaged = File::open(&dir)?;
    damaged.try_lock().context(Plain(REPAIR_BUSY))?;
    rename(work.path(), &dir, libc::RENAME_SWAP)?;
    Ok(lease)
}

pub(super) fn rename(from: &Path, to: &Path, flags: libc::c_uint) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both NUL-terminated paths outlive the call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn sweep(root: &Path, installed: Option<&Version>) {
    if !root.symlink_metadata().is_ok_and(|entry| entry.is_dir()) {
        return;
    }
    let Ok(lock) = File::open(root) else {
        return;
    };
    if lock.lock().is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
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
            if installed.is_none_or(|current| &version >= current) || receipt(&path).is_none() {
                continue;
            }
        }
        if let Ok(lock) = File::open(&path)
            && lock.try_lock().is_ok()
            && let Err(error) = fs::remove_dir_all(&path)
        {
            tracing::warn!(%error, "couldn't remove unused .NET files");
        }
    }
}

#[cfg(test)]
pub(crate) fn install_fake_runtime(dir: &Path) {
    fake_libraries(dir, &PIN.version);
    fs::write(dir.join(RUNTIME_RECEIPT), &PIN.sha512).unwrap();
}

#[cfg(test)]
fn fake_libraries(dir: &Path, version: &Version) {
    for file in libraries(version) {
        crate::test_support::write(&dir.join(file), "fixture");
    }
}

#[cfg(test)]
mod tests {
    use std::{future::pending, time::Duration};

    use super::*;
    use crate::packages::fake::{Fake, Reply};

    fn public_path() -> String {
        format!("/releases/download/v{RELEASE}/{}", PIN.archive())
    }

    fn release_asset(api: &Fake, version: &str, runtime: &Version, reply: Reply) {
        let (owner, repo) = *crate::packages::github::REPOSITORY;
        let path = format!("/repos/{owner}/{repo}/releases");
        let tag = format!("v{version}");
        api.route(
            &format!("{path}/tags/{tag}"),
            Reply::json(
                serde_json::json!({
                    "tag_name": tag,
                    "assets": [
                        { "id": 1, "name": "Mira.zip" },
                        { "id": 42, "name": format!("dotnet-runtime-{runtime}-osx-arm64.tar.gz"),
                          "browser_download_url": format!("{}/untrusted", api.url()) }
                    ]
                })
                .to_string(),
            ),
        );
        api.route(&format!("{path}/assets/42"), reply);
    }

    fn pin(data: &[u8]) -> Pin {
        Pin {
            version: PIN.version.clone(),
            size: data.len() as u64,
            sha512: hex::encode(Sha512::digest(data)),
        }
    }

    fn archive(version: &Version) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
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

    fn runtime(root: impl Into<PathBuf>, data: &[u8], github: Account) -> Arc<DotnetProgress> {
        DotnetProgress::from_source(
            PathBuf::new(),
            root.into(),
            pin(data),
            github,
            None,
            Arc::default(),
        )
    }

    #[tokio::test]
    async fn only_a_verified_complete_runtime_is_published_and_reused_offline() {
        let api = Fake::start();
        let root = tempfile::tempdir().unwrap();
        let github = Account::against(api.url(), PathBuf::new());
        let data = archive(&PIN.version);
        let pin = pin(&data);
        let get = || install(root.path(), &pin, &github, RELEASE, None, |_| {});
        for bad in [vec![0; data.len()], vec![0; data.len() + 1]] {
            api.route(&public_path(), Reply::bytes(bad));
            assert!(get().await.is_err());
            assert_eq!(root.path().read_dir().unwrap().count(), 0);
        }
        api.route(&public_path(), Reply::bytes(data.clone()));
        let phases = std::cell::RefCell::new(Vec::new());
        let observe = install(root.path(), &pin, &github, RELEASE, None, |state| {
            phases.borrow_mut().push(state)
        });
        let (first, second) = tokio::join!(get(), observe);
        drop((first.unwrap(), second.unwrap()));
        assert!(
            matches!(&phases.into_inner()[..], [.., RuntimeState::Downloading {received, total}, RuntimeState::Verifying, RuntimeState::Extracting] if *received == pin.size && *total == pin.size)
        );
        let dir = root.path().join(pin.version.to_string());
        assert!(!dir.join("runtime.tar.gz").exists());
        let hits = api.requests().len();
        api.route(&public_path(), Reply::status(503));
        get().await.unwrap();
        assert_eq!(api.requests().len(), hits);
        let framework = dir.join("shared");
        fs::remove_dir_all(&framework).unwrap();
        assert!(get().await.is_err());
        api.route(&public_path(), Reply::bytes(data.clone()));
        let lease = Lease::open(&dir).unwrap();
        assert!(get().await.is_err());
        assert!(!framework.exists());
        drop(lease);
        get().await.unwrap();
        assert!(framework.exists());
        api.route(&public_path(), Reply::status(503));
        let host = dir.join(format!("host/fxr/{}/libhostfxr.dylib", pin.version));
        fs::remove_file(&host).unwrap();
        assert!(get().await.is_err());
        api.route(&public_path(), Reply::bytes(data));
        get().await.unwrap();
        assert!(host.is_file());
    }

    #[tokio::test]
    async fn a_failed_api_request_falls_back_to_the_public_archive_without_credentials() {
        let root = tempfile::tempdir().unwrap();
        let token = root.path().join("github-token");
        fs::write(&token, "synthetic").unwrap();
        let data = archive(&PIN.version);
        for status in [401, 403, 404, 429, 503] {
            let api = Fake::start();
            if status == 401 {
                api.reject("synthetic");
            }
            release_asset(&api, RELEASE, &PIN.version, Reply::status(status));
            api.route(&public_path(), Reply::bytes(data.clone()));
            let runtime = runtime(
                root.path().join(status.to_string()),
                &data,
                Account::against(api.url(), token.clone()),
            );
            runtime.ensure(false).await.unwrap();
            let requests = api.requests();
            assert_eq!(requests.len(), if status == 401 { 2 } else { 3 });
            let (public, api) = requests.split_last().unwrap();
            assert!(
                api.iter()
                    .all(|r| r.contains("authorization: Bearer synthetic\r\n"))
            );
            assert!(public.starts_with(&format!("GET {} ", public_path())));
            assert!(!public.contains("synthetic"));
        }
    }

    #[tokio::test]
    async fn an_invalid_authenticated_archive_is_never_retried_or_published() {
        let root = tempfile::tempdir().unwrap();
        let token = root.path().join("github-token");
        fs::write(&token, "synthetic").unwrap();
        let data = archive(&PIN.version);
        let api = Fake::start();
        api.route(&public_path(), Reply::bytes(data.clone()));
        let runtime = runtime(
            root.path().join("private"),
            &data,
            Account::against(api.url(), token.clone()),
        );
        for size in [data.len(), data.len() + 1] {
            release_asset(&api, RELEASE, &PIN.version, Reply::bytes(vec![0; size]));
            let error = runtime.ensure(true).await.unwrap_err();
            assert!(!error.contains("synthetic"));
            assert!(!runtime.runtime_dir.exists());
            assert_eq!(runtime.root.read_dir().unwrap().count(), 0);
        }
        assert_eq!(api.requests().len(), 4);
        fs::remove_file(token).unwrap();
        runtime.ensure(true).await.unwrap();
        let requests = api.requests();
        assert_eq!(requests.len(), 5);
        assert!(!requests[4].contains("authorization:"));
    }

    #[tokio::test]
    async fn only_skua_users_prefetch_the_next_releases_runtime() {
        let api = Fake::start();
        let app = tempfile::tempdir().unwrap();
        let resources = app.path().join("Contents/Resources/skua");
        fs::create_dir_all(&resources).unwrap();
        let root = tempfile::tempdir().unwrap();
        let release = Version::parse("0.6.1-nightly.20261217.3").unwrap();
        let token = app.path().join("github-token");
        let github = Account::against(api.url(), token.clone());
        let next = Version::new(PIN.version.major, PIN.version.minor, PIN.version.patch + 1);
        let data = archive(&next);
        let manifest = serde_json::json!({
            "version": next, "size": data.len(), "sha512": hex::encode(Sha512::digest(&data)),
        });
        fs::write(resources.join("runtime.json"), manifest.to_string()).unwrap();
        release_asset(&api, &release.to_string(), &next, Reply::bytes(data));

        let data = archive(&PIN.version);
        let current = pin(&data);
        let local = app.path().join("current.tar.gz");
        fs::write(&local, data).unwrap();
        let runtime = DotnetProgress::from_source(
            PathBuf::new(),
            root.path().to_owned(),
            current,
            github,
            Some(local),
            Arc::default(),
        );
        let prefetch = || runtime.prefetch(app.path(), &release);
        prefetch().await.unwrap();
        assert!(api.requests().is_empty());
        runtime.ensure(false).await.unwrap();
        fs::write(&token, "prefetch-token").unwrap();
        prefetch().await.unwrap();
        prefetch().await.unwrap();
        assert_eq!(api.requests().len(), 2);
        assert!(
            api.requests()
                .iter()
                .all(|r| r.contains("authorization: Bearer prefetch-token\r\n"))
        );
        assert!(complete(&runtime.runtime_dir, &PIN.version));
        assert!(complete(&root.path().join(next.to_string()), &next));
    }

    #[tokio::test]
    async fn simultaneous_starts_share_a_failed_download_and_can_retry() {
        let api = Fake::start();
        let root = tempfile::tempdir().unwrap();
        let token = root.path().join("github-token");
        let github = Account::against(api.url(), token.clone());
        let data = archive(&PIN.version);
        let runtime = runtime(root.path(), &data, github);
        let start = || runtime.ensure(false);
        api.route(&public_path(), Reply::status(503));
        let (first, second) = tokio::join!(start(), start());
        assert!(first.is_err());
        assert_eq!(first, second);
        assert_eq!(api.requests().len(), 1);
        assert!(
            matches!(&*runtime.progress.borrow(), RuntimeState::Failed(error) if error.starts_with("Couldn't download .NET"))
        );
        assert_eq!(start().await, first);
        assert_eq!(
            runtime.wait(false, pending()),
            first.map_err(DotnetError::Setup)
        );
        assert_eq!(api.requests().len(), 1);

        fs::write(&token, "retry-token").unwrap();
        let cdn = Fake::start();
        cdn.route("/runtime", Reply::bytes(data));
        release_asset(
            &api,
            RELEASE,
            &PIN.version,
            Reply::status(301).header("location", "/repositories/7/releases/assets/42"),
        );
        api.route(
            "/repositories/7/releases/assets/42",
            Reply::status(302).header("location", &format!("{}/runtime", cdn.url())),
        );
        let (first, second) = tokio::join!(runtime.ensure(true), runtime.ensure(true));
        first.unwrap();
        second.unwrap();
        assert!(runtime.ready());
        start().await.unwrap();
        let requests = api.requests();
        let [public, tag, asset, redirect] = &requests[..] else {
            panic!("unexpected requests: {requests:?}")
        };
        assert!(!public.contains("authorization:"));
        for request in [tag, asset, redirect] {
            assert!(request.contains("authorization: Bearer retry-token\r\n"));
            assert_eq!(request.matches("retry-token").count(), 1);
        }
        assert!(asset.contains("accept: application/octet-stream\r\n"));
        assert!(redirect.contains("accept: application/octet-stream\r\n"));
        assert!(redirect.contains("x-github-api-version: 2022-11-28\r\n"));
        assert_eq!(cdn.requests().len(), 1);
        assert!(!cdn.requests()[0].contains("retry-token"));
    }

    #[tokio::test]
    async fn startup_detects_installed_scripts_without_modifying_their_receipt() {
        let home = tempfile::tempdir().unwrap();
        let scripts = home.path().join("Scripts");
        fs::create_dir(&scripts).unwrap();
        let receipt = scripts.join(".mira-install.json");
        let record = crate::packages::store::tests::receipt(Default::default());
        let original = serde_json::to_vec(&record).unwrap();
        fs::write(&receipt, &original).unwrap();
        let api = Fake::start();
        let data = archive(&PIN.version);
        let runtime = DotnetProgress::from_source(
            home.path().to_owned(),
            home.path().join("private"),
            pin(&data),
            Account::against(api.url(), PathBuf::new()),
            None,
            Arc::default(),
        );
        api.route(&public_path(), Reply::bytes(data));
        let mut state = runtime.progress.subscribe();
        runtime.startup(home.path());
        assert_eq!(*state.borrow(), RuntimeState::Idle);
        crate::test_support::write(&home.path().join(HOST), "host");
        runtime.startup(home.path());
        tokio::time::timeout(
            Duration::from_secs(5),
            state.wait_for(|state| *state == RuntimeState::Ready),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(runtime.runtime_dir.exists());
        assert_eq!(fs::read(&receipt).unwrap(), original);
        assert_eq!(api.requests().len(), 1);
    }

    #[tokio::test]
    async fn stopping_the_first_script_does_not_cancel_the_shared_download() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let root = tempfile::tempdir().unwrap();
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let github = Account::against(
            format!("http://{}", server.local_addr().unwrap()),
            PathBuf::new(),
        );
        let data = archive(&PIN.version);
        let runtime = runtime(root.path(), &data, github);
        let mut state = runtime.progress.subscribe();
        let stop = Arc::new(tokio::sync::Notify::new());
        let (checked, mut checks) = tokio::sync::mpsc::unbounded_channel();
        let first = tokio::task::spawn_blocking({
            let stop = stop.clone();
            let runtime = runtime.clone();
            move || {
                let mut cancelled = std::pin::pin!(stop.notified());
                runtime.wait(
                    false,
                    std::future::poll_fn(|cx| {
                        checked.send(()).unwrap();
                        cancelled.as_mut().poll(cx)
                    }),
                )
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut request = [0; 1024];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", data.len());
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&data[..1]).await.unwrap();
            let expected = RuntimeState::Downloading {
                received: 1,
                total: data.len() as u64,
            };
            state.wait_for(|state| *state == expected).await.unwrap();
            assert_eq!(checks.try_recv(), Ok(()));
            assert!(
                tokio::time::timeout(Duration::from_millis(100), checks.recv())
                    .await
                    .is_err()
            );
            stop.notify_one();
            assert_eq!(first.await.unwrap(), Err(DotnetError::Stopped));
            assert!(!runtime.runtime_dir.exists());
            let (waiting, joined) = tokio::sync::oneshot::channel();
            let second = tokio::task::spawn_blocking({
                let runtime = runtime.clone();
                move || {
                    runtime.wait(false, async {
                        waiting.send(()).unwrap();
                        pending().await
                    })
                }
            });
            joined.await.unwrap();
            socket.write_all(&data[1..]).await.unwrap();
            assert_eq!(second.await.unwrap(), Ok(()));
            assert!(runtime.ready());
            runtime.ensure(false).await.unwrap();
            assert!(complete(&runtime.runtime_dir, &PIN.version));
        })
        .await
        .unwrap();
    }

    #[test]
    fn startup_clears_interrupted_first_installs_without_enabling_skua() {
        let root = tempfile::tempdir().unwrap();
        let bundle = tempfile::tempdir().unwrap();
        crate::test_support::write(&bundle.path().join(HOST), "host");
        let runtime = DotnetProgress::new(
            bundle.path().to_owned(),
            root.path().to_owned(),
            Account::default(),
            Arc::default(),
        );
        let stale = root.path().join("9.0.1");
        fs::create_dir(&stale).unwrap();
        fs::write(stale.join(RUNTIME_RECEIPT), &PIN.sha512).unwrap();
        let work = root.path().join(".install-abCd12");
        fs::create_dir(&work).unwrap();
        fs::write(work.join("runtime.tar.gz"), "partial").unwrap();
        let lease = Lease::open(&work).unwrap();
        runtime.startup(root.path());
        assert_eq!(*runtime.progress.borrow(), RuntimeState::Idle);
        assert!(work.exists());
        drop(lease);
        runtime.startup(root.path());
        assert_eq!(*runtime.progress.borrow(), RuntimeState::Idle);
        assert!(!work.exists());
    }

    #[tokio::test]
    async fn cancelling_a_pending_download_leaves_no_partial_install() {
        let root = tempfile::tempdir().unwrap();
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let github = Account::against(
            format!("http://{}", server.local_addr().unwrap()),
            PathBuf::new(),
        );
        tokio::select! {
            incoming = server.accept() => { incoming.unwrap(); }
            result = install(root.path(), &PIN, &github, RELEASE, None, |_| {}) => panic!("unexpected result {result:?}"),
        }
        assert_eq!(root.path().read_dir().unwrap().count(), 0);
    }

    #[tokio::test]
    async fn unrecognized_directories_and_links_are_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let bytes = archive(&PIN.version);
        let local = root.path().join("fixture.tar.gz");
        let pin = pin(&bytes);
        fs::write(&local, bytes).unwrap();
        let dir = root.path().join(pin.version.to_string());
        fs::create_dir(&dir).unwrap();
        let github = Account::default();
        let get = || install(root.path(), &pin, &github, RELEASE, Some(&local), |_| {});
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
        fs::write(old.join(RUNTIME_RECEIPT), &PIN.sha512).unwrap();
        let lease = Lease::open(&old).unwrap();
        sweep(root.path(), Some(&newer));
        assert!(old.exists());
        assert!(!partial.exists());
        drop(lease);
        sweep(root.path(), None);
        assert!(old.exists());
        sweep(root.path(), Some(&newer));
        assert!(!old.exists());
        assert!(unrelated.exists());
    }
}
