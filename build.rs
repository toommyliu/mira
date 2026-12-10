use std::{env, path::PathBuf, process::Command};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    for input in [
        "scripts/build-runtime.ts",
        "packages/mira/src",
        "packages/mira/globals.d.ts",
        "packages/mira/package.json",
        "packages/mira/tsconfig.json",
        "packages/web/build.ts",
        "packages/web/index.html",
        "packages/web/src",
        "packages/web/package.json",
        "packages/web/vite.config.ts",
        "packages/docs/src/styles/theme.css",
        "pnpm-lock.yaml",
    ] {
        println!("cargo::rerun-if-changed={}", manifest.join(input).display());
    }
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
