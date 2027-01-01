//! Embed the application icon (and version info) into eirvan.exe.
//!
//! The icon MUST land at resource ID 1: GPUI's Windows backend loads
//! `LoadImageW(module, PCWSTR(1), IMAGE_ICON, ...)` as the window
//! class icon, which is what the taskbar, Alt-Tab and title bar show.
//! As the exe's first icon it is also index 0, so the existing
//! `DefaultIcon = "eirvan.exe",0` registrations (file association for
//! .md/.van, Explorer context menu, shortcuts — see
//! crates/settings/src/install.rs and installer/eirvan.iss) pick it
//! up with no registry change.
//!
//! Artwork lives in assets/icon/ (source.png + make_icon.py regenerate
//! the .ico/PNG set). Non-Windows builds skip this entirely.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon/eirvan.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let icon = std::path::Path::new(&manifest_dir).join("../../assets/icon/eirvan.ico");

    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id(icon.to_str().expect("icon path is UTF-8"), "1");
    res.set("ProductName", "EIRVAN");
    res.set("FileDescription", "EIRVAN Markdown 编辑器");
    res.set("OriginalFilename", "eirvan.exe");
    res.set("InternalName", "eirvan");
    // Fail loudly: silently shipping an icon-less exe is worse than a
    // broken build (the release workflow's Windows runner has rc.exe).
    res.compile().expect("embed icon resource into eirvan.exe");
}
