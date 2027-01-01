use std::path::PathBuf;

use eirvan_update::{Client, StartupAction};

/// Runs before the window opens. Returns the executable path, or `None` if a
/// broken update was rolled back and the previous version has been launched.
pub fn handle_startup(client: &Client) -> Option<PathBuf> {
    let exe = std::env::current_exe().unwrap_or_default();
    if client.on_startup(&exe) == StartupAction::RestartPrevious
        && std::process::Command::new(&exe)
            .args(std::env::args_os().skip(1))
            .spawn()
            .is_ok()
    {
        return None;
    }
    Some(exe)
}
