use std::{env, fs, path::PathBuf, process::Command};

#[path = "../upstream.rs"]
mod upstream;

// Compile the same pinned GPUI sources as the platform crates, with the
// patches applied only to a private copy in Cargo's build dir.
fn main() {
    let src = upstream::package_dir("gpui_util")
        .parent()
        .unwrap()
        .join("gpui/src");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("src");
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rustc-check-cfg=cfg(gles)");
    println!("cargo:rustc-check-cfg=cfg(gpui_hot_reload)");
    println!("cargo:rustc-check-cfg=cfg(gpui_leak_detection)");
    println!("cargo:rerun-if-env-changed=GPUI_LEAK_DETECTION");
    if env::var_os("CARGO_FEATURE_LEAK_DETECTION").is_some()
        || env::var_os("GPUI_LEAK_DETECTION").is_some_and(|v| !v.is_empty())
    {
        println!("cargo:rustc-cfg=gpui_leak_detection");
    }
    fs::create_dir_all(&out).unwrap();
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(src.join("."))
            .arg(&out)
            .status()
            .unwrap()
            .success()
    );
    let root = fs::read_to_string(src.join("gpui.rs")).unwrap();
    let root = root
        .lines()
        .skip_while(|line| line.starts_with("#!"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(out.join("gpui.rs"), root).unwrap();
    upstream::apply_patch(&out, "accessibility.patch");
    upstream::apply_patch(&out, "cached-views.patch");
    upstream::apply_patch(&out, "group-active.patch");
}
