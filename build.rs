use std::process::Command;

fn main() {
    for inputs in [
        include_str!("scripts/asset-inputs/shared"),
        include_str!("scripts/asset-inputs/runtime"),
        include_str!("scripts/asset-inputs/web"),
    ] {
        for input in inputs.lines() {
            println!("cargo::rerun-if-changed={input}");
        }
    }
    println!("cargo::rerun-if-env-changed=MIRA_ASSET_CACHE");
    let status = Command::new("node")
        .args(["scripts/build-assets.ts", "build"])
        .status()
        .expect("couldn't run node to build the embedded assets");
    assert!(
        status.success(),
        "couldn't build the embedded assets ({status})"
    );
}
