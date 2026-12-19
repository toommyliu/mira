#[cfg(not(target_os = "macos"))]
compile_error!("Mira supports macOS only.");

mod accounts;
mod app;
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

fn main() -> anyhow::Result<()> {
    app::run()
}
