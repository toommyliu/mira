use std::{
    fs::{self, File},
    os::unix::fs::OpenOptionsExt as _,
    path::Path,
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};
use serde_json::json;

use super::Startup;
use crate::{
    data_file,
    packages::fake::Conditions,
    script_inputs,
    settings::{Settings, Start},
    updates::mock::{Sandbox, Scenario},
};

const HELP: &str = "\
cargo run -- [--profile NAME] [--no-seed] [--reset]

  --profile NAME   Use a persistent profile in this worktree (default: default).
                   demo starts with sample accounts and scripts.
                   clean starts empty on every launch.
  --no-seed        Skip copying appearance and shortcuts on first use.
  --reset          Delete the selected profile and recreate it.

  --mock-updates SCENARIO   Use local updates in the demo profile by default.
                            current, app, packages, both, edited or partial
                            Each launch recreates the app and package fixtures.
  --mock-slow               Stream downloads over several seconds.
  --mock-fail-once          Fail the first download, then allow retries.
  --mock-offline            Fail all update requests.";

#[derive(Default)]
struct Options {
    name: Option<String>,
    reset: bool,
    no_seed: bool,
}

pub(super) struct ProfileLock(File);

impl Drop for ProfileLock {
    fn drop(&mut self) {
        // A concurrently forked child can hold a duplicate until exec.
        let _ = self.0.unlock();
    }
}

pub(super) fn open() -> Result<Option<(ProfileLock, Startup)>> {
    let mut options = Options::default();
    let mut scenario = None;
    let mut conditions = Conditions::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--profile" if options.name.is_none() => {
                options.name = Some(args.next().context("Missing profile name")?)
            }
            "--mock-updates" if scenario.is_none() => {
                scenario = Some(args.next().context(HELP)?.parse::<Scenario>()?);
            }
            "--mock-slow" => conditions.chunk_delay = Duration::from_millis(100),
            "--mock-fail-once" => conditions.fail_once = true,
            "--mock-offline" => conditions.offline = true,
            "--reset" => options.reset = true,
            "--no-seed" => options.no_seed = true,
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(None);
            }
            _ => bail!("Unknown argument {arg}\n{HELP}"),
        }
    }
    let settings = dirs::data_dir().map(|dir| dir.join("Mira/settings.json"));
    ensure!(
        scenario.is_some() || conditions == Conditions::default(),
        "Mock conditions require --mock-updates\n{HELP}"
    );
    if scenario.is_some() && options.name.is_none() {
        options.name = Some("demo".into());
    }
    let (lock, mut startup) =
        options.open(Path::new(env!("CARGO_MANIFEST_DIR")), settings.as_deref())?;
    if let Some(scenario) = scenario {
        startup.sandbox = Some(sandbox(&startup, scenario, conditions)?);
    }
    Ok(Some((lock, startup)))
}

impl Options {
    fn open(&self, worktree: &Path, source: Option<&Path>) -> Result<(ProfileLock, Startup)> {
        let name = self.name.as_deref().unwrap_or("default");
        ensure!(
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && name.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'-' | b'_')),
            "Use a lowercase profile name starting with a letter (a-z, 0-9, - or _)"
        );
        let base = worktree.join(".mira");
        let profiles = base.join("profiles");
        for dir in [&base, &profiles] {
            fs::create_dir_all(dir)?;
            ensure!(
                !dir.is_symlink(),
                "Refusing linked directory {}",
                dir.display()
            );
        }

        let root = profiles.join(name);
        ensure!(
            !root.is_symlink(),
            "Refusing linked profile {}",
            root.display()
        );
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW)
            .open(root.with_extension("lock"))?;
        lock.try_lock()
            .with_context(|| format!("Profile {name} is in use"))?;
        let lock = ProfileLock(lock);
        let startup = Startup {
            data: root.join("data"),
            files: root.join("files"),
            skua_cache: root.join("cache/skua"),
            sandbox: None,
        };
        let marker = root.join(".mira-profile");
        // Keep the marker outside the trees being cleared so an interrupted
        // reset or first launch can finish the next time this profile opens.
        let resetting = root.join(".mira-resetting");
        fs::create_dir_all(&root)?;
        if marker.is_file() {
            if !self.reset && name != "clean" {
                return Ok((lock, startup));
            }
            fs::rename(&marker, &resetting)?;
        } else if !resetting.is_file() {
            ensure!(
                fs::read_dir(&root)?.next().is_none(),
                "Unrecognized profile directory {}",
                root.display()
            );
            File::create_new(&resetting)?;
        }
        for folder in [&startup.data, &startup.files, &root.join("cache")] {
            if folder.try_exists()? {
                fs::remove_dir_all(folder)?;
            }
        }

        let mut settings = Settings::default();
        if !self.no_seed
            && name != "clean"
            && let Some(saved) =
                source.and_then(|path| data_file::read_json::<Settings>(path).ok().flatten())
        {
            settings = Settings {
                appearance: saved.appearance,
                colors: saved.colors,
                font: saved.font,
                mono_font: saved.mono_font,
                font_smoothing: saved.font_smoothing,
                text_size: saved.text_size,
                mono_size: saved.mono_size,
                pointer_cursors: saved.pointer_cursors,
                sidebar_width: saved.sidebar_width,
                hide_sidebar: saved.hide_sidebar,
                hide_manager_sidebar: saved.hide_manager_sidebar,
                shortcuts: saved.shortcuts,
                ..Settings::default()
            };
        }
        if name == "demo" {
            settings.start = Start::Manager;
            demo(&startup)?;
        }
        data_file::write_json(&startup.data.join("settings.json"), &settings)?;
        fs::rename(resetting, marker)?;
        Ok((lock, startup))
    }
}

