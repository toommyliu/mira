mod view;

use anyhow::{Context as _, Result, ensure};
use gpui::{App, AppContext as _, Application, actions};
use semver::Version;
use std::{
    fmt,
    fs::{self, File},
    num::NonZeroU32,
    os::{
        fd::AsFd as _,
        unix::fs::{MetadataExt as _, PermissionsExt as _},
    },
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

use super::{CURRENT, bundle, release};
use crate::packages::github::GitHub;

actions!(mira, [TryFix]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Code {
    pr: NonZeroU32,
    run: NonZeroU32,
}

fn number(text: &str) -> Option<NonZeroU32> {
    if text.starts_with('0') || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

impl Code {
    fn parse(text: &str) -> Option<Self> {
        let (pr, run) = text.split_once('-')?;
        Some(Self {
            pr: number(pr)?,
            run: number(run)?,
        })
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.pr, self.run)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Preview {
    pub(super) code: Code,
    issue: NonZeroU32,
}

impl Preview {
    pub(super) fn parse(version: &Version) -> Option<Self> {
        let mut parts = version.pre.as_str().strip_prefix("preview.")?.split('.');
        let code = Code {
            pr: number(parts.next()?)?,
            run: number(parts.next()?)?,
        };
        let issue = number(parts.next()?)?;
        (parts.next().is_none() && version.build.is_empty()).then_some(Self { code, issue })
    }
}

pub(crate) fn running() -> Option<Preview> {
    Preview::parse(&CURRENT)
}

pub(crate) fn listen(app: &Application) -> async_channel::Receiver<Code> {
    let (send, receive) = async_channel::bounded(1);
    app.on_open_urls(move |urls| {
        for url in urls {
            if let Some(code) = url.strip_prefix("mira://try/").and_then(Code::parse) {
                let _ = send.try_send(code);
            }
        }
    });
    receive
}

pub(crate) fn init(links: async_channel::Receiver<Code>, cx: &mut App) {
    cx.on_action(|_: &TryFix, cx| cx.defer(|cx| view::open(None, cx)));
    if running().is_some() {
        return;
    }
    cx.background_spawn(async {
        if let Ok(folder) = previews() {
            sweep(&folder);
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(code) = links.recv().await {
            cx.update(|cx| view::open(Some(code), cx));
        }
    })
    .detach();
}

fn previews() -> Result<PathBuf> {
    Ok(dirs::cache_dir()
        .context("No cache folder")?
        .join("Mira/Previews"))
}

fn session_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("try-"))
        .is_some_and(|name| name.len() == 16 && name.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn sweep(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if session_name(&path)
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && let Ok(file) = File::open(&path)
            && file.try_lock().is_ok()
        {
            cleanup(&path);
        }
    }
}

pub(crate) fn cleanup(dir: &Path) {
    if let Err(error) = fs::remove_dir_all(dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "couldn’t remove the preview");
    }
}

const APP: &str = "Mira Preview.app";

pub(crate) fn session() -> Result<Option<PathBuf>> {
    if !CURRENT.pre.starts_with("preview.") {
        return Ok(None);
    }
    let exe = std::env::current_exe()?;
    let dir = exe.ancestors().nth(4).context("Missing preview folder")?;
    let lease = File::from(std::io::stdin().as_fd().try_clone_to_owned()?).metadata()?;
    let folder = dir.metadata()?;
    ensure!(
        running().is_some()
            && session_name(dir)
            && (lease.dev(), lease.ino()) == (folder.dev(), folder.ino())
            && dir.parent() == Some(previews()?.canonicalize()?.as_path())
            && exe == dir.join(APP).join("Contents/MacOS/mira"),
        "Open the preview from Help → Try a Fix in Mira."
    );
    Ok(Some(dir.to_owned()))
}

struct Session {
    dir: TempDir,
    lease: File,
}

impl Session {
    fn new(folder: &Path) -> Result<Self> {
        fs::create_dir_all(folder)?;
        let dir = tempfile::Builder::new()
            .prefix("try-")
            .rand_bytes(16)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(folder)?;
        let lease = File::open(dir.path())?;
        lease.try_lock()?;
        ensure!(dir.path().is_dir(), "The preview folder disappeared.");
        Ok(Self { dir, lease })
    }

    async fn download(
        self,
        github: &GitHub,
        code: Code,
        zip: &release::Download,
        progress: impl FnMut(f32),
    ) -> Result<(Self, Preview)> {
        let dir = self.dir.path();
        let path = dir.join(release::ZIP);
        release::download(github, zip, &path, progress).await?;
        let app = bundle::extract(dir, &path)?;
        ensure!(
            bundle::info(&app, "CFBundleIdentifier")? == "com.mira.app.preview",
            "This download isn’t a Mira preview."
        );
        let preview = Preview::parse(&bundle::release_version(&app)?)
            .filter(|p| p.code == code)
            .context("The downloaded preview doesn’t match the code.")?;
        bundle::run(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict", "--deep"])
                .arg(&app),
        )
        .context("Couldn’t verify the preview")?;
        fs::rename(app, dir.join(APP))?;
        Ok((self, preview))
    }

    fn copy_profile(&self, data: &Path, files: &Path) -> Result<()> {
        let profile = self.dir.path().join("profile");
        fs::create_dir(&profile)?;
        crate::settings::copy_for_preview(
            &data.join("settings.json"),
            &profile.join("settings.json"),
        )?;
        let target = self.dir.path().join("files");
        fs::create_dir(&target)?;
        for name in ["scripts", "skua", "packages", "data", "armies"] {
            let from = files.join(name);
            if from.try_exists()? {
                bundle::run(
                    Command::new("/bin/cp")
                        .args(["-cRH"])
                        .arg(from)
                        .arg(&target),
                )?;
            }
        }
        crate::script_inputs::copy_for_preview(files, &target)?;
        Ok(())
    }

    fn launch(self) -> Result<std::thread::JoinHandle<()>> {
        let app = self.dir.path().join(APP);
        // The child inherits the directory lock so a relaunch of Stable cannot
        // sweep a live session, even if the original launcher has already quit.
        let mut child = Command::new(app.join("Contents/MacOS/mira"))
            .stdin(self.lease)
            .spawn()
            .context("Couldn’t open the preview")?;
        let dir = self.dir.keep();
        Ok(std::thread::Builder::new()
            .name("preview".into())
            .spawn(move || {
                if child.wait().is_ok() {
                    cleanup(&dir);
                }
            })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::fake::{Fake, Reply};
    use serde_json::json;
    use sha2::{Digest as _, Sha256};

    #[test]
    fn only_exact_codes_identify_previews() {
        let code = Code::parse("422-1").unwrap();
        assert_eq!(code.to_string(), "422-1");
        for invalid in [
            "",
            "0-1",
            "422-01",
            "422-1/other",
            "422-1?url=other",
            "-1",
            "422",
            "+42-1",
            "422-2-1",
        ] {
            assert!(Code::parse(invalid).is_none(), "{invalid}");
        }
        let preview = Preview::parse(&Version::parse("0.5.4-preview.422.1.421").unwrap()).unwrap();
        assert_eq!(preview.code, code);
        assert_eq!(preview.issue.get(), 421);
        for version in [
            "0.5.4",
            "0.5.5-nightly.20261217.185",
            "0.5.4-preview.422.1",
            "0.5.4-preview.422.1.421.2",
        ] {
            assert!(Preview::parse(&Version::parse(version).unwrap()).is_none());
        }
    }

    #[test]
    fn sweep_preserves_active_sessions_and_unrelated_folders() {
        let cache = tempfile::tempdir().unwrap();
        let active = Session::new(cache.path()).unwrap();
        let other = cache.path().join("other");
        fs::create_dir(&other).unwrap();
        let abandoned = cache.path().join("try-1234567890abcdef");
        fs::create_dir(&abandoned).unwrap();
        let link = cache.path().join("try-abcdef1234567890");
        std::os::unix::fs::symlink(&other, &link).unwrap();
        let mut child = Command::new("/bin/sleep")
            .arg("60")
            .stdin(active.lease)
            .spawn()
            .unwrap();
        let path = active.dir.keep();
        sweep(cache.path());
        let preserved = path.is_dir();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(preserved && other.is_dir() && link.is_symlink());
        assert!(!abandoned.exists());
        sweep(cache.path());
        assert!(!path.exists());
    }

    #[test]
    fn changes_in_the_temporary_profile_leave_originals_alone() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path();
        let settings = data.join("settings.json");
        let original = r#"{"remoteAccess":true,"appearance":"dark"}"#;
        fs::write(&settings, original).unwrap();
        fs::write(data.join("accounts.json"), "private").unwrap();
        fs::write(data.join("schedules.json"), "scheduled").unwrap();
        fs::create_dir(data.join("skua")).unwrap();
        fs::write(data.join("skua/CoreBots.cs"), "local").unwrap();
        let session = Session::new(&data.join("previews")).unwrap();
        session.copy_profile(data, data).unwrap();
        let temp = session.dir.path();
        let copy: serde_json::Value =
            serde_json::from_slice(&fs::read(temp.join("profile/settings.json")).unwrap()).unwrap();
        assert_eq!(copy["appearance"], "dark");
        assert_ne!(copy["remoteAccess"], true);
        assert!(
            !temp.join("profile/accounts.json").exists()
                && !temp.join("profile/schedules.json").exists()
        );
        fs::write(temp.join("files/skua/CoreBots.cs"), "edit").unwrap();
        assert_eq!(
            fs::read_to_string(data.join("skua/CoreBots.cs")).unwrap(),
            "local"
        );
        assert_eq!(fs::read_to_string(settings).unwrap(), original);
    }

    #[tokio::test]
    async fn only_a_published_matching_preview_reaches_the_launcher() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("Mira.app");
        let exe = app.join("Contents/MacOS/mira");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::copy("/usr/bin/true", &exe).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            r#"<plist version="1.0"><dict>
        <key>CFBundleIdentifier</key><string>com.mira.app.preview</string>
        <key>CFBundleExecutable</key><string>mira</string>
        <key>CFBundlePackageType</key><string>APPL</string>
        <key>MiraReleaseVersion</key><string>0.5.4-preview.422.1.421</string>
        </dict></plist>"#,
        )
        .unwrap();
        bundle::run(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&app),
        )
        .unwrap();
        let zip = root.path().join(release::ZIP);
        bundle::run(
            Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .arg(&app)
                .arg(&zip),
        )
        .unwrap();
        let bytes = fs::read(&zip).unwrap();
        let api = Fake::start();
        let github = GitHub::at(&api.url(), None).unwrap();
        let base = "/repos/toommyliu/mira/releases";
        let url = format!("{base}/tags/preview-422-1");
        let asset = format!("{base}/assets/12");
        let code = Code::parse("422-1").unwrap();
        let mut metadata = json!({
            "draft":true,"prerelease":true,"tag_name":"preview-422-1","html_url":"https://example.com","body":"Fix startup",
            "assets":[{"id":12,"size":bytes.len(),"name":release::ZIP,"digest":format!("sha256:{:x}",Sha256::digest(&bytes))}]
        });
        api.route(&url, Reply::json(metadata.to_string()));
        assert!(release::preview(&github, code).await.is_err());
        metadata["draft"] = json!(false);
        api.route(&url, Reply::json(metadata.to_string()));
        let (title, download) = release::preview(&github, code).await.unwrap();
        assert_eq!(title, "Fix startup");
        let sessions = root.path().join("sessions");
        let new = || Session::new(&sessions).unwrap();
        api.route(&asset, Reply::bytes(vec![0; bytes.len()]));
        assert!(
            new()
                .download(&github, code, &download, |_| {})
                .await
                .is_err()
        );
        api.route(&asset, Reply::bytes(bytes));
        assert!(
            new()
                .download(&github, Code::parse("422-2").unwrap(), &download, |_| {})
                .await
                .is_err()
        );
        assert_eq!(fs::read_dir(&sessions).unwrap().count(), 0);
        let (session, build) = new()
            .download(&github, code, &download, |_| {})
            .await
            .unwrap();
        assert_eq!(build.issue.get(), 421);
        assert!(session.dir.path().join(APP).is_dir());
        session.launch().unwrap().join().unwrap();
        assert_eq!(fs::read_dir(&sessions).unwrap().count(), 0);
    }
}
