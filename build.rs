use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    for input in include_str!("scripts/asset-inputs").lines() {
        println!("cargo::rerun-if-changed={}", manifest.join(input).display());
    }
    println!("cargo::rerun-if-env-changed=MIRA_ASSET_CACHE");
    let Some(cache) = env::var_os("MIRA_ASSET_CACHE") else {
        return build(&manifest, &out);
    };
    let cache = PathBuf::from(cache);
    if !cache.exists() {
        build(&manifest, &cache);
    }
    for table in ["runtime_assets.rs", "script_types.rs", "web_assets.rs"] {
        fs::copy(cache.join(table), out.join(table)).unwrap();
    }
}

fn build(manifest: &Path, out: &Path) {
    for package in ["mira", "web"] {
        if !manifest
            .join("packages")
            .join(package)
            .join("node_modules")
            .exists()
        {
            panic!(
                "packages/{package} needs its JavaScript dependencies. Run `pnpm install`, then build again."
            );
        }
    }
    node(
        "build the script runtime",
        Command::new("node")
            .arg(manifest.join("scripts/build-runtime.ts"))
            .arg("--outdir")
            .arg(out.join("mira"))
            .arg("--table")
            .arg(out.join("runtime_assets.rs"))
            .arg("--types")
            .arg(out.join("types"))
            .arg("--types-table")
            .arg(out.join("script_types.rs")),
    );
    node(
        "build the web dashboard",
        Command::new("node")
            .arg(manifest.join("packages/web/build.ts"))
            .arg("--outdir")
            .arg(out.join("web"))
            .arg("--table")
            .arg(out.join("web_assets.rs")),
    );
}

fn node(what: &str, command: &mut Command) {
    let status = command
        .status()
        .unwrap_or_else(|error| panic!("couldn't run node to {what}: {error}"));
    if !status.success() {
        panic!("couldn't {what} ({status})");
    }
}
