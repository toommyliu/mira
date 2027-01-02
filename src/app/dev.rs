use std::{
    fs::{self, File},
    os::unix::fs::OpenOptionsExt as _,
    path::Path,
};

use anyhow::{Context as _, Result, bail, ensure};
use serde_json::json;

use super::Startup;
use crate::{
    data_file, script_inputs,
    settings::{Settings, Start},
};

const HELP: &str = "\
cargo run -- [--profile NAME] [--no-seed] [--reset]

  --profile NAME   Use a persistent profile in this worktree (default: default).
                   demo starts with sample accounts and scripts.
                   clean starts empty on every launch.
  --no-seed        Skip copying appearance and shortcuts on first use.
  --reset          Delete the selected profile and recreate it.";

#[derive(Default)]
struct Options {
    name: Option<String>,
    reset: bool,
    no_seed: bool,
}

pub(super) fn open() -> Result<Option<(File, Startup)>> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--profile" if options.name.is_none() => {
                options.name = Some(args.next().context("Missing profile name")?)
            }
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
    options
        .open(Path::new(env!("CARGO_MANIFEST_DIR")), settings.as_deref())
        .map(Some)
}

impl Options {
    fn open(&self, worktree: &Path, source: Option<&Path>) -> Result<(File, Startup)> {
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
        let startup = Startup {
            data: root.join("data"),
            files: root.join("files"),
            skua_cache: root.join("cache/skua"),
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
    script_inputs::seed(
        &startup.files.join("inputs"),
        &hunt,
        json!({"monster":"Frogzard", "kills":25}),
    )?;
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