fn sandbox(startup: &Startup, scenario: Scenario, conditions: Conditions) -> Result<Sandbox> {
    let cache = startup.skua_cache.parent().unwrap();
    ensure!(!cache.is_symlink(), "Refusing linked profile cache");
    fs::create_dir_all(cache)?;
    let home = cache.join("mock-updates");
    ensure!(!home.is_symlink(), "Refusing linked mock update directory");
    fs::create_dir_all(&home)?;
    // Inputs identify packages by repository ID. Keep the fixture IDs and
    // saved inputs separate from the profile's real package installations.
    for name in ["packages", "skua", "trash", "Mira.app"] {
        let path = home.join(name);
        if path.try_exists()? || path.is_symlink() {
            fs::remove_dir_all(path)?;
        }
    }
    let hunt = startup.files.join("scripts/Farming/hunt.ts");
    if !home.join("inputs").try_exists()? && hunt.is_file() {
        seed_inputs(&home, &hunt)?;
    }
    Sandbox::new(home, scenario, conditions)
}

fn seed_inputs(home: &Path, hunt: &Path) -> Result<()> {
    script_inputs::seed(
        &home.join("inputs"),
        hunt,
        json!({"monster":"Frogzard", "kills":25}),
    )?;
    Ok(())
}

fn demo(startup: &Startup) -> Result<()> {
    let names = [
        "Ember", "Rowan", "Juniper", "Aster", "Quartz", "Finch", "Fern", "Orion", "Maple",
        "Kestrel", "Indigo", "Briar", "Jade", "Flint", "Clover", "Sage",
    ];
    let accounts: Vec<_> = names
        .iter()
        .map(|name| {
            json!({
                "username": name, "password": "", "server": "Twilly"
            })
        })
        .collect();
    let scripts = startup.files.join("scripts");
    let hunt = scripts.join("Farming/hunt.ts");
    data_file::write(&hunt, include_bytes!("../../examples/hunt.ts"))?;
    data_file::write(
        &scripts.join("inputs.ts"),
        include_bytes!("../../examples/inputs.ts"),
    )?;
    seed_inputs(&startup.files, &hunt)?;
    let setups: Vec<_> = ["Daily quests", "Boss farming", "Weekend group", "Reputation farming"]
        .iter().zip(names.chunks(4)).map(|(name, members)| json!({
            "id": uuid::Uuid::new_v4(), "name": name, "members": members, "queue": [{"script": hunt}]
        })).collect();
    data_file::write_json(
        &startup.data.join("accounts.json"),
        &json!({
            "version": 3, "accounts": accounts, "setups": setups
        }),
    )?;
    data_file::write_json(
        &startup.data.join("combat-profiles.json"),
        &json!({
            "version": 1, "profiles": {
                "Boss rotation": {"onCooldown":"wait", "steps":[{"skill":2},{"skill":1},{"skill":3}]},
                "Farming": {"onCooldown":"skip", "steps":[{"skill":1},{"skill":2}]}
            }
        }),
    )?;
    data_file::write_json(
        &startup.files.join("armies/Dailies.yaml"),
        &json!({
            "players": &names[..4], "room": "4217"
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_seed_preferences_once_and_reset_only_while_closed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let source = home.join("settings.json");
        let saved = Settings {
            font: Some("Menlo".into()),
            remote_access: true,
            tailscale: true,
            restart_scripts_at_launch: true,
            script_folders: vec![home.into()],
            ..Default::default()
        };
        saved.save(&source).unwrap();
        let open = |reset| {
            Options {
                reset,
                ..Default::default()
            }
            .open(home, Some(&source))
        };
        let (guard, startup) = open(false).unwrap();
        let path = startup.data.join("settings.json");
        let seeded = Settings::load(&path).unwrap();
        assert_eq!(seeded.font, saved.font);
        assert!(!seeded.remote_access && !seeded.tailscale && !seeded.restart_scripts_at_launch);
        assert!(seeded.script_folders.is_empty());
        Settings::default().save(&path).unwrap();
        assert!(open(true).is_err());
        let _inherited = guard.0.try_clone().unwrap();
        drop(guard);
        drop(open(false).unwrap());
        assert_eq!(Settings::load(&path).unwrap().font, None);
        drop(open(true).unwrap());
        assert_eq!(Settings::load(&path).unwrap(), seeded);
        assert_eq!(Settings::load(&source).unwrap(), saved);
    }

    #[test]
    fn clean_discards_changes_and_recovers_an_interrupted_reset() {
        let dir = tempfile::tempdir().unwrap();
        let options = Options {
            name: Some("clean".into()),
            ..Default::default()
        };
        let open = || options.open(dir.path(), None).unwrap();
        let (guard, startup) = open();
        let leftover = startup.data.join("leftover");
        File::create_new(&leftover).unwrap();
        drop(guard);
        drop(open());
        assert!(!leftover.exists());

        let root = startup.data.parent().unwrap();
        fs::rename(root.join(".mira-profile"), root.join(".mira-resetting")).unwrap();
        File::create_new(&leftover).unwrap();
        drop(open());
        assert!(!leftover.exists());
        assert!(startup.data.join("settings.json").is_file());
    }

    #[test]
    fn reset_rejects_paths_and_linked_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let profiles = dir.path().join(".mira/profiles");
        fs::create_dir_all(&profiles).unwrap();
        File::create_new(dir.path().join(".mira-profile")).unwrap();
        std::os::unix::fs::symlink(dir.path(), profiles.join("link")).unwrap();
        for name in ["../outside", "link", "/tmp", ""] {
            let options = Options {
                name: Some(name.into()),
                reset: true,
                ..Default::default()
            };
            assert!(options.open(dir.path(), None).is_err());
        }
    }

    #[test]
    fn replay_resets_only_the_mock_installations() {
        let dir = tempfile::tempdir().unwrap();
        let (_guard, startup) = Options::default().open(dir.path(), None).unwrap();
        let saved = startup.files.join("packages/Dailies/package.json");
        data_file::write(&saved, b"personal").unwrap();
        let open = || sandbox(&startup, Scenario::Both, Conditions::default()).unwrap();
        let home = open().home;
        let fixture = home.join("packages/Dailies/package.json");
        let original = fs::read(&fixture).unwrap();
        fs::write(&fixture, b"edited").unwrap();
        let inputs = home.join("inputs/saved.json");
        data_file::write(&inputs, b"saved").unwrap();
        drop(open());
        assert_eq!(fs::read(fixture).unwrap(), original);
        assert_eq!(fs::read(inputs).unwrap(), b"saved");
        assert_eq!(fs::read(saved).unwrap(), b"personal");
    }

    #[test]
    fn demo_opens_with_setups_but_no_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let options = Options {
            name: Some("demo".into()),
            ..Default::default()
        };
        let (_guard, startup) = options.open(dir.path(), None).unwrap();
        let accounts = crate::accounts::Accounts::open(startup.data.join("accounts.json")).unwrap();
        assert!(accounts.list().iter().all(|a| !a.has_credentials()));
        assert!(!accounts.setups().list().is_empty());
        for setup in accounts.setups().list() {
            assert!(
                setup
                    .members
                    .iter()
                    .all(|member| accounts.get(member).is_some())
            );
            assert!(setup.queue[0].script.is_file());
        }
        let bytes = fs::read(startup.data.join("combat-profiles.json")).unwrap();
        let (_, issues) = crate::domain::profiles::ProfileLibrary::parse(&bytes).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
    }
}
