mod logging;

use std::{iter, path::PathBuf, sync::Arc};

use gpui::{App, AppContext as _, Task};

use crate::{
    accounts::{
        self, AccountsStore, SetupsStore, account_settings::AccountSettingsStore,
        combat_profiles::CombatProfileStore,
    },
    army::Armies,
    data_file,
    packages::{self, PackageManager, dotnet::DotnetProgress, github::Account},
    remote::RemoteService,
    ruffle::net::DeviceId,
    schedules::{self, ScheduleDriver},
    script_inputs::{self, ScriptInputStore},
    scripting, settings,
    tabs::{registry::TabRegistry, script_catalog::ScriptCatalog},
    updates::{self, UpdateController},
    windows::{self, app_menu, migrations, quit, shortcuts},
    worker::AppIoRuntime,
};

struct AppPaths {
    data: PathBuf,
    files: PathBuf,
}

impl AppPaths {
    fn open() -> anyhow::Result<Self> {
        let data = dirs::data_dir()
            .ok_or_else(|| anyhow::anyhow!("No application data directory"))?
            .join("Mira");
        std::fs::create_dir_all(&data)?;
        let files = dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("No home directory"))?
            .join("Mira");
        Ok(Self { data, files })
    }
}

pub(crate) fn run() -> anyhow::Result<()> {
    let logging = logging::init();
    let paths = AppPaths::open()?;
    let device = DeviceId::load(&paths.data.join("device-id"))?;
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
            let folder = paths.data.clone();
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
                    settings::load(paths.data.join("settings.json"), settings_changed, cx);
                    quit::init(cx);
                    windows::bind_keys(cx);
                    migrations::start(
                        paths.data.join("script-inputs.json"),
                        paths.files.join("inputs"),
                        move |inputs, cx| AppServices::build(paths, device, inputs, cx).start(cx),
                        cx,
                    );
                });
            })
            .detach();
        });
    Ok(())
}

struct AppServices {
    paths: AppPaths,
    account_settings: AccountSettingsStore,
    profiles: CombatProfileStore,
    inputs: ScriptInputStore,
    packages: PackageManager,
    dotnet: Option<Arc<DotnetProgress>>,
    catalog: ScriptCatalog,
    accounts: AccountsStore,
    setups: SetupsStore,
    tabs: TabRegistry,
    schedules: ScheduleDriver,
    remote: RemoteService,
    updates: UpdateController,
}

impl AppServices {
    fn build(paths: AppPaths, device: DeviceId, inputs: ScriptInputStore, cx: &mut App) -> Self {
        let AppPaths { data, files } = &paths;
        let accounts = AccountsStore::open(data.join("accounts.json"));
        let setups = SetupsStore::open(data.join("setups.json"));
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
            let runtime =
                packages::dotnet::init(&resources, data.join("dotnet"), github, io.clone());
            scripting::init_skua_runner(
                runtime.clone(),
                skua,
                installed,
                dirs::cache_dir()
                    .unwrap_or_else(|| data.clone())
                    .join("Mira/skua"),
            );
            runtime
        });
        let catalog = ScriptCatalog::new(files.join("scripts"));
        let device = device.into_header();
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
        Self {
            paths,
            account_settings,
            profiles,
            inputs,
            packages,
            dotnet,
            catalog,
            accounts,
            setups,
            tabs,
            schedules,
            remote,
            updates,
        }
    }

    fn start(self, cx: &mut App) -> Task<bool> {
        let AppPaths { data, files } = self.paths;
        cx.set_global(self.account_settings);
        cx.set_global(self.profiles);
        script_inputs::install(self.inputs, cx);
        cx.set_global(self.catalog);
        accounts::install(self.accounts, self.setups, cx);
        windows::register_client(self.tabs, cx);
        scripting::init_files(files.join("data"));
        if let Some(runtime) = self.dotnet {
            let home = files.join("skua");
            cx.background_spawn(async move { runtime.startup(&home) })
                .detach();
        }
        let scripts = files.join("scripts");
        let types = data.join("types");
        let prepared = self.packages.start(cx);
        cx.subscribe(
            &packages::packages(cx),
            |_, _: &packages::PackagesChanged, cx| {
                ScriptCatalog::invalidate(cx);
                drop(ScriptCatalog::ensure_fresh(cx));
            },
        )
        .detach();
        link_scripts(scripts.clone(), types.clone(), files.join("packages"), cx);
        self.schedules
            .start(crate::fleet::commands::start_scheduled, cx);
        schedules::wake_on_system_changes(cx);
        self.remote.start(cx);
        self.updates.start(prepared, cx);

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
}

fn link_scripts(scripts: PathBuf, types: PathBuf, installed: PathBuf, cx: &mut App) {
    let (mapped, mapping) = (types.clone(), installed.clone());
    cx.observe(&packages::packages(cx), move |state, cx| {
        if state.read(cx).activity().is_none() {
            let (types, packages) = (mapped.clone(), mapping.clone());
            cx.background_spawn(async move {
                scripting::link_packages(&types, &packages);
            })
            .detach();
        }
    })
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
}
