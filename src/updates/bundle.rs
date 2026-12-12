use std::{
    ffi::CString,
    fs,
    os::unix::ffi::OsStrExt as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context as _, Result, bail, ensure};
use objc2_foundation::{
    NSBundle, NSFileManager, NSFileManagerItemReplacementOptions, NSSearchPathDirectory,
    NSSearchPathDomainMask, NSString, NSURL,
};
use semver::Version;

use super::release::Update;
use crate::packages::runner::{Runner, Source};

pub(super) const APP: &str = "Mira.app";
pub(super) const ID: &str = "com.mira.app";

pub(super) fn packaged() -> Option<PathBuf> {
    let bundle = NSBundle::mainBundle();
    (!cfg!(debug_assertions)
        && bundle
            .bundleIdentifier()
            .is_some_and(|id| id.to_string() == ID))
    .then(|| PathBuf::from(bundle.bundlePath().to_string()))
}

pub(super) fn translocated(app: &Path) -> bool {
    app.components()
        .any(|c| c.as_os_str() == "AppTranslocation")
}

pub(super) fn locate() -> Result<PathBuf, Option<String>> {
    let app = packaged().ok_or(None)?;
    if translocated(&app) {
        return Err(Some("Move Mira to Applications to get updates.".into()));
    }
    let folder = app.parent().ok_or(None)?;
    if !writable(folder) {
        return Err(Some(format!(
            "Mira can’t replace itself in {}.",
            folder.display()
        )));
    }
    Ok(app)
}

pub(super) fn writable(path: &Path) -> bool {
    CString::new(path.as_os_str().as_bytes())
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

pub(super) fn url(path: &Path) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

pub(super) fn file_error(error: objc2::rc::Retained<objc2_foundation::NSError>) -> anyhow::Error {
    anyhow::anyhow!(error.localizedDescription().to_string())
}

pub(crate) struct Staged {
    pub(crate) version: Version,
    pub(super) target: PathBuf,
    pub(super) dir: PathBuf,
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.dir.as_os_str().is_empty()
            && let Err(error) = fs::remove_dir_all(&self.dir)
        {
            tracing::warn!(%error, dir = %self.dir.display(), "couldn't remove the update folder");
        }
    }
}

impl Staged {
    pub(super) fn workspace(target: &Path) -> Result<PathBuf> {
        let dir = NSFileManager::defaultManager()
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::ItemReplacementDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                Some(&url(target)),
                true,
            )
            .map_err(file_error)?;
        dir.path()
            .map(|path| PathBuf::from(path.to_string()))
            .context("macOS gave no folder for the update")
    }

    pub(super) fn new(target: PathBuf, version: Version) -> Result<Self> {
        Ok(Self {
            dir: Self::workspace(&target)?,
            version,
            target,
        })
    }

    pub(super) fn unpack(&self, zip: &Path) -> Result<()> {
        run(Command::new("/usr/bin/ditto")
            .arg("-x")
            .arg("-k")
            .arg(zip)
            .arg(&self.dir))
        .context("Couldn’t unpack the update")?;
        fs::remove_file(zip)?;
        let app = self.dir.join(APP);
        ensure!(
            app.join("Contents/MacOS/mira").is_file()
                && info(&app, "CFBundleIdentifier")? == info(&self.target, "CFBundleIdentifier")?
                && release_version(&app)? == self.version,
            "The download isn’t Mira {}",
            super::version_label(&self.version)
        );
        Ok(())
    }

    pub(super) fn support(&self, source: &Source, update: &Update) -> Result<Option<Runner>> {
        let resources = self.dir.join(APP).join("Contents/Resources");
        let Some((digest, bytes)) = update.required_support() else {
            if !update.has_runner_asset()
                && matches!(source.installed(), Ok(Some(_)))
                && let Some(runner) = source.load_from(&resources)?
            {
                ensure!(
                    runner.verified()?.is_some(),
                    "This release is missing the C# support required by the update."
                );
            }
            return Ok(None);
        };
        let runner = source
            .load_from(&resources)?
            .context("The update is missing its C# support manifest")?;
        ensure!(
            runner.matches_asset(digest, bytes),
            "The C# support manifest doesn’t match the release"
        );
        Ok(Some(runner))
    }

    pub(super) fn check_support(&self, source: &Source, update: &mut Update) -> Result<()> {
        if update.required_support().is_none() {
            update.refresh_support(source)?;
        }
        if let Some(runner) = self.support(source, update)? {
            ensure!(
                runner.verified()?.is_some(),
                "C# support changed. Download the update again."
            );
        }
        Ok(())
    }

    pub(super) fn install(&self) -> Result<()> {
        replace(&self.target, &self.dir.join(APP)).with_context(|| {
            format!(
                "Couldn’t install Mira {}",
                super::version_label(&self.version)
            )
        })
    }

    #[cfg(test)]
    pub(crate) fn preview(version: Version) -> Self {
        Self {
            version,
            target: PathBuf::new(),
            dir: PathBuf::new(),
        }
    }
}

