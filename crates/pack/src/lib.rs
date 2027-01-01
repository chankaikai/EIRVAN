//! Release packaging run by CI: names the release files, builds
//! delta patches against recent releases and writes `artifacts.json`.
//! Packaging only — no signing keys live here; the signed channel
//! manifest is published from the private publisher repository.
//!
//! What a public release carries, and who each file is for:
//! - `EIRVAN-Setup-<version>.exe` — the installer, the only file
//!   users are pointed at (site download buttons, release notes).
//! - `eirvan-windows-x64.exe` — the bare editor binary. It stays in
//!   the release purely as the in-app update payload: the signed
//!   manifest's full-download artifact points at it, and the next
//!   release's delta patches are diffed against it. It is not a
//!   portable/免安装 download any more; do not rename it, the
//!   manifest URLs and the previous-release fetch depend on the name.
//! - `editor-v<old>-to-v<new>.bsdiff` — qbsdiff delta patches; the
//!   client prefers a patch whose `from_blake3` matches the running
//!   binary and falls back to the full binary on any mismatch.
//! - `artifacts.json` — sizes/hashes the publisher signs into the
//!   channel manifest from the private repository.

use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PackError {
    #[error("读写失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 错误：{0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FileInfo {
    pub name: String,
    pub size: u64,
    pub blake3: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PatchInfo {
    pub from_blake3: String,
    pub file: FileInfo,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PackedProduct {
    pub file: FileInfo,
    pub patches: Vec<PatchInfo>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ArtifactIndex {
    pub version: Version,
    pub editor: PackedProduct,
    /// The admin tool lives in the private repository and is never
    /// attached to public releases; kept optional so indexes
    /// published before that change still parse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<PackedProduct>,
    /// The Inno Setup installer (`EIRVAN-Setup-<version>.exe`), the
    /// only asset end users download. Optional so indexes published
    /// before the installer route still parse, and so a pack run
    /// without an installer (local checks) stays possible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installer: Option<FileInfo>,
}

/// Release asset name of the editor executable (update payload,
/// not the user-facing download — see the module docs).
pub const EDITOR_ASSET: &str = "eirvan-windows-x64.exe";

/// Release asset name of the installer for `version`; must match
/// `OutputBaseFilename` in `installer/eirvan.iss` and the pattern
/// the site script looks for in the latest release's assets.
pub fn installer_asset(version: &Version) -> String {
    format!("EIRVAN-Setup-{version}.exe")
}

fn info(name: String, bytes: &[u8]) -> FileInfo {
    FileInfo {
        name,
        size: bytes.len() as u64,
        blake3: blake3::hash(bytes).to_hex().to_string(),
    }
}

/// `built` holds the fresh executables. `previous` holds one sub-directory per
/// older version with the executables of that release. `installer`, when
/// given, is the compiled `EIRVAN-Setup-<version>.exe`; it is copied into
/// `output` under its canonical asset name and recorded in the index.
/// Writes into `output`.
pub fn pack(
    version: Version,
    built: &Path,
    previous: &Path,
    output: &Path,
    installer: Option<&Path>,
) -> Result<(), PackError> {
    std::fs::create_dir_all(output)?;
    let older: Vec<PathBuf> = match std::fs::read_dir(previous) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect(),
        Err(_) => Vec::new(),
    };
    let product = |key: &str, exe: &str| -> Result<PackedProduct, PackError> {
        let new = std::fs::read(built.join(exe))?;
        let name = EDITOR_ASSET.to_owned();
        std::fs::write(output.join(&name), &new)?;
        let mut patches = Vec::new();
        for dir in &older {
            let Ok(old) = std::fs::read(dir.join(&name)) else {
                continue;
            };
            let mut patch = Vec::new();
            qbsdiff::Bsdiff::new(&old, &new).compare(std::io::Cursor::new(&mut patch))?;
            // A delta that is not smaller is pointless.
            if patch.len() >= new.len() {
                continue;
            }
            let from = dir.file_name().unwrap_or_default().to_string_lossy();
            let patch_name = format!("{key}-{from}-to-v{version}.bsdiff");
            std::fs::write(output.join(&patch_name), &patch)?;
            patches.push(PatchInfo {
                from_blake3: blake3::hash(&old).to_hex().to_string(),
                file: info(patch_name, &patch),
            });
        }
        Ok(PackedProduct {
            file: info(name, &new),
            patches,
        })
    };
    // Only the editor (plus its installer) goes into a public release.
    let installer = match installer {
        Some(path) => {
            let bytes = std::fs::read(path)?;
            let name = installer_asset(&version);
            std::fs::write(output.join(&name), &bytes)?;
            Some(info(name, &bytes))
        }
        None => None,
    };
    let index = ArtifactIndex {
        editor: product("editor", "eirvan.exe")?,
        admin: None,
        installer,
        version,
    };
    std::fs::write(
        output.join("artifacts.json"),
        serde_json::to_vec_pretty(&index)?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_publishes_only_the_editor() {
        let built = tempfile::tempdir().unwrap();
        std::fs::write(built.path().join("eirvan.exe"), b"editor").unwrap();
        // Even when the admin executable sits next to it, it must not
        // be copied into the release output.
        std::fs::write(built.path().join("eirvan-admin.exe"), b"admin").unwrap();
        let output = tempfile::tempdir().unwrap();
        pack(
            Version::new(0, 2, 0),
            built.path(),
            Path::new("no-such-previous-dir"),
            output.path(),
            None,
        )
        .unwrap();
        assert!(output.path().join("eirvan-windows-x64.exe").exists());
        assert!(!output.path().join("eirvan-admin-windows-x64.exe").exists());
        let index: ArtifactIndex =
            serde_json::from_slice(&std::fs::read(output.path().join("artifacts.json")).unwrap())
                .unwrap();
        assert!(index.admin.is_none());
        assert!(index.installer.is_none());
    }

    #[test]
    fn pack_records_the_installer_under_its_canonical_name() {
        let built = tempfile::tempdir().unwrap();
        std::fs::write(built.path().join("eirvan.exe"), b"editor").unwrap();
        // Whatever name CI compiled it under, the release asset and
        // the index entry use EIRVAN-Setup-<version>.exe.
        let setup = built.path().join("whatever-setup.exe");
        std::fs::write(&setup, b"installer-bytes").unwrap();
        let output = tempfile::tempdir().unwrap();
        pack(
            Version::new(0, 3, 1),
            built.path(),
            Path::new("no-such-previous-dir"),
            output.path(),
            Some(&setup),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(output.path().join("EIRVAN-Setup-0.3.1.exe")).unwrap(),
            b"installer-bytes"
        );
        let index: ArtifactIndex =
            serde_json::from_slice(&std::fs::read(output.path().join("artifacts.json")).unwrap())
                .unwrap();
        let installer = index.installer.expect("installer recorded");
        assert_eq!(installer.name, "EIRVAN-Setup-0.3.1.exe");
        assert_eq!(installer.size, 15);
        assert_eq!(
            installer.blake3,
            blake3::hash(b"installer-bytes").to_hex().to_string()
        );
    }

    #[test]
    fn pack_builds_a_delta_patch_against_the_previous_release() {
        let built = tempfile::tempdir().unwrap();
        let old: Vec<u8> = (0..8192u32).map(|i| (i % 251) as u8).collect();
        let mut new = old.clone();
        new[100] = 42;
        new.extend_from_slice(b"tail");
        std::fs::write(built.path().join("eirvan.exe"), &new).unwrap();
        let previous = tempfile::tempdir().unwrap();
        let old_dir = previous.path().join("v0.2.0");
        std::fs::create_dir(&old_dir).unwrap();
        std::fs::write(old_dir.join(EDITOR_ASSET), &old).unwrap();
        // An installer sitting in the previous release must not be
        // mistaken for the update payload.
        std::fs::write(old_dir.join("EIRVAN-Setup-0.2.0.exe"), b"setup").unwrap();
        let output = tempfile::tempdir().unwrap();
        pack(
            Version::new(0, 2, 1),
            built.path(),
            previous.path(),
            output.path(),
            None,
        )
        .unwrap();
        let index: ArtifactIndex =
            serde_json::from_slice(&std::fs::read(output.path().join("artifacts.json")).unwrap())
                .unwrap();
        assert_eq!(index.editor.patches.len(), 1);
        let patch = &index.editor.patches[0];
        assert_eq!(patch.file.name, "editor-v0.2.0-to-v0.2.1.bsdiff");
        assert_eq!(
            patch.from_blake3,
            blake3::hash(&old).to_hex().to_string(),
            "the client matches patches by the running binary's hash"
        );
        // The patch actually reproduces the new binary.
        let patch_bytes = std::fs::read(output.path().join(&patch.file.name)).unwrap();
        let mut applied = Vec::new();
        qbsdiff::Bspatch::new(&patch_bytes)
            .unwrap()
            .apply(&old, &mut applied)
            .unwrap();
        assert_eq!(applied, new);
    }

    #[test]
    fn old_index_with_admin_still_parses() {
        let old = br#"{"version":"0.1.0","editor":{"file":{"name":"eirvan-windows-x64.exe","size":1,"blake3":"x"},"patches":[]},"admin":{"file":{"name":"eirvan-admin-windows-x64.exe","size":1,"blake3":"y"},"patches":[]}}"#;
        let index: ArtifactIndex = serde_json::from_slice(old).unwrap();
        assert!(index.admin.is_some());
    }
}
