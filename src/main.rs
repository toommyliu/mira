#[cfg(not(target_os = "macos"))]
compile_error!("Mira supports macOS only.");

mod accounts;
mod app;
mod army;
mod automation;
mod bridge;
mod data_file;
mod domain;
mod fleet;
#[allow(dead_code)]
mod headless;
mod ids;
mod native_alert;
mod net;
mod packages;
mod redact;
mod remote;
mod ruffle;
mod schedules;
mod script_inputs;
mod scripting;
mod session;
mod settings;
mod tabs;
#[cfg(test)]
mod test_support;
mod updates;
mod windows;
mod worker;

fn main() -> anyhow::Result<()> {
    app::run()
}
