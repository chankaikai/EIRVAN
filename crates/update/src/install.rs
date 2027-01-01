//! Swaps the running executable. Windows allows renaming a running `.exe`,
//! so no uninstall or helper process is needed.

use std::path::{Path, PathBuf};

use semver::Version;

#[derive(Debug, PartialEq, Eq)]
pub enum StartupAction {
    Continue,
    /// The update failed to start twice and the old binary is back.
    RestartPrevious,
}

pub(crate) fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    exe.with_file_name(name)
}

/// Replaces `exe` with `bytes`, keeping the old binary as `<exe>.old`.
pub fn apply_binary(exe: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let new = sibling(exe, ".new");
    let old = sibling(exe, ".old");
    std::fs::write(&new, bytes)?;
    std::fs::File::options()
        .write(true)
        .open(&new)?
        .sync_all()?;
    #[cfg(unix)]
    std::fs::set_permissions(&new, std::fs::metadata(exe)?.permissions())?;
    remove_if_present(&old)?;
    std::fs::rename(exe, &old)?;
    if let Err(error) = std::fs::rename(&new, exe) {
        std::fs::rename(&old, exe)?;
        return Err(error);
    }
    Ok(())
}

/// Puts `<exe>.old` back.
pub fn restore_previous(exe: &Path) -> std::io::Result<()> {
    let old = sibling(exe, ".old");
    let bad = sibling(exe, ".bad");
    if !old.exists() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    remove_if_present(&bad)?;
    std::fs::rename(exe, &bad)?;
    std::fs::rename(&old, exe)
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// An installed update that has not yet proven it can start.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Pending {
    pub version: Version,
    pub attempts: u8,
}
