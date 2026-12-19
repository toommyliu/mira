#[cfg(not(target_os = "macos"))]
compile_error!("Mira supports macOS only.");

mod accounts;
mod app;
mod army;
mod automation;
mod bridge;
mod combat_profiles;
mod data_file;
mod domain;
mod ids;
mod net;
mod packages;
mod remote;
mod roster;
mod ruffle;
mod schedules;
mod script_inputs;
mod scripting;
mod settings;
mod shared_objects;
mod tabs;
#[cfg(test)]
mod test_support;
mod updates;
mod windows;
mod worker;

fn main() -> anyhow::Result<()> {
    app::run()
}
