//! Release packaging run by CI: names the release files, builds
//! delta patches against recent releases and writes `artifacts.json`.
//! Packaging only — no signing keys live here; the signed channel
//! manifest is published from the private publisher repository.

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
}

/// Release asset name of the editor executable.
pub const EDITOR_ASSET: &str = "eirvan-windows-x64.exe";

fn info(name: String, bytes: &[u8]) -> FileInfo {
    FileInfo {
        name,
        size: bytes.len() as u64,
        blake3: blake3::hash(bytes).to_hex().to_string(),
    }
}

/// `built` holds the fresh executables. `previous` holds one sub-directory per
/// older version with the executables of that release. Writes into `output`.
pub fn pack(
    version: Version,
    built: &Path,
    previous: &Path,
    output: &Path,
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
    // Only the editor goes into a public release.
    let index = ArtifactIndex {
        editor: product("editor", "eirvan.exe")?,
        admin: None,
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
        )
        .unwrap();
        assert!(output.path().join("eirvan-windows-x64.exe").exists());
        assert!(!output.path().join("eirvan-admin-windows-x64.exe").exists());
        let index: ArtifactIndex =
            serde_json::from_slice(&std::fs::read(output.path().join("artifacts.json")).unwrap())
                .unwrap();
        assert!(index.admin.is_none());
    }

    #[test]
    fn old_index_with_admin_still_parses() {
        let old = br#"{"version":"0.1.0","editor":{"file":{"name":"eirvan-windows-x64.exe","size":1,"blake3":"x"},"patches":[]},"admin":{"file":{"name":"eirvan-admin-windows-x64.exe","size":1,"blake3":"y"},"patches":[]}}"#;
        let index: ArtifactIndex = serde_json::from_slice(old).unwrap();
        assert!(index.admin.is_some());
    }
}