pub(super) fn replace(target: &Path, with: &Path) -> Result<()> {
    NSFileManager::defaultManager()
        .replaceItemAtURL_withItemAtURL_backupItemName_options_resultingItemURL_error(
            &url(target),
            &url(with),
            None,
            NSFileManagerItemReplacementOptions::empty(),
            None,
        )
        .map_err(file_error)?;
    Ok(())
}

pub(super) fn reopen(app: &Path) -> Result<()> {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"while /bin/kill -0 "$1" 2>/dev/null; do /bin/sleep 0.2; done; exec /usr/bin/open "$2""#)
        .arg("sh")
        .arg(std::process::id().to_string())
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Couldn’t schedule Mira to reopen")?;
    Ok(())
}

pub(super) fn release_version(app: &Path) -> Result<Version> {
    let version =
        info(app, "MiraReleaseVersion").or_else(|_| info(app, "CFBundleShortVersionString"))?;
    Ok(Version::parse(&version)?)
}

pub(super) fn info(app: &Path, key: &str) -> Result<String> {
    let output = run(Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist")))?;
    Ok(String::from_utf8(output)?.trim().to_owned())
}

pub(super) fn run(command: &mut Command) -> Result<Vec<u8>> {
    let output = command.stdin(Stdio::null()).output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read as _, Write as _};

    use crate::{
        packages::{
            fake::{Fake, Reply},
            github::GitHub,
            runner::ASSET,
        },
        updates::{
            Channel, Progress, fetch,
            release::{self, Update},
        },
    };
    use serde_json::{Value, json};
    use sha2::{Digest as _, Sha256};

    use super::*;

    fn app(root: &Path, version: &str, marker: &str) -> PathBuf {
        let app = root.join(APP);
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/MacOS/mira"), marker).unwrap();
        std::os::unix::fs::symlink("MacOS/mira", app.join("Contents/link")).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{ID}</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>"#
            ),
        )
        .unwrap();
        app
    }

    fn zip(root: &Path, version: &str) -> PathBuf {
        bundle(root, version, None)
    }

    fn bundle(root: &Path, version: &str, manifest: Option<&serde_json::Value>) -> PathBuf {
        let source = root.join(format!("build-{version}"));
        let app = app(&source, version, version);
        if let Some(manifest) = manifest {
            write_manifest(&app, manifest);
        }
        if let Some((base, _)) = version.split_once('-') {
            let plist = app.join("Contents/Info.plist");
            run(Command::new("/usr/bin/plutil")
                .args(["-replace", "CFBundleShortVersionString", "-string", base])
                .arg(&plist))
            .unwrap();
            run(Command::new("/usr/bin/plutil")
                .args(["-insert", "MiraReleaseVersion", "-string", version])
                .arg(plist))
            .unwrap();
        }
        let zip = root.join(format!("{version}.zip"));
        run(Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(app)
            .arg(&zip))
        .unwrap();
        zip
    }

    fn write_manifest(app: &Path, manifest: &serde_json::Value) {
        let dir = app.join("Contents/Resources/skua");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    }

    #[test]
    fn the_packaging_script_stamps_the_id_mira_checks_for() {
        let script = include_str!("../../scripts/bundle-app");
        assert!(
            script
                .lines()
                .any(|line| line == format!("identifier={ID}"))
        );
    }

    #[test]
    fn installs_a_downloaded_zip_over_the_running_app() {
        let root = crate::storyboard::scratch("update-install");
        let target = app(&root.join("Applications"), "0.1.0", "old");
        let new = Version::new(0, 2, 0);

        let wrong = Staged::new(target.clone(), new.clone()).unwrap();
        assert!(wrong.unpack(&zip(&root, "0.1.9")).is_err());
        let dir = wrong.dir.clone();
        drop(wrong);
        assert!(!dir.exists());

        let staged = Staged::new(target.clone(), new).unwrap();
        staged.unpack(&zip(&root, "0.2.0")).unwrap();
        assert_eq!(
            info(&target, "CFBundleShortVersionString").unwrap(),
            "0.1.0"
        );
        staged.install().unwrap();
        assert_eq!(
            info(&target, "CFBundleShortVersionString").unwrap(),
            "0.2.0"
        );
        assert_eq!(
            fs::read_to_string(target.join("Contents/link")).unwrap(),
            "0.2.0"
        );
        let dir = staged.dir.clone();
        drop(staged);
        assert!(!dir.exists());

        for run in [41, 42] {
            let version = format!("0.2.1-nightly.20261127.{run}");
            let staged = Staged::new(target.clone(), Version::parse(&version).unwrap()).unwrap();
            staged.unpack(&zip(&root, &version)).unwrap();
            staged.install().unwrap();
            assert_eq!(
                info(&target, "CFBundleShortVersionString").unwrap(),
                "0.2.1"
            );
            assert_eq!(release_version(&target).unwrap().to_string(), version);
        }
        let mismatch =
            Staged::new(target, Version::parse("0.2.1-nightly.20261127.44").unwrap()).unwrap();
        assert!(
            mismatch
                .unpack(&zip(&root, "0.2.1-nightly.20261127.43"))
                .is_err()
        );
    }

    const RELEASES: &str = "/repos/toommyliu/mira/releases";
    const NIGHTLY: &str = "0.6.1-nightly.20261210.97";

    fn runner(build: &str) -> (Value, Vec<u8>) {
        let mut identity = json!({"name":"Mira.Skua","build":build,"protocol":1,"rid":"osx-arm64","runtime":"10.0.16"});
        let mut zip = zip::ZipWriter::new(Cursor::new(vec![]));
        let host = format!(
            r#"#!/bin/sh
case "$1" in
    identity) echo '{identity}' ;;
    run) printf ready; read line; /bin/cat Mira.Skua.dll ;;
