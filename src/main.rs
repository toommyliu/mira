#[cfg(not(target_os = "macos"))]
compile_error!("Mira supports macOS only.");

mod accounts;
mod app_menu;
mod army;
mod automation;
mod bridge;
mod clock;
mod combat_profiles;
mod data_file;
mod domain;
mod file_panel;
mod ids;
mod logging;
mod migrations;
mod net;
mod packages;
mod quit;
mod remote;
mod roster;
mod ruffle;
mod ruffle_view;
mod schedules;
mod script_inputs;
mod scripting;
mod settings;
mod shared_objects;
mod shortcuts;
mod single_window;
mod tabs;
#[cfg(test)]
mod test_support;
mod updates;
mod worker;

use std::{iter, path::PathBuf};

use gpui::AppContext as _;
use tabs::registry::TabRegistry;

fn main() -> anyhow::Result<()> {
    let logging = logging::init();
    let data = dirs::data_dir()
        .ok_or_else(|| anyhow::anyhow!("No application data directory"))?
        .join("Mira");
    std::fs::create_dir_all(&data)?;
    let device = net::device_id(&data.join("device-id"))?;
    let files = dirs::home_dir()
        .ok_or_else(|| anyhow::anyhow!("No home directory"))?
        .join("Mira");
    let armies = army::Armies::new(files.join("armies"));
    let scripts = files.join("scripts");
    let types = data.join("types");
    let installed_packages = files.join("packages");
    let app = mira_platform::application();
    app.on_reopen(migrations::reopen);
    app.with_quit_mode(gpui::QuitMode::Explicit)
        .with_assets(mira_ui::Assets)
        .run(move |cx| {
            // AppKit termination does not unwind main's stack.
            TabRegistry::on_quit(cx, move || drop(logging));
            let folder = data.clone();
            cx.background_spawn(async move { data_file::sweep(&folder) })
                .detach();
            mira_ui::init(cx);
            app_menu::init(cx);
            cx.spawn(async move |cx| {
                if updates::offer_move(cx) {
                    cx.update(|cx| cx.quit());
                    return;
                }
                let legacy = data.join("script-inputs.json");
                let inputs = files.join("inputs");
                cx.update(|cx| {
                    settings::load(data.join("settings.json"), settings_changed, cx);
                    quit::init(cx);
                    ruffle_view::bind_keys(cx);
                });
                let launch = move |cx: &mut gpui::App| {
                    ruffle_view::settings::bind_actions(cx);
                    updates::init(cx);
                    ruffle_view::bind_profile_keys(cx);
                    shortcuts::apply(cx);
                    cx.on_keyboard_layout_change(keyboard_layout_changed).detach();
                    accounts::account_settings::init(data.join("characters"), cx);
                    combat_profiles::init(data.join("combat-profiles.json"), cx);
                    packages::init(
                        installed_packages.clone(),
                        files.join("skua"),
                        data.join("github-token"),
                        script_inputs::PACKAGE_HOOKS,
                        cx,
                    );
                    scripting::init_files(files.join("data"));
                    if let Some(resources) = packages::resources() {
                        let runtime = packages::dotnet::init(
                            &resources,
                            data.join("dotnet"),
                            packages::packages(cx).read(cx).github(),
                        );
                        let home = files.join("skua");
                        scripting::init_skua_runner(
                            runtime.clone(),
                            home.clone(),
                            installed_packages.clone(),
                            dirs::cache_dir().unwrap_or_else(|| data.clone()).join("Mira/skua"),
                        );
                        cx.background_spawn(async move { runtime.startup(&home) }).detach();
                    }
                    let (mapped, mapping) = (types.clone(), installed_packages.clone());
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
                    let prepared = packages::start(cx);
                    updates::start(prepared, cx);
                    let installed = types.clone();
                    let folders: Vec<_> = iter::once(scripts.clone())
                        .chain(settings::script_folders(cx).iter().cloned())
                        .collect();
                    cx.background_spawn(async move {
                        if let Err(error) = scripting::install_types(&installed) {
                            tracing::warn!(%error, path = %installed.display(), "couldn't install the script types");
                        }
                        scripting::link_types(folders.iter().map(PathBuf::as_path), &installed);
                        scripting::link_packages(&installed, &installed_packages);
                    })
                    .detach();
                    app_menu::set_menus(cx);
                    let accounts = data.join("accounts.json");
                    let saved_schedules = data.join("schedules.json");
                    ruffle_view::init_client(data.clone(), accounts.clone(), device.clone(), armies, cx);
                    remote::init(data, scripts.clone(), accounts.clone(), cx);
                    schedules::init(saved_schedules, accounts.clone(), chrono::Utc::now, cx);
                    schedules::wake_on_system_changes(cx);
                    ruffle_view::init_tools(scripts, types, cx);
                    cx.on_action(|_: &ruffle_view::OpenClient, cx| {
                        cx.defer(ruffle_view::show_client);
                    });
                    cx.on_action(|_: &ruffle_view::OpenCombatProfiles, cx| {
                        cx.defer(|cx| ruffle_view::open_combat_profiles(None, cx));
                    });
                    cx.on_action(move |_: &ruffle_view::OpenManager, cx| {
                        let (accounts, device) = (accounts.clone(), device.clone());
                        cx.defer(move |cx| {
                            ruffle_view::open_manager(accounts, device, cx).detach();
                        });
                    });
                    cx.activate(true);
                    ruffle_view::open_initial_window(cx)
                };
                cx.update(|cx| migrations::start(legacy, inputs, launch, cx));
            })
            .detach();
        });
    Ok(())
}

fn settings_changed(impact: settings::ChangeImpact, cx: &mut gpui::App) {
    if impact.shortcuts {
        shortcuts::apply(cx);
    }
    if impact.menus {
        app_menu::set_menus(cx);
    }
    if impact.clients {
        ruffle_view::refresh_clients(cx);
    }
    if impact.settings_window {
        ruffle_view::settings::notify(cx);
    }
}

fn keyboard_layout_changed(cx: &mut gpui::App) {
    shortcuts::apply(cx);
    app_menu::set_menus(cx);
    cx.refresh_windows();
}
