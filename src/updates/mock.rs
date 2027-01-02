use std::{
    fs,
    io::{Cursor, Write as _},
    path::{Path, PathBuf},
};

use anyhow::{Result, bail};
use semver::Version;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::CURRENT;
use crate::packages::{
    RECEIPT,
    fake::{Conditions, Fake, Reply},
    github::{Account, REPOSITORY},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scenario {
    Current,
    App,
    Packages,
    Both,
    Edited,
    Partial,
}

impl std::str::FromStr for Scenario {
    type Err = anyhow::Error;
    fn from_str(text: &str) -> Result<Self> {
        Ok(match text {
            "current" => Self::Current,
            "app" => Self::App,
            "packages" => Self::Packages,
            "both" => Self::Both,
            "edited" => Self::Edited,
            "partial" => Self::Partial,
            _ => bail!("Unknown update scenario {text}"),
        })
    }
}

pub(crate) struct Sandbox {
    pub(crate) home: PathBuf,
    api: Fake,
    pub(super) version: Version,
}

impl gpui::Global for Sandbox {}

impl Sandbox {
    pub(crate) fn new(home: PathBuf, scenario: Scenario, conditions: Conditions) -> Result<Self> {
        let api = Fake::serve(conditions)?;
        let sandbox = Self {
            home,
            api,
            version: CURRENT.clone(),
        };
        releases(
            &sandbox.api,
            &sandbox.target(),
            matches!(scenario, Scenario::App | Scenario::Both),
        )?;
        let packages = sandbox.home.join("packages");
        package(&sandbox.api, &packages, "Dailies", 1, scenario)?;
        package(&sandbox.api, &packages, "Bosses", 2, scenario)?;
        Ok(sandbox)
    }

    pub(crate) fn github(&self) -> Account {
        Account::against(self.api.url(), PathBuf::new())
    }

    pub(super) fn target(&self) -> PathBuf {
        self.home.join(super::bundle::APP)
    }
}

fn archive(files: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(
            *name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}

fn info(version: &Version) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.mira.app.mock</string>
<key>MiraReleaseVersion</key><string>{version}</string>
</dict></plist>"#
    )
}

fn releases(api: &Fake, target: &Path, available: bool) -> Result<()> {
    fs::create_dir_all(target.join("Contents/MacOS"))?;
    fs::write(target.join("Contents/MacOS/mira"), b"fixture")?;
    fs::write(target.join("Contents/Info.plist"), info(&CURRENT))?;
    let path = format!("/repos/{}/{}/releases", REPOSITORY.0, REPOSITORY.1);
    let release = |version: Version, id: u64| -> Result<Value> {
        let bytes = archive(&[
            ("Mira.app/Contents/Info.plist", info(&version).as_bytes()),
            // Give the download a visible size in the update card.
            ("Mira.app/Contents/MacOS/mira", &vec![0; 1_200_000]),
        ])?;
        let asset = json!({"id":id, "name":"Mira.zip", "size":bytes.len(),
            "digest":format!("sha256:{:x}", Sha256::digest(&bytes))});
        api.route(&format!("{path}/assets/{id}"), Reply::bytes(bytes));
        Ok(json!({
            "tag_name": format!("v{version}"), "draft":false, "prerelease":!version.pre.is_empty(),
            "html_url":format!("{}/releases",env!("CARGO_PKG_REPOSITORY")),
            "body":"- **Script packages.** Review updates before installing them.\n- Remember the last selected setup in Manager.",
            "assets":[asset]
        }))
    };
    let stable = Version::new(CURRENT.major, CURRENT.minor, CURRENT.patch + 1);
    let mut nightlies = Vec::new();
    if available {
        let nightly = Version::parse(&format!(
            "{}.{}.{}-nightly.20270101.42",
            stable.major,
            stable.minor,
            stable.patch + 1
        ))?;
        nightlies.push(release(nightly, 2)?);
    }
    let latest = if available { stable } else { CURRENT.clone() };
    api.route(
        &format!("{path}/latest"),
        Reply::json(release(latest, 1)?.to_string()),
    );
    api.route(
        &format!("{path}?page=1"),
        Reply::json(json!(nightlies).to_string()),
    );
    Ok(())
}

