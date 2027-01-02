#[cfg(debug_assertions)]
mod dev;
mod logging;
mod restart;
mod startup;

use std::{
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{App, AppContext as _, Task};

use self::restart::Restart;
use crate::{
    accounts::{account_settings::AccountSettingsStore, combat_profiles::CombatProfileStore},
    army::Armies,
    data_file,
    packages::{self, PackageManager, github::Account},
    remote::RemoteService,
    schedules, script_inputs, scripting, settings,
    tabs::{registry::TabRegistry, script_catalog::ScriptCatalog},
    updates::{self, UpdateController},
    windows::{self, app_menu, quit, shortcuts},
    worker::AppIoRuntime,
};

struct Startup {
    data: PathBuf,
    files: PathBuf,
    skua_cache: PathBuf,
    #[cfg(debug_assertions)]
    sandbox: Option<updates::mock::Sandbox>,
}

#[cfg(any(test, not(debug_assertions)))]
#[derive(Debug, thiserror::Error)]
enum StartupError {
    #[error("no application data directory")]
    DataDirMissing,
    #[error("couldn't create the data folder")]
    DataDirUncreated(#[source] std::io::Error),
    #[error("no home directory")]
    HomeDirMissing,
}

impl Startup {
    fn package_home(&self) -> &Path {
        #[cfg(debug_assertions)]
        if let Some(sandbox) = &self.sandbox {
            return &sandbox.home;
        }
        &self.files
    }
}

#[cfg(any(test, not(debug_assertions)))]
impl Startup {
    fn open() -> Result<Self, StartupError> {
        let data = dirs::data_dir()
            .ok_or(StartupError::DataDirMissing)?
            .join("Mira");
        std::fs::create_dir_all(&data).map_err(|error| {
            tracing::error!(%error, path = %data.display(), "couldn't create the data folder");
            StartupError::DataDirUncreated(error)
        })?;
        let files = dirs::home_dir()
            .ok_or(StartupError::HomeDirMissing)?
            .join("Mira");
        let skua_cache =
            dirs::cache_dir().map_or_else(|| data.join("skua"), |cache| cache.join("Mira/skua"));
        Ok(Self {
            data,
            files,
            skua_cache,
            #[cfg(debug_assertions)]
            sandbox: None,
        })
    }
}

fn sweep_app_data(data: &Path) {
    let id = data.join("device-id");
    if id.symlink_metadata().is_ok_and(|entry| entry.is_file()) {
        let _ = std::fs::remove_file(id);
    }
    data_file::sweep(data);
}

#[cfg(any(test, not(debug_assertions)))]
fn startup_error(error: &StartupError) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlertStyle, NSApplication};

    tracing::error!(?error, "Mira couldn’t start");
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    NSApplication::sharedApplication(main);
    let detail = match error {
        StartupError::DataDirMissing => {
            "Mira couldn't find your macOS Application Support folder. Check your macOS user account permissions and try opening Mira again."
        }
        StartupError::DataDirUncreated(_) => {
            "Mira couldn't create its data folder in Application Support. Check free disk space and folder permissions, then try again."
        }
        StartupError::HomeDirMissing => {
            "Mira couldn't find your macOS home folder. Check your macOS user account settings and try opening Mira again."
        }
    };
    crate::native_alert::alert(
        main,
        NSAlertStyle::Critical,
        "Mira couldn't start",
        Some(detail),
        &["Quit"],
    );
}

#[cfg(any(test, not(debug_assertions)))]
fn installed() -> anyhow::Result<(logging::Logging, Startup)> {
    let logging = logging::init(None);
    Ok((logging, Startup::open().inspect_err(startup_error)?))
}

