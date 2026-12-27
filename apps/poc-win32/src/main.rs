//! Win32 + Direct2D/DirectWrite 原型。文本编辑复用系统的 RichEdit 控件。
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    app::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("此原型仅支持 Windows");
}
