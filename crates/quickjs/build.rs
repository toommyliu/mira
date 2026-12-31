use std::{env, fs, path::PathBuf};

#[path = "../upstream.rs"]
mod upstream;

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let sys = upstream::package_dir("rquickjs").join("sys");
    let quickjs = sys.join("quickjs");
    println!("cargo:rerun-if-changed={}", quickjs.display());
    println!("cargo:rustc-env=SYS_SRC={}", sys.join("src").display());
    println!("cargo:rustc-env=TARGET={}", env::var("TARGET").unwrap());

    fs::copy(quickjs.join("quickjs.c"), out.join("quickjs.c")).unwrap();
    upstream::apply_patch(&out, "interrupt.patch");
    upstream::apply_patch(&out, "memory.patch");
    upstream::apply_patch(&out, "stack.patch");

    cc::Build::new()
        .include(&quickjs)
        .define("_GNU_SOURCE", None)
        .extra_warnings(false)
        .flag_if_supported("-Wno-implicit-const-int-float-conversion")
        .file(out.join("quickjs.c"))
        .file(quickjs.join("libregexp.c"))
        .file(quickjs.join("libunicode.c"))
        .file(quickjs.join("dtoa.c"))
        .compile("quickjs");
}