fn package(api: &Fake, root: &Path, name: &str, id: u64, scenario: Scenario) -> Result<()> {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("scripts"))?;
    let manifest =
        |version: &str| json!({"name": name, "version": version, "mira": {}}).to_string();
    let original = manifest("1.0.0");
    let script = "export default function* () { console.log('Ready'); }\n";
    let files = [
        ("package.json", original.as_str()),
        ("scripts/run.ts", script),
    ];
    let mut hashes = serde_json::Map::new();
    for (path, text) in files {
        fs::write(dir.join(path), text)?;
        hashes.insert(path.into(), json!(format!("{:x}", Sha256::digest(text))));
    }
    let old = "a".repeat(40);
    fs::write(
        dir.join(RECEIPT),
        json!({
            "repository": id, "owner": "demo", "repo": name, "branch": "main",
            "path": "", "commit": old, "tree": old, "files": hashes
        })
        .to_string(),
    )?;
    if scenario == Scenario::Edited && id == 1 {
        fs::write(
            dir.join("scripts/run.ts"),
            format!("{script}// Local edit\n"),
        )?;
    }
    let sha = if matches!(scenario, Scenario::Current | Scenario::App) {
        old
    } else {
        "b".repeat(40)
    };
    let path = format!("/repos/demo/{name}");
    api.route(
        &format!("/repositories/{id}"),
        Reply::json(
            json!({
                "id": id, "name": name, "owner":{"login":"demo"}, "default_branch":"main"
            })
            .to_string(),
        ),
    );
    api.route(
        &format!("{path}/branches/main"),
        Reply::json(
            json!({
                "commit": {"sha": sha, "commit":{"tree":{"sha": sha}}}
            })
            .to_string(),
        ),
    );
    let next = manifest("1.1.0");
    api.route(
        &format!("{path}/contents/package.json?ref={sha}"),
        Reply::bytes(next.as_bytes().to_vec()),
    );
    let download = if scenario == Scenario::Partial && id == 2 {
        Reply::status(503)
    } else {
        Reply::bytes(archive(&[
            ("repo/package.json", next.as_bytes()),
            ("repo/scripts/run.ts", script.as_bytes()),
        ])?)
    };
    api.route(&format!("{path}/zipball/{sha}"), download);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        packages::{PackageHooks, PackageManager, PackageUpdated, packages},
        settings::{self, Channel},
        updates::{self, UpdateController, UpdateState, bundle},
    };
    use gpui::TestAppContext;

    fn setup(
        scenario: Scenario,
        conditions: Conditions,
        cx: &mut TestAppContext,
    ) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let sandbox = Sandbox::new(home.into(), scenario, conditions).unwrap();
        let prepared = cx.update(|cx| {
            settings::init(home.join("settings.json"), cx);
            let manager = PackageManager::new(
                home.join("packages"),
                home.join("skua"),
                sandbox.github(),
                PackageHooks::NONE,
                Default::default(),
                cx,
            );
            cx.set_global(sandbox);
            cx.set_global(UpdateController::new(Default::default(), cx));
            manager.start(cx)
        });
        prepared.detach();
        cx.run_until_parked();
        root
    }

    fn finish_check(cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(updates::SPIN);
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn retry_and_restart_replace_only_the_fixture_bundle(cx: &mut TestAppContext) {
        let root = setup(
            Scenario::Both,
            Conditions {
                fail_once: true,
                chunk_delay: std::time::Duration::from_millis(5),
                ..Default::default()
            },
            cx,
        );
        let package = cx.read(packages);
        let checked = package
            .update(cx, |p, cx| p.check(false, cx))
            .await
            .unwrap();
        assert_eq!(checked.available, 2);
        cx.update(|cx| UpdateController::check(true, cx).detach());
        finish_check(cx);
        let version = cx.read(|cx| {
            UpdateController::state(cx)
                .unwrap()
                .version()
                .unwrap()
                .clone()
        });
        assert!(version > *CURRENT && version.pre.is_empty());
        cx.update(UpdateController::download);
        cx.run_until_parked();
        assert!(cx.read(|cx| matches!(
            UpdateController::state(cx),
            Some(UpdateState::Available { error: Some(_), .. })
        )));
        let streamed = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = streamed.clone();
        let _watch = cx.update(|cx| {
            cx.observe_global::<UpdateController>(move |cx| {
                if let Some(UpdateState::Downloading { progress, .. }) = UpdateController::state(cx)
                    && *progress > 0.0
                    && *progress < 1.0
                {
                    seen.set(true);
                }
            })
        });
        cx.update(UpdateController::download);
        cx.run_until_parked();
        assert!(streamed.get());
        assert!(
            cx.read(|cx| matches!(UpdateController::state(cx), Some(UpdateState::Ready { .. })))
        );
        cx.update(UpdateController::restart);
        cx.run_until_parked();
        assert_eq!(
            bundle::release_version(&root.path().join(bundle::APP)).unwrap(),
            version
        );
        assert_eq!(cx.read(|cx| updates::running_version(cx).clone()), version);
        cx.executor().advance_clock(updates::COOLDOWN);
        cx.update(|cx| UpdateController::check(true, cx).detach());
        finish_check(cx);
        assert!(cx.read(|cx| matches!(UpdateController::state(cx), Some(UpdateState::Current(_)))));
        cx.update(|cx| {
            settings::set_update_channel(Channel::Nightly, cx);
            UpdateController::channel_changed(cx);
        });
        finish_check(cx);
        assert!(cx.read(|cx| {
            UpdateController::state(cx)
                .unwrap()
                .version()
                .unwrap()
                .pre
                .starts_with("nightly.")
        }));
    }

    #[gpui::test]
    async fn offline_checks_report_both_failures(cx: &mut TestAppContext) {
        let _root = setup(
            Scenario::Both,
            Conditions {
                offline: true,
                ..Default::default()
            },
            cx,
        );
        cx.update(|cx| UpdateController::check(true, cx).detach());
        finish_check(cx);
        assert!(cx.read(|cx| matches!(UpdateController::state(cx), Some(UpdateState::Failed(_)))));
        let checked = cx
            .read(packages)
            .update(cx, |p, cx| p.check(false, cx))
            .await
            .unwrap();
        assert_eq!(checked.failed, 2);
    }

    #[gpui::test]
    async fn edited_and_partial_updates_use_real_package_replacements(cx: &mut TestAppContext) {
        for scenario in [Scenario::Edited, Scenario::Partial] {
            let root = setup(scenario, Conditions::default(), cx);
            let state = cx.read(packages);
            let dailies = root.path().join("packages/Dailies");
            let bosses = root.path().join("packages/Bosses");
            let update = state
                .update(cx, |p, cx| p.update(dailies.clone(), false, cx))
                .await
                .unwrap();
            if scenario == Scenario::Edited {
                assert!(matches!(update, PackageUpdated::Edited(_)));
                let confirmed = state
                    .update(cx, |p, cx| p.update(dailies.clone(), true, cx))
                    .await
                    .unwrap();
                assert!(matches!(confirmed, PackageUpdated::Replaced));
            } else {
                assert!(matches!(update, PackageUpdated::Replaced));
                assert!(
                    state
                        .update(cx, |p, cx| p.update(bosses, false, cx))
                        .await
                        .is_err()
                );
            }
            assert!(
                fs::read_to_string(dailies.join("package.json"))
                    .unwrap()
                    .contains("1.1.0")
            );
        }
    }
}
