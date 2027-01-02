use std::path::PathBuf;

use eirvan_update::{Client, StartupAction};

/// Runs before the window opens. Returns the executable path, or `None` if a
/// broken update was rolled back and the previous version has been launched.
pub fn handle_startup(client: &Client) -> Option<PathBuf> {
    let exe = std::env::current_exe().unwrap_or_default();
    if client.on_startup(&exe) == StartupAction::RestartPrevious {
        let mut command = std::process::Command::new(&exe);
        command.args(std::env::args_os().skip(1));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // CREATE_NO_WINDOW: no console flash on rollback restart.
            command.creation_flags(0x0800_0000);
        }
        if command.spawn().is_ok() {
            return None;
        }
    }
    Some(exe)
}
