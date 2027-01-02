use std::{
    fs::{self, File},
    os::unix::fs::OpenOptionsExt as _,
    path::Path,
};

use anyhow::{Context as _, Result, bail, ensure};

use super::Startup;
use crate::{data_file, settings::Settings};

const HELP: &str = "\
cargo run -- [--profile NAME] [--no-seed] [--reset]

  --profile NAME   Use a persistent profile in this worktree (default: default).
                   clean starts empty and is discarded on exit.
  --no-seed        Skip copying appearance and shortcuts on first use.
  --reset          Delete the selected profile and recreate it.";

#[derive(Default)]
struct Options {
    name: Option<String>,
    reset: bool,
    no_seed: bool,
}

pub(super) struct Profile {
    _lock: Option<File>,
    _temporary: Option<tempfile::TempDir>,
}

pub(super) fn open() -> Result<Option<(Profile, Startup)>> {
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
    fn open(&self, worktree: &Path, source: Option<&Path>) -> Result<(Profile, Startup)> {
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

        let temporary = (name == "clean").then(tempfile::tempdir).transpose()?;
        let root = temporary
            .as_ref()
            .map_or_else(|| profiles.join(name), |dir| dir.path().to_owned());
        ensure!(
            !root.is_symlink(),
            "Refusing linked profile {}",
            root.display()
        );
        let lock = if temporary.is_none() {
            let lock = File::options()
                .write(true)
                .create(true)
                .truncate(false)
                .custom_flags(libc::O_NOFOLLOW)
                .open(root.with_extension("lock"))?;
            lock.try_lock()
                .with_context(|| format!("Profile {name} is in use"))?;
            Some(lock)
        } else {
            None
        };
        let profile = Profile {
            _lock: lock,
            _temporary: temporary,
        };
        let startup = Startup {
            data: root.join("data"),
            files: root.join("files"),
            skua_cache: root.join("cache/skua"),
        };
        let marker = root.join(".mira-profile");
        if root.try_exists()? && name != "clean" {
            ensure!(
                marker.is_file(),
                "Unrecognized profile directory {}",
                root.display()
            );
            if !self.reset {
                return Ok((profile, startup));
            }
            fs::remove_dir_all(&root)?;
        }

        fs::create_dir_all(&root)?;
        File::create_new(marker)?;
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
        data_file::write_json(&startup.data.join("settings.json"), &settings)?;
        Ok((profile, startup))
    }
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
    fn reset_rejects_paths_and_linked_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let profiles = dir.path().join(".mira/profiles");
        fs::create_dir_all(&profiles).unwrap();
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
}
