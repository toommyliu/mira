use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "../upstream.rs"]
mod upstream;

// GPUI's Apple renderer accepts only bi-planar video. Build its BGRA extension
// from the same checkout Cargo resolved for GPUI, without editing Cargo's cache.
fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let gpui = upstream::package_dir("gpui_util")
        .parent()
        .unwrap()
        .join("gpui");
    let apple = gpui.parent().unwrap().join("gpui_platform_apple/src");
    patch_renderer(&apple, &out);
    compile_shaders(&gpui, &out);
}

fn patch_renderer(apple: &Path, out: &Path) {
    println!("cargo:rerun-if-changed={}", apple.display());
    // Leave unchanged modules in place so relative includes (e.g. test
    // fonts) still resolve against the upstream checkout.
    let source = fs::read_to_string(apple.join("gpui_platform_apple.rs")).unwrap();
    let mut root = String::new();
    for line in source
        .lines()
        .skip_while(|line| line.starts_with('#') || line.starts_with("//!"))
    {
        if let Some(name) = line
            .strip_prefix("pub ")
            .unwrap_or(line)
            .strip_prefix("mod ")
            .and_then(|name| name.strip_suffix(';'))
            && name != "metal_renderer"
        {
            let path = apple.join(format!("{name}.rs"));
            root.push_str(&format!("#[path = {path:?}]\n"));
        }
        root.push_str(line);
        root.push('\n');
    }
    fs::write(out.join("apple.rs"), root).unwrap();
    for file in ["metal_renderer.rs", "shaders.metal"] {
        fs::copy(apple.join(file), out.join(file)).unwrap();
    }
    upstream::apply_patch(out, "bgra.patch");
}

fn compile_shaders(gpui: &Path, out: &Path) {
    let mut config = cbindgen::Config {
        language: cbindgen::Language::C,
        no_includes: true,
        ..Default::default()
    };
    config.enumeration.prefix_with_name = true;
    config.export.include = [
        "Bounds",
        "Corners",
        "Edges",
        "Size",
        "Pixels",
        "Hsla",
        "ContentMask",
        "Uniforms",
        "AtlasTile",
        "GlobalInputIndex",
        "PathTileInputIndex",
        "PathTile",
        "PathCurve",
        "PathPaint",
        "ShadowInputIndex",
        "Shadow",
        "QuadInputIndex",
        "UnderlineInputIndex",
        "Underline",
        "Quad",
        "BorderStyle",
        "SpriteInputIndex",
        "MonochromeSprite",
        "PolychromeSprite",
        "SurfaceInputIndex",
        "SurfaceBounds",
        "TransformationMatrix",
    ]
    .map(String::from)
    .into();
    let mut builder = cbindgen::Builder::new().with_config(config);
    for file in [
        "scene.rs",
        "geometry.rs",
        "color.rs",
        "window.rs",
        "platform.rs",
    ] {
        builder = builder.with_src(gpui.join("src").join(file));
    }
    builder
        .with_src(out.join("metal_renderer.rs"))
        .generate()
        .unwrap()
        .write_to_file(out.join("scene.h"));
    if cfg!(feature = "runtime_shaders") {
        let source = fs::read_to_string(out.join("scene.h")).unwrap()
            + "\n"
            + &fs::read_to_string(out.join("shaders.metal")).unwrap();
        fs::write(out.join("stitched_shaders.metal"), source).unwrap();
        return;
    }
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let sdk = env::var_os("SDKROOT").unwrap_or_else(|| "macosx".into());
    for args in [
        &[
            "metal",
            "-mmacosx-version-min=12.0",
            "-MO",
            "-c",
            "shaders.metal",
            "-include",
            "scene.h",
            "-o",
            "shaders.air",
        ][..],
        &["metallib", "shaders.air", "-o", "shaders.metallib"],
    ] {
        assert!(
            Command::new("xcrun")
                .current_dir(out)
                .arg("-sdk")
                .arg(&sdk)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
}
