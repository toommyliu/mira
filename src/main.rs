#[cfg(not(target_os = "macos"))]
compile_error!("Mira supports macOS only.");

mod accounts;
mod app_menu;
mod army;
mod automation;
mod beep;
mod bridge;
mod characters;
mod clock;
mod combat_profiles;
mod core_bots;
mod data_file;
mod domain;
mod file_panel;
mod jitter;
mod logging;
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
mod setups;
mod shared_objects;
mod shortcuts;
mod single_window;
#[cfg(any(test, feature = "storyboard"))]
mod storyboard;
mod updates;
mod worker;

use std::{iter, path::PathBuf};

use gpui::AppContext as _;

fn data_dir() -> anyhow::Result<PathBuf> {
    Ok(dirs::data_dir()
        .ok_or_else(|| anyhow::anyhow!("No application data directory"))?
        .join("Mira"))
}

fn files_dir() -> anyhow::Result<PathBuf> {
    Ok(dirs::home_dir()
        .ok_or_else(|| anyhow::anyhow!("No home directory"))?
        .join("Mira"))
}

#[cfg_attr(feature = "storyboard", allow(unreachable_code))]
fn main() -> anyhow::Result<()> {
    #[cfg(feature = "storyboard")]
    return storyboard::run();
    let session = updates::preview::session()?;
    let preview = session.is_some();
    let logging = logging::init(session.as_deref());
    let (data, files) = match &session {
        Some(root) => (root.join("profile"), root.join("files")),
        None => (data_dir()?, files_dir()?),
    };
    std::fs::create_dir_all(&data)?;
    let device = net::device_id(&data.join("device-id"))?;
    let armies = army::Armies::new(files.join("armies"));
    let scripts = files.join("scripts");
    let types = data.join("types");
    let installed_packages = files.join("packages");
    let app = mira_platform::application();
    let links = updates::preview::listen(&app);
    app.on_reopen(|cx| ruffle_view::open_launch_window(cx).detach());
    app.with_quit_mode(gpui::QuitMode::Explicit)
        .with_assets(mira_ui::Assets)
        .run(move |cx| {
            // AppKit termination does not unwind main's stack.
            worker::on_quit(cx, move || {
                drop(logging);
                if let Some(dir) = session {
                    updates::preview::cleanup(&dir);
                }
            });
            let folder = data.clone();
            cx.background_spawn(async move { data_file::sweep(&folder) })
                .detach();
            mira_ui::init(cx);
            app_menu::init(cx);
            quit::init(cx);
            updates::init(cx);
            cx.spawn(async move |cx| {
                if !preview && updates::offer_move(cx) {
                    cx.update(|cx| cx.quit());
                    return;
                }
                let legacy = data.join("script-inputs.json");
                let inputs = files.join("inputs");
                let store = cx.background_spawn(async move { script_inputs::Store::open(legacy, inputs) }).await;
                cx.update(move |cx| {
                    ruffle_view::bind_keys(cx);
                    ruffle_view::bind_profile_keys(cx);
                    settings::init(data.join("settings.json"), settings_changed, cx);
                    shortcuts::apply(cx);
                    cx.on_keyboard_layout_change(settings_changed).detach();
                    characters::init(data.join("characters"), cx);
                    combat_profiles::init(data.join("combat-profiles.json"), cx);
                    script_inputs::install(store, cx);
                    packages::init(
                        installed_packages.clone(),
                        files.join("skua"),
                        data.join("github-token"),
                        cx,
                    );
                    scripting::init_files(files.join("data"));
                    let skua_cache = if preview {
                        data.join("skua-cache")
                    } else {
                        dirs::cache_dir().unwrap_or_else(|| data.clone()).join("Mira/skua")
                    };
                    scripting::init_skua_runner(
                        packages::resources(),
                        files.join("skua"),
                        installed_packages.clone(),
                        skua_cache,
                    );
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
                    packages::start(cx);
                    updates::preview::init(links, cx);
                    if !preview {
                        updates::start(cx);
                    }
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
                    remote::init(data.clone(), scripts.clone(), accounts.clone(), cx);
                    let saved_schedules = data.join("schedules.json");
                    ruffle_view::init_client(data, accounts.clone(), device.clone(), armies, cx);
                    schedules::init(saved_schedules, accounts.clone(), chrono::Utc::now, cx);
                    schedules::wake_on_system_changes(cx);
                    let launched = ruffle_view::open_launch_window(cx);
                    cx.spawn(async move |cx| {
                        if !launched.await {
                            cx.update(|cx| cx.quit());
                        }
                    })
                    .detach();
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
                });
            })
            .detach();
        });
    Ok(())
}

fn settings_changed(cx: &mut gpui::App) {
    shortcuts::apply(cx);
    app_menu::set_menus(cx);
}
