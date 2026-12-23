use std::{env, fs, path::PathBuf};

#[path = "../../../scripts/build/windows_resources.rs"]
mod windows_resources;

fn main() {
    compress_maple_fonts();
    println!("cargo:rerun-if-changed=resources/windows/app.rc");
    println!("cargo:rerun-if-changed=resources/icons/icon.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    windows_resources::compile(
        "oxideterm-native",
        "OxideTerm",
        env!("CARGO_PKG_VERSION"),
        Some("resources/windows/app.rc"),
    );
}

fn compress_maple_fonts() {
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    // Only the CJK fallback stays embedded; the other Maple weights are release
    // assets fetched at runtime, so compressing them here would waste build time.
    let name = "MapleMono-NF-CN-Subset-Regular.ttf";
    let source = PathBuf::from("resources/fonts/MapleMono").join(name);
    println!("cargo:rerun-if-changed={}", source.display());
    let bytes = fs::read(&source).expect("failed to read bundled MapleMono font");
    let compressed =
        zstd::bulk::compress(&bytes, 19).expect("failed to compress bundled MapleMono font");
    fs::write(output.join(format!("{name}.zst")), compressed)
        .expect("failed to write compressed MapleMono font");
}
