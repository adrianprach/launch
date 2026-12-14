//! Windows packaging metadata: embeds the app icon (`packaging/icon/Launch.ico`) and a version
//! resource (product name, description, version from Cargo.toml) in `launch.exe`.
//!
//! Does nothing for macOS and Linux targets, nor when cross-checking Windows from another host
//! (`scripts/check-windows.sh` only type-checks, and the resource compiler is a Windows tool).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../packaging/icon/Launch.ico");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources();
    }
}

#[cfg(windows)]
fn embed_windows_resources() {
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../packaging/icon/Launch.ico")
        .set("ProductName", "Launch")
        .set("FileDescription", "Launch")
        .set("InternalName", "launch")
        .set("OriginalFilename", "launch.exe")
        .set("CompanyName", "Launch Contributors")
        .set(
            "LegalCopyright",
            "Copyright (c) 2026 Launch Contributors (MIT License)",
        );
    if let Err(err) = res.compile() {
        panic!("failed to embed the Windows icon and version resource: {err}");
    }
}