pub(crate) fn run() -> anyhow::Result<()> {
    #[cfg(not(debug_assertions))]
    let (logging, startup) = installed()?;
    #[cfg(debug_assertions)]
    let Some((profile_lock, startup)) = dev::open()? else {
        return Ok(());
    };
    #[cfg(debug_assertions)]
    let logging = logging::init(Some(startup.data.join("logs")));
    let app = mira_platform::application();
    app.on_reopen(startup::reopen);
    app.with_quit_mode(gpui::QuitMode::Explicit)
        .with_assets(mira_ui::Assets)
        .run(move |cx| {
            // AppKit termination does not unwind main's stack.
            TabRegistry::on_quit(cx, move || {
                scripting::drain_compiler();
                drop(logging);
                #[cfg(debug_assertions)]
                drop(profile_lock);
            });
            let folder = startup.data.clone();
            cx.background_spawn(async move { sweep_app_data(&folder) })
                .detach();
            mira_ui::init(cx);
            app_menu::init(cx);
            cx.spawn(async move |cx| {
                if updates::offer_move(cx) {
                    cx.update(|cx| cx.quit());
                    return;
                }
                cx.update(|cx| {
                    settings::load(startup.data.join("settings.json"), settings_changed, cx);
                    quit::init(cx);
                    windows::bind_keys(cx);
                    startup::start(
                        startup.data.clone(),
                        startup.package_home().join("inputs"),
                        move |schedules, cx| start(startup, schedules, cx),
                        cx,
                    );
                });
            })
            .detach();
        });
    Ok(())
}

fn start(startup: Startup, schedules: schedules::ScheduleDriver, cx: &mut App) -> Task<bool> {
    let skua = startup.package_home().join("skua");
    let installed = startup.package_home().join("packages");
    let Startup {
        data,
        files,
        skua_cache,
        #[cfg(debug_assertions)]
        sandbox,
    } = startup;
    let account_settings = AccountSettingsStore::open(data.join("characters"));
    let profiles = CombatProfileStore::open(data.join("combat-profiles.json"));

    let io = Arc::new(AppIoRuntime::default());
    let github = Account::new(data.join("github-token"));
    #[cfg(debug_assertions)]
    let github = if let Some(sandbox) = sandbox {
        let github = sandbox.github();
        cx.set_global(sandbox);
        github
    } else {
        github
    };
    let packages = PackageManager::new(
        installed.clone(),
        skua.clone(),
        github.clone(),
        script_inputs::PACKAGE_HOOKS,
        io.clone(),
        cx,
    );
    let dotnet = packages::resources().map(|resources| {
        let runtime = packages::dotnet::init(&resources, data.join("dotnet"), github, io.clone());
        scripting::init_skua_runner(runtime.clone(), skua.clone(), installed.clone(), skua_cache);
        runtime
    });
    let catalog = ScriptCatalog::new(files.join("scripts"));
    cx.set_global(crate::fleet::servers::ServerDirectory::new(io.clone()));
    let tabs = TabRegistry::new(
        data.clone(),
        Armies::new(files.join("armies")),
        io.clone(),
        cx,
    );
    let remote = RemoteService::new(data.clone(), io.clone());
    let updates = UpdateController::new(io, cx);

    account_settings.install(cx);
    cx.set_global(profiles);
    cx.set_global(catalog);
    windows::register_client(tabs, cx);
    scripting::init_files(files.join("data"));
    if let Some(runtime) = dotnet {
        cx.background_spawn(async move { runtime.startup(&skua) })
            .detach();
    }
    let scripts = files.join("scripts");
    let types = data.join("types");
    let prepared = packages.start(cx);
    link_scripts(scripts.clone(), types.clone(), installed, cx);
    let restart = Restart::prepare(&data, schedules, cx);
    schedules::wake_on_system_changes(cx);
    remote.start(cx);
    updates.start(prepared, cx);

    windows::settings::bind_actions(cx);
    windows::bind_profile_keys(cx);
    shortcuts::apply(cx);
    cx.on_keyboard_layout_change(keyboard_layout_changed)
        .detach();
    app_menu::set_menus(cx);
    windows::init_tools(scripts, types, cx);
    cx.on_action(|_: &windows::OpenClient, cx| {
        cx.defer(windows::show_client);
    });
    cx.on_action(|_: &windows::OpenCombatProfiles, cx| {
        cx.defer(|cx| windows::open_combat_profiles(None, cx));
    });
    cx.on_action(|_: &windows::OpenManager, cx| {
        cx.defer(|cx| {
            windows::open_manager(cx).detach();
        });
    });
    cx.activate(true);
    restart.open(cx)
}