esac
"#
        );
        for (name, content) in [
            ("Mira.Skua", host.as_str()),
            ("Mira.Skua.dll", build),
            ("Mira.Skua.deps.json", "{}"),
            (
                "Mira.Skua.runtimeconfig.json",
                r#"{"runtimeOptions":{"includedFrameworks":[{"name":"Microsoft.NETCore.App","version":"10.0.16"}]}}"#,
            ),
            ("libcoreclr.dylib", "runtime"),
            ("libhostfxr.dylib", "host"),
            ("libhostpolicy.dylib", "policy"),
            ("System.Private.CoreLib.dll", "core"),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        identity["asset"] = json!(ASSET);
        identity["bytes"] = json!(bytes.len());
        identity["sha256"] = json!(hex::encode(Sha256::digest(&bytes)));
        (identity, bytes)
    }

    struct Fixture {
        api: Fake,
        github: GitHub,
        source: Source,
        target: PathBuf,
        root: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = crate::storyboard::scratch(name);
            let target = app(&root.join("Applications"), "0.6.0", "old");
            let api = Fake::start();
            let github = GitHub::at(&api.url(), None).unwrap();
            let source = Source::fixture(target.join("Contents/Resources"), root.join("data"));
            Self {
                api,
                github,
                source,
                target,
                root,
            }
        }

        fn publish(
            &self,
            version: &str,
            manifest: Option<&Value>,
            support: Option<&(Value, Vec<u8>)>,
        ) -> Channel {
            let root = self
                .root
                .join(format!("release-{}", self.api.requests().len()));
            let bytes = fs::read(bundle(&root, version, manifest)).unwrap();
            let (app_id, runner_id) = if version == "0.6.0" { (3, 4) } else { (1, 2) };
            let mut assets = vec![
                json!({"id":app_id,"name":"Mira.zip","size":bytes.len(),"digest":format!("sha256:{}", hex::encode(Sha256::digest(&bytes)))}),
            ];
            self.api
                .route(&format!("{RELEASES}/assets/{app_id}"), Reply::bytes(bytes));
            if let Some((manifest, runner)) = support {
                assets.push(json!({"id":runner_id,"name":ASSET,"size":runner.len(),"digest":format!("sha256:{}",manifest["sha256"].as_str().unwrap())}));
                self.api.route(
                    &format!("{RELEASES}/assets/{runner_id}"),
                    Reply::bytes(runner.clone()),
                );
            }
            let channel = Channel::of(&Version::parse(version).unwrap()).unwrap();
            let nightly = channel == Channel::Nightly;
            let metadata = json!({"tag_name":format!("v{version}"),"draft":false,"prerelease":nightly,"html_url":"","assets":assets});
            self.api.route(
                &format!("{RELEASES}/tags/v{version}"),
                Reply::json(metadata.to_string()),
            );
            if nightly {
                self.api.route(
                    &format!("{RELEASES}?page=1"),
                    Reply::json(json!([metadata]).to_string()),
                );
            } else {
                self.api.route(
                    &format!("{RELEASES}/latest"),
                    Reply::json(metadata.to_string()),
                );
            }
            channel
        }

        async fn offer(&self, version: &str, support: Option<&(Value, Vec<u8>)>) -> Update {
            let channel = self.publish(version, support.map(|s| &s.0), support);
            release::latest(
                &self.github,
                &release_version(&self.target).unwrap(),
                channel,
                &self.source,
            )
            .await
            .unwrap()
            .unwrap()
        }

        async fn fetch(
            &self,
            update: &mut Update,
            progress: impl FnMut(Progress),
        ) -> Result<Option<Staged>> {
            fetch(
                &self.github,
                update,
                Staged::new(self.target.clone(), update.version.clone())?,
                &self.source,
                progress,
            )
            .await
        }

        fn requests(&self, from: usize) -> Vec<String> {
            self.api.requests()[from..]
                .iter()
                .map(|request| {
                    request
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .strip_prefix(RELEASES)
                        .unwrap()
                        .to_string()
                })
                .collect()
        }

        async fn install_current(&self) -> std::sync::Arc<crate::packages::runner::Verified> {
            let stable = runner("stable");
            write_manifest(&self.target, &stable.0);
            self.publish("0.6.0", Some(&stable.0), Some(&stable));
            let current = self.source.load().unwrap().unwrap();
            current
                .ensure_for(&self.github, &Version::new(0, 6, 0), |_| {})
                .await
                .unwrap();
            current.verified().unwrap().unwrap()
        }
    }

    #[tokio::test]
    async fn cancelling_support_cleans_up_the_verified_app_and_allows_retry() {
        let f = Fixture::new("update-cancel");
        let active = f.install_current().await;
        let mut update = f.offer(NIGHTLY, Some(&runner("next"))).await;
        let other = Staged::new(f.target.clone(), update.version.clone()).unwrap();
        let mut channel = crate::updates::UpdateChannel::default();
        for during_transfer in [false, true] {
            let pending = Staged::new(f.target.clone(), update.version.clone()).unwrap();
            let dir = pending.dir.clone();
            let cancelled = channel.begin_download();
            let start = f.api.requests().len();
            let result = crate::updates::until_cancelled(
                cancelled,
                fetch(&f.github, &mut update, pending, &f.source, |step| {
                    if let Progress::Support(fraction) = step
                        && (!during_transfer || fraction == 1.0)
                    {
                        assert!(dir.join(APP).is_dir());
                        channel.reset();
                    }
                }),
            )
            .await;
            assert!(result.is_none());
            if during_transfer {
                assert_eq!(f.requests(start).last().unwrap(), "/assets/2");
            } else {
                assert_eq!(f.requests(start), ["/assets/1"]);
            }
            assert!(active.still_installed());
            assert!(!dir.exists());
            assert!(other.dir.exists());
            let root = f.root.join("data/runners/skua");
            assert_eq!(fs::read_dir(root).unwrap().count(), 1);
        }
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        staged.check_support(&f.source, &mut update).unwrap();
    }

    #[gpui::test]
    fn package_changes_refresh_the_visible_offer_locally(cx: &mut gpui::TestAppContext) {
        use crate::updates::{Updates, block_on};
        let f = Fixture::new("update-visible");
        let next = runner("next");
        let update = block_on(async { Ok(f.offer(NIGHTLY, Some(&next)).await) }).unwrap();
        assert_eq!(update.support_size(), None);
        cx.update(|cx| {
            cx.set_global(Updates::Available {
                update,
                error: None,
            })
        });
        block_on(async { Ok(f.install_current().await) }).unwrap();
        let start = f.api.requests().len();
        cx.update(|cx| Updates::support_changed(f.source.clone(), cx));
        cx.run_until_parked();
        let size = cx.update(|cx| cx.global::<Updates>().update().unwrap().support_size());
        assert_eq!(size, Some(next.1.len() as u64));
        assert!(f.requests(start).is_empty());
    }

    #[tokio::test]
    async fn installing_support_after_an_offer_requires_accepting_the_extra_download() {
        let f = Fixture::new("update-refresh");
        let next = runner("next");
        let mut update = f.offer(NIGHTLY, Some(&next)).await;
        assert_eq!(update.support_size(), None);
        let active = f.install_current().await;
        let start = f.api.requests().len();
        assert!(
            f.fetch(&mut update, |_| panic!("unexpected transfer"))
                .await
                .unwrap()
                .is_none()
        );
        assert!(f.requests(start).is_empty());
        assert_eq!(update.support_size(), Some(next.1.len() as u64));

        let mut steps = Vec::new();
        let staged = f
            .fetch(&mut update, |step| steps.push(step.fraction()))
            .await
            .unwrap()
            .unwrap();
        assert!(steps.windows(2).all(|pair| pair[0] <= pair[1]));
        let app = update.size() as f32;
        assert!(steps.contains(&(app / (app + next.1.len() as f32))));
        assert_eq!(steps.last(), Some(&1.0));
        assert_eq!(
            f.requests(start),
            ["/assets/1", "/tags/v0.6.1-nightly.20261210.97", "/assets/2"]
        );
        staged.check_support(&f.source, &mut update).unwrap();
        assert!(active.still_installed());

        let root = f.root.join("data/runners/skua");
        fs::rename(&root, f.root.join("moved")).unwrap();
        assert!(staged.check_support(&f.source, &mut update).is_err());
        assert_eq!(release_version(&f.target).unwrap(), Version::new(0, 6, 0));
    }

    #[tokio::test]
    async fn removing_support_revises_the_offer_to_just_the_app() {
        let f = Fixture::new("update-removed");
        let active = f.install_current().await;
        let next = runner("next");
        let mut update = f.offer(NIGHTLY, Some(&next)).await;
        assert_eq!(update.support_size(), Some(next.1.len() as u64));
        let moved = f.root.join("moved");
        let dir = active.host().parent().unwrap();
        fs::rename(dir, &moved).unwrap();
        let start = f.api.requests().len();
        assert!(
            f.fetch(&mut update, |_| panic!("unexpected transfer"))
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(update.support_size(), None);
        assert!(f.requests(start).is_empty());
        let mut steps = Vec::new();
        let staged = f
            .fetch(&mut update, |step| {
                assert!(matches!(step, Progress::App(_)));
                steps.push(step.fraction());
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(steps.last(), Some(&1.0));
        staged.check_support(&f.source, &mut update).unwrap();
        assert_eq!(f.requests(start), ["/assets/1"]);
        assert!(moved.join("Mira.Skua").is_file());
    }

    #[tokio::test]
    async fn support_appearing_during_the_app_download_needs_a_new_offer() {
        let f = Fixture::new("update-during");
        let active = f.install_current().await;
        let dir = active.host().parent().unwrap();
        let moved = f.root.join("moved");
        fs::rename(dir, &moved).unwrap();
        let next = runner("next");
        let mut update = f.offer(NIGHTLY, Some(&next)).await;
        let start = f.api.requests().len();
        let result = f
            .fetch(&mut update, |step| {
                assert!(matches!(step, Progress::App(_)));
                if step.fraction() == 1.0 {
                    fs::rename(&moved, dir).unwrap();
                }
            })
            .await
            .unwrap();
        assert!(result.is_none());
        assert_eq!(update.support_size(), Some(next.1.len() as u64));
        assert_eq!(f.requests(start), ["/assets/1"]);
        assert!(active.still_installed());
    }

    #[tokio::test]
    async fn repairing_a_damaged_cached_runner_needs_its_own_offer() {
        let f = Fixture::new("update-repair");
        let active = f.install_current().await;
        let next = runner("next");
        let mut update = f.offer(NIGHTLY, Some(&next)).await;
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        let cached = staged.support(&f.source, &update).unwrap().unwrap();
        fs::remove_file(cached.ready().unwrap().unwrap()).unwrap();
        assert!(staged.check_support(&f.source, &mut update).is_err());

        let mut update = f.offer(NIGHTLY, Some(&next)).await;
        assert_eq!(update.support_size(), None);
        let start = f.api.requests().len();
        assert!(f.fetch(&mut update, |_| {}).await.unwrap().is_none());
        assert_eq!(f.requests(start), ["/assets/1"]);
        assert_eq!(update.support_size(), Some(next.1.len() as u64));
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        staged.check_support(&f.source, &mut update).unwrap();
        assert!(active.still_installed());
    }

    #[tokio::test]
    async fn a_bad_current_manifest_or_unreadable_receipt_does_not_block_an_app_update() {
        use std::os::unix::fs::PermissionsExt as _;
        for bad_manifest in [false, true] {
            let f = Fixture::new(&format!("update-invalid-{bad_manifest}"));
            let active = f.install_current().await;
            let record = active.host().parent().unwrap().join(".mira-runner.json");
            let original = fs::read(&record).unwrap();
            if bad_manifest {
                let mut incompatible = runner("stable").0;
                incompatible["protocol"] = json!(999);
                write_manifest(&f.target, &incompatible);
            } else {
                fs::set_permissions(&record, fs::Permissions::from_mode(0o000)).unwrap();
            }
            let start = f.api.requests().len();
            let mut update = f.offer("0.6.1", Some(&runner("next"))).await;
            assert_eq!(update.support_size(), None);
            let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
            staged.check_support(&f.source, &mut update).unwrap();
            staged.install().unwrap();
            assert_eq!(f.requests(start), ["/latest", "/assets/1"]);
            if !bad_manifest {
                assert_eq!(record.metadata().unwrap().permissions().mode() & 0o777, 0);
                fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
            }
            assert_eq!(fs::read(&record).unwrap(), original);
            assert_eq!(release_version(&f.target).unwrap(), Version::new(0, 6, 1));
        }
    }

    #[tokio::test]
    async fn inaccessible_support_does_not_block_an_app_update() {
        let f = Fixture::new("update-unreadable");
        let active = f.install_current().await;
        let data = f.root.join("data");
        fs::rename(data.join("runners"), data.join("original")).unwrap();
        std::os::unix::fs::symlink("original", data.join("runners")).unwrap();
        let start = f.api.requests().len();
        let mut update = f.offer("0.6.1", Some(&runner("next"))).await;
        assert_eq!(update.support_size(), None);
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        staged.check_support(&f.source, &mut update).unwrap();
        staged.install().unwrap();
        assert_eq!(f.requests(start), ["/latest", "/assets/1"]);
        assert!(data.join("runners").is_symlink());
        assert!(active.host().is_file());
    }

    #[tokio::test]
    async fn app_only_releases_ignore_unreadable_support() {
        let f = Fixture::new("update-plain-unreadable");
        write_manifest(&f.target, &runner("current").0);
        fs::create_dir_all(f.root.join("data")).unwrap();
        std::os::unix::fs::symlink("missing", f.root.join("data/runners")).unwrap();
        let mut update = f.offer("0.6.1", None).await;
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        staged.check_support(&f.source, &mut update).unwrap();
        staged.install().unwrap();
        assert_eq!(f.requests(0), ["/latest", "/assets/1"]);
    }

    #[tokio::test]
    async fn only_managed_support_follows_the_app_across_channels() {
        let f = Fixture::new("update-support");
        let stable = runner("stable");
        let nightly = runner("nightly");
        write_manifest(&f.target, &stable.0);
        fs::create_dir_all(f.root.join("skua/Scripts")).unwrap();
        fs::write(f.root.join("skua/Scripts/CoreBots.cs"), "local").unwrap();
        let mut update = f.offer(NIGHTLY, Some(&nightly)).await;
        assert_eq!(update.support_size(), None);
        let start = f.api.requests().len();
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        assert_eq!(f.requests(start), ["/assets/1"]);
        assert!(!f.root.join("data/runners").exists());
        let active = f.install_current().await;
        let mut running = Command::new(active.host())
            .arg("run")
            .current_dir(active.host().parent().unwrap())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = [0; 5];
        running
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut ready)
            .unwrap();
        assert_eq!(&ready, b"ready");
        assert!(staged.check_support(&f.source, &mut update).is_err());
        drop(staged);

        let mut update = f.offer(NIGHTLY, Some(&nightly)).await;
        assert_eq!(update.support_size(), Some(nightly.1.len() as u64));
        f.api.route(
            &format!("{RELEASES}/assets/2"),
            Reply::bytes(nightly.1[..50].to_vec()),
        );
        let start = f.api.requests().len();
        assert!(f.fetch(&mut update, |_| {}).await.is_err());
        assert_eq!(
            f.requests(start),
            ["/assets/1", "/tags/v0.6.1-nightly.20261210.97", "/assets/2"]
        );
        assert!(active.still_installed());
        assert_eq!(release_version(&f.target).unwrap(), Version::new(0, 6, 0));

        f.api.route(
            &format!("{RELEASES}/assets/2"),
            Reply::bytes(nightly.1.clone()),
        );
        let start = f.api.requests().len();
        let mut progress = Vec::new();
        let staged = f
            .fetch(&mut update, |step| progress.push(step.fraction()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            f.requests(start),
            ["/assets/1", "/tags/v0.6.1-nightly.20261210.97", "/assets/2"]
        );
        assert!(progress.windows(2).all(|p| p[0] <= p[1]));
        assert!(progress[0] < 1.0);
        assert_eq!(progress.last(), Some(&1.0));
        staged.check_support(&f.source, &mut update).unwrap();
        let manifest = staged
            .dir
            .join(APP)
            .join("Contents/Resources/skua/manifest.json");
        fs::remove_file(&manifest).unwrap();
        assert!(staged.check_support(&f.source, &mut update).is_err());
        write_manifest(&staged.dir.join(APP), &stable.0);
        assert!(staged.check_support(&f.source, &mut update).is_err());
        write_manifest(&staged.dir.join(APP), &nightly.0);
        staged.check_support(&f.source, &mut update).unwrap();
        assert!(active.still_installed());
        staged.install().unwrap();
        let next = f
            .source
            .installed()
            .unwrap()
            .unwrap()
            .verified()
            .unwrap()
            .unwrap();
        assert_ne!(active.digest(), next.digest());
        assert!(running.try_wait().unwrap().is_none());
        let output = running.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"stable");
        assert_eq!(release_version(&f.target).unwrap().to_string(), NIGHTLY);

        let mut rollback = f.offer("0.6.1", Some(&stable)).await;
        assert_eq!(rollback.support_size(), None);
        let start = f.api.requests().len();
        let staged = f.fetch(&mut rollback, |_| {}).await.unwrap().unwrap();
        staged.check_support(&f.source, &mut rollback).unwrap();
        staged.install().unwrap();
        assert_eq!(f.requests(start), ["/assets/1"]);
        assert!(next.still_installed() && active.still_installed());
        assert_eq!(
            f.source.load().unwrap().unwrap().ready().unwrap().unwrap(),
            active.host()
        );
    }

    #[tokio::test]
    async fn invalid_runner_downloads_cannot_leave_managed_support_behind() {
        let f = Fixture::new("update-bad-runner");
        let current = Version::new(0, 6, 0);
        let digest = format!("sha256:{}", "ab".repeat(32));
        let advertise = |size: u64, checksum: Option<&str>| {
            let data = json!({
                "tag_name":"v0.6.1", "draft":false, "prerelease":false, "html_url":"",
                "assets":[
                    {"id":1, "name":"Mira.zip", "size":500, "digest":digest},
                    {"id":2, "name":ASSET, "size":size, "digest":checksum}
                ]
            });
            f.api
                .route(&format!("{RELEASES}/latest"), Reply::json(data.to_string()));
        };
        let latest = || release::latest(&f.github, &current, Channel::Stable, &f.source);
        advertise(42, None);
        let mut before_install = latest().await.unwrap().unwrap();
        assert_eq!(before_install.support_size(), None);
        let active = f.install_current().await;
        let start = f.api.requests().len();
        for (size, checksum) in [
            (42, None),
            (42, Some("sha256:invalid")),
            (0, Some(digest.as_str())),
        ] {
            advertise(size, checksum);
            let error = latest()
                .await
                .err()
                .expect("invalid managed runner was ignored");
            assert!(format!("{error:#}").contains("C# support"));
        }
        assert!(
            f.fetch(&mut before_install, |_| panic!("unexpected download"))
                .await
                .is_err()
        );
        assert_eq!(f.requests(start), ["/latest", "/latest", "/latest"]);
        assert!(active.still_installed());
    }

    #[tokio::test]
    async fn a_missing_runner_asset_requires_a_verified_local_copy_for_managed_updates() {
        let f = Fixture::new("update-unlisted-runner");
        let current = Version::new(0, 6, 0);
        let unlisted = runner("unlisted");
        let offer = |manifest: &Value| {
            let channel = f.publish("0.6.1", Some(manifest), None);
            release::latest(&f.github, &current, channel, &f.source)
        };
        let mut update = offer(&unlisted.0).await.unwrap().unwrap();
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        staged.check_support(&f.source, &mut update).unwrap();
        let active = f.install_current().await;
        assert!(staged.check_support(&f.source, &mut update).is_err());

        let start = f.api.requests().len();
        let mut update = offer(&unlisted.0).await.unwrap().unwrap();
        let error = f
            .fetch(&mut update, |_| {})
            .await
            .err()
            .expect("missing runner");
        assert!(format!("{error:#}").contains("C# support"));
        assert!(active.still_installed());
        assert_eq!(release_version(&f.target).unwrap(), current);

        let mut update = offer(&runner("stable").0).await.unwrap().unwrap();
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        staged.check_support(&f.source, &mut update).unwrap();
        assert_eq!(
            f.requests(start),
            ["/latest", "/assets/1", "/latest", "/assets/1"]
        );
    }

    #[tokio::test]
    async fn a_release_without_support_still_installs_the_app() {
        let f = Fixture::new("update-plain-app");
        let current = f.install_current().await;
        let start = f.api.requests().len();
        let mut update = f.offer("0.6.1", None).await;
        let staged = f.fetch(&mut update, |_| {}).await.unwrap().unwrap();
        staged.check_support(&f.source, &mut update).unwrap();
        staged.install().unwrap();
        assert_eq!(f.requests(start), ["/latest", "/assets/1"]);
        assert_eq!(release_version(&f.target).unwrap(), Version::new(0, 6, 1));
        assert!(current.still_installed());
    }
}
