mod logging;

use std::{iter, path::PathBuf, sync::Arc};

use anyhow::Context as _;
use gpui::{App, AppContext as _, Task};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlertStyle, NSApplication};
use reqwest::header::HeaderValue;

use crate::{
    accounts::{
        AccountsStore, account_settings::AccountSettingsStore, combat_profiles::CombatProfileStore,
    },
    army::Armies,
    data_file,
    packages::{self, PackageManager, github::Account},
    remote::RemoteService,
    ruffle::net::load_device_id,
    schedules::{self, ScheduleDriver},
    script_inputs::{self, ScriptInputStore},
    scripting, settings,
    tabs::{registry::TabRegistry, script_catalog::ScriptCatalog},
    updates::{self, UpdateController},
    windows::{self, app_menu, migrations, quit, shortcuts},
    worker::AppIoRuntime,
};

struct Startup {
    data: PathBuf,
    files: PathBuf,
    device: HeaderValue,
}

impl Startup {
    fn open() -> anyhow::Result<Self> {
        let data = dirs::data_dir()
            .ok_or_else(|| anyhow::anyhow!("No application data directory"))?
            .join("Mira");
        std::fs::create_dir_all(&data)
            .with_context(|| format!("couldn't create {}", data.display()))?;
        let files = dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("No home directory"))?
            .join("Mira");
        let device = load_device_id(&data.join("device-id"))?;
        Ok(Self {
            data,
            files,
            device,
        })
    }
}

fn startup_error(error: &anyhow::Error) {
    tracing::error!(error = %format_args!("{error:#}"), "Mira couldn’t start");
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    NSApplication::sharedApplication(main);
    let detail = if error.is::<std::io::Error>() {
        "Check the free space on your Mac and your access to the Mira folder in Application Support. Then try again.".to_owned()
    } else {
        error.to_string()
    };
    crate::native_alert::alert(
        main,
        NSAlertStyle::Critical,
        "Mira couldn’t start",
        Some(&detail),
        &["Quit"],
    );
}

pub(crate) fn run() -> anyhow::Result<()> {
    let logging = logging::init();
    let startup = Startup::open().inspect_err(startup_error)?;
    let app = mira_platform::application();
    app.on_reopen(migrations::reopen);
    app.with_quit_mode(gpui::QuitMode::Explicit)
        .with_assets(mira_ui::Assets)
        .run(move |cx| {
            // AppKit termination does not unwind main's stack.
            TabRegistry::on_quit(cx, move || {
                scripting::drain_compiler();
                drop(logging);
            });
            let folder = startup.data.clone();
            cx.background_spawn(async move { data_file::sweep(&folder) })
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
                    migrations::start(
                        startup.data.join("script-inputs.json"),
                        startup.files.join("inputs"),
                        move |inputs, cx| start(startup, inputs, cx),
                        cx,
                    );
                });
            })
            .detach();
        });
    Ok(())
}

fn start(startup: Startup, inputs: ScriptInputStore, cx: &mut App) -> Task<bool> {
    let Startup {
        data,
        files,
        device,
    } = startup;
    let accounts = AccountsStore::open(data.join("accounts.json"));
    let account_settings = AccountSettingsStore::open(data.join("characters"));
    let profiles = CombatProfileStore::open(data.join("combat-profiles.json"));

    let io = Arc::new(AppIoRuntime::default());
    let github = Account::new(data.join("github-token"));
    let skua = files.join("skua");
    let installed = files.join("packages");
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
        scripting::init_skua_runner(
            runtime.clone(),
            skua,
            installed,
            dirs::cache_dir().map_or_else(|| data.join("skua"), |cache| cache.join("Mira/skua")),
        );
        runtime
    });
    let catalog = ScriptCatalog::new(files.join("scripts"));
    cx.set_global(crate::fleet::servers::ServerDirectory::new(
        io.clone(),
        device.clone(),
    ));
    let tabs = TabRegistry::new(
        data.clone(),
        device,
        Armies::new(files.join("armies")),
        io.clone(),
        cx,
    );
    let schedules = ScheduleDriver::open(data.join("schedules.json"), chrono::Utc::now);
    let remote = RemoteService::new(data.clone(), io.clone());
    let updates = UpdateController::new(io);

    cx.set_global(account_settings);
    cx.set_global(profiles);
    script_inputs::install(inputs, cx);
    cx.set_global(catalog);
    accounts.install(cx);
    windows::register_client(tabs, cx);
    scripting::init_files(files.join("data"));
    if let Some(runtime) = dotnet {
        let home = files.join("skua");
        cx.background_spawn(async move { runtime.startup(&home) })
            .detach();
    }
    let scripts = files.join("scripts");
    let types = data.join("types");
    let prepared = packages.start(cx);
    link_scripts(scripts.clone(), types.clone(), files.join("packages"), cx);
    schedules.start(crate::fleet::commands::start_scheduled, cx);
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
    windows::open_initial_window(cx)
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
    fn a_startup_error_reaches_the_log_file() {
        use std::{env, fs, process};

        const CHILD: &str = "MIRA_TEST_STARTUP_HOME";
        if let Some(home) = env::var_os(CHILD) {
            assert_eq!(dirs::home_dir().unwrap().as_os_str(), home);
            assert!(dirs::data_dir().unwrap().starts_with(&home));
            super::run().unwrap_err();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let data = home.join("Library/Application Support/Mira");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("device-id"), "").unwrap();
        let launch = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg(std::thread::current().name().unwrap())
            .env("HOME", home)
            .env(CHILD, home)
            .output()
            .unwrap();
        assert!(launch.status.success());
        let log = fs::read_to_string(home.join("Library/Logs/Mira/mira.log")).unwrap();
        assert!(log.contains("Invalid device ID"), "{log}");
    }
}