fn link_scripts(scripts: PathBuf, types: PathBuf, installed: PathBuf, cx: &mut App) {
    let (mapped, mapping) = (types.clone(), installed.clone());
    cx.subscribe(
        &packages::packages(cx),
        move |_, _: &packages::PackagesChanged, cx| {
            ScriptCatalog::invalidate(cx);
            drop(ScriptCatalog::ensure_fresh(cx));
            let (types, packages) = (mapped.clone(), mapping.clone());
            cx.background_spawn(async move {
                scripting::link_packages(&types, &packages);
            })
            .detach();
        },
    )
    .detach();
    let folders: Vec<_> = iter::once(scripts)
        .chain(settings::script_folders(cx).iter().cloned())
        .collect();
    cx.background_spawn(async move {
        if let Err(error) = scripting::install_types(&types) {
            tracing::warn!(%error, path = %types.display(), "couldn't install the script types");
        }
        scripting::link_types(folders.iter().map(PathBuf::as_path), &types);
        scripting::link_packages(&types, &installed);
    })
    .detach();
}

fn settings_changed(impact: settings::ChangeImpact, cx: &mut App) {
    windows::settings::apply_changes(impact, cx);
    if impact.appearance || impact.shortcuts {
        app_menu::set_menus(cx);
    }
}

fn keyboard_layout_changed(cx: &mut App) {
    shortcuts::apply(cx);
    app_menu::set_menus(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use crate::{settings, windows::shortcuts};

    #[gpui::test]
    fn settings_and_keyboard_layout_changes_rebuild_the_right_bindings_and_menus(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            settings::{Overrides, Shortcut, theme::Appearance},
            windows::OpenBank,
        };
        let dir = crate::test_support::scratch("menu-changes");
        cx.update(|cx| {
            settings::load(dir.join("settings.json"), super::settings_changed, cx);
            let has_menus = |cx: &gpui::App| cx.get_menus().is_some_and(|menus| !menus.is_empty());
            let bank = |cx: &gpui::App| shortcuts::keys_for(&OpenBank, cx);
            settings::set_confirm_close(false, cx);
            settings::set_pointer_cursors(true, cx);
            assert!(!has_menus(cx));
            assert_eq!(bank(cx), None);
            settings::set_appearance(Appearance::Dark, cx);
            assert!(has_menus(cx));
            assert_eq!(bank(cx), None);
            cx.set_menus([]);
            settings::set_shortcuts(
                Overrides::from([(Shortcut::Bank, Some("cmd-k".into()))]),
                cx,
            );
            assert!(has_menus(cx));
            assert_eq!(bank(cx).as_deref(), Some("⌘K"));
            cx.set_menus([]);
            cx.key_bindings().borrow_mut().clear();
            super::keyboard_layout_changed(cx);
            assert!(has_menus(cx));
            assert_eq!(bank(cx).as_deref(), Some("⌘K"));
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn app_cleanup_removes_only_the_old_device_id_file() {
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let id = dir.path().join("device-id");
        let nested = dir.path().join("data/device-id");
        fs::create_dir(dir.path().join("data")).unwrap();
        fs::write(&nested, "keep").unwrap();
        fs::write(&id, "0123456789abcdef0123456789abcdef\n").unwrap();

        super::sweep_app_data(dir.path());
        assert!(!id.exists());
        assert_eq!(fs::read(&nested).unwrap(), b"keep");

        std::os::unix::fs::symlink(&nested, &id).unwrap();
        super::sweep_app_data(dir.path());
        assert_eq!(fs::read_link(id).unwrap(), nested);
    }

    #[test]
    fn a_startup_error_reaches_the_log_file() {
        use std::{env, fs, process};

        const CHILD: &str = "MIRA_TEST_STARTUP_HOME";
        if let Some(home) = env::var_os(CHILD) {
            assert_eq!(dirs::home_dir().unwrap().as_os_str(), home);
            assert!(dirs::data_dir().unwrap().starts_with(&home));
            assert!(super::installed().is_err());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let data = home.join("Library/Application Support/Mira");
        fs::create_dir_all(data.parent().unwrap()).unwrap();
        fs::write(&data, "").unwrap();
        let launch = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg(std::thread::current().name().unwrap())
            .env("HOME", home)
            .env(CHILD, home)
            .output()
            .unwrap();
        assert!(launch.status.success());
        let log = fs::read_to_string(home.join("Library/Logs/Mira/mira.log")).unwrap();
        assert!(log.contains("couldn't create"), "{log}");
    }
}
