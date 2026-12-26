use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn package_dir(name: &str) -> PathBuf {
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    let target = env::var("TARGET").unwrap();
    let metadata = Command::new(env::var_os("CARGO").unwrap())
        .args([
            "metadata",
            "--format-version=1",
            "--manifest-path=../../Cargo.toml",
            "--locked",
            "--filter-platform",
            &target,
        ])
        .output()
        .unwrap();
    assert!(
        metadata.status.success(),
        "{}",
        String::from_utf8_lossy(&metadata.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&metadata.stdout).unwrap();
    let package = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap();
    Path::new(package["manifest_path"].as_str().unwrap())
        .parent()
        .unwrap()
        .to_owned()
}

pub fn apply_patch(out: &Path, file: &str) {
    println!("cargo:rerun-if-changed={file}");
    let patch = fs::canonicalize(file).unwrap();
    assert!(
        Command::new("patch")
            .current_dir(out)
            .args(["-s", "-f", "-F0", "-p0", "-i"])
            .arg(patch)
            .status()
            .unwrap()
            .success(),
        "upstream source no longer matches {file}"
    );
}
