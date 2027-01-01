//! One-click user-data export / import.
//!
//! The export is one zip holding everything that makes EIRVAN feel
//! like *your* EIRVAN on another machine: `settings.json` (theme
//! choice, language, background settings, ambient sound…),
//! `layout.json` (workspace panels), `backgrounds/` (the custom
//! background image), `themes/` (store-installed theme packages)
//! and `plugins/` (declarative plugin packages + enable/grant
//! state). Documents and vaults are NOT included — they are the
//! user's files, already wherever the user keeps them; the guide
//! says so plainly.
//!
//! Safety rules:
//! - the zip carries a `manifest.json` with a blake3 hash per file;
//!   import verifies every hash before touching anything;
//! - only whitelisted paths are read or written (no traversal, no
//!   absolute paths, size/count caps);
//! - `settings.json` must parse as real settings and `layout.json`
//!   as JSON before import proceeds;
//! - the activation code is stripped from exports (it is bound to
//!   this device) but kept in the automatic pre-import backup,
//!   which never leaves the machine;
//! - import first backs up the current user data to
//!   `backups/user-data-backup-<time>.zip`, then replaces each
//!   area present in the package (areas absent from the package
//!   are left alone), staging extraction beside the data dir so a
//!   failure mid-way leaves the originals intact.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Settings;
use eirvan_i18n::t;

/// Export format version inside the zip manifest.
pub const SCHEMA: u32 = 1;
/// Caps: backgrounds are ≤32 MiB each by upload rule; a whole user
/// data dir beyond these bounds is not a settings backup any more.
pub const MAX_FILES: usize = 2000;
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

const MANIFEST_NAME: &str = "manifest.json";
/// Top-level files and folders that make up user data.
const FILES: [&str; 3] = ["settings.json", "layout.json", "snapshots.json"];
const DIRS: [&str; 4] = ["backgrounds", "themes", "plugins", "fonts"];

#[derive(Debug)]
pub enum UserDataError {
    Io(std::io::Error),
    Invalid(String),
}

impl std::fmt::Display for UserDataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(
                f,
                "{}",
                t("读写失败：{0}")
                    .to_owned()
                    .replace("{0}", &error.to_string())
            ),
            Self::Invalid(message) => write!(
                f,
                "{}",
                t("用户数据包无效：{0}").to_owned().replace("{0}", message)
            ),
        }
    }
}

impl std::error::Error for UserDataError {}

impl From<std::io::Error> for UserDataError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

fn invalid(message: &str) -> UserDataError {
    UserDataError::Invalid(message.to_owned())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ManifestFile {
    path: String,
    size: u64,
    blake3: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Manifest {
    schema: u32,
    app: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    exported_at_ms: u64,
    files: Vec<ManifestFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportReport {
    pub files: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportReport {
    pub files: usize,
    /// Where the pre-import backup of the previous user data went.
    pub backup: PathBuf,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Collects (zip path, bytes) for the whitelisted areas under
/// `data_dir`. `strip_activation` removes the device-bound
/// activation code from the exported settings copy.
fn collect(
    data_dir: &Path,
    strip_activation: bool,
) -> Result<Vec<(String, Vec<u8>)>, UserDataError> {
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total: u64 = 0;
    let mut push = |name: String, bytes: Vec<u8>, out: &mut Vec<(String, Vec<u8>)>| {
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(invalid("单个文件过大"));
        }
        total += bytes.len() as u64;
        if total > MAX_TOTAL_BYTES || out.len() >= MAX_FILES {
            return Err(invalid("用户数据过大"));
        }
        out.push((name, bytes));
        Ok::<(), UserDataError>(())
    };
    for file in FILES {
        let path = data_dir.join(file);
        if let Ok(bytes) = std::fs::read(&path) {
            let bytes = if file == "settings.json" && strip_activation {
                strip_activation_code(&bytes)
            } else {
                bytes
            };
            push(file.to_owned(), bytes, &mut out)?;
        }
    }
    for dir in DIRS {
        let root = data_dir.join(dir);
        let mut stack = vec![root.clone()];
        while let Some(current) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&current) else {
                continue;
            };
            let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            paths.sort();
            for path in paths {
                // Symlinks are skipped, never followed out of the
                // user data dir.
                if path.is_symlink() {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(relative) = path.strip_prefix(data_dir) {
                    let name = relative.to_string_lossy().replace('\\', "/");
                    let bytes = std::fs::read(&path)?;
                    push(name, bytes, &mut out)?;
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn strip_activation_code(settings_json: &[u8]) -> Vec<u8> {
    let Ok(mut settings) = serde_json::from_slice::<Settings>(settings_json) else {
        return settings_json.to_vec();
    };
    settings.activation_code = String::new();
    // The OCR command names a local program to execute; it must
    // not travel in an export (importing one would otherwise
    // plant a command). The user re-enters it on the new machine.
    settings.ocr_command = String::new();
    // Restore-tab paths are this machine's file layout; they do
    // not travel in an export either.
    settings.restore_tabs.clear();
    settings.restore_active = 0;
    // System-integration choices describe this machine's registry
    // and shortcuts; importing them elsewhere would claim an
    // association that was never registered there.
    settings.integration_file_association = false;
    settings.integration_context_menu = false;
    settings.integration_auto_start = false;
    settings.integration_shortcuts = false;
    // The user's AI API key lives in local settings by their own
    // choice, but it is a credential: never let it travel inside
    // an exported backup. Endpoint + model are not secret and stay.
    settings.ai_api_key = String::new();
    serde_json::to_vec_pretty(&settings).unwrap_or_else(|_| settings_json.to_vec())
}

fn write_zip(
    dest: &Path,
    files: &[(String, Vec<u8>)],
    version: &str,
) -> Result<ExportReport, UserDataError> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let manifest = Manifest {
        schema: SCHEMA,
        app: "EIRVAN".to_owned(),
        version: version.to_owned(),
        exported_at_ms: now_ms(),
        files: files
            .iter()
            .map(|(path, bytes)| ManifestFile {
                path: path.clone(),
                size: bytes.len() as u64,
                blake3: blake3::hash(bytes).to_hex().to_string(),
            })
            .collect(),
    };
    // Write beside the destination, then rename, so a failed
    // export never leaves a half zip that looks complete.
    let tmp = dest.with_extension("zip.tmp");
    let result = (|| -> Result<ExportReport, UserDataError> {
        let file = std::fs::File::create(&tmp)?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file(MANIFEST_NAME, options)
            .map_err(|_| invalid("打包失败"))?;
        zip.write_all(&serde_json::to_vec_pretty(&manifest).map_err(|_| invalid("打包失败"))?)?;
        let mut bytes_total = 0u64;
        for (path, bytes) in files {
            zip.start_file(path, options)
                .map_err(|_| invalid("打包失败"))?;
            zip.write_all(bytes)?;
            bytes_total += bytes.len() as u64;
        }
        zip.finish().map_err(|_| invalid("打包失败"))?;
        Ok(ExportReport {
            files: files.len(),
            bytes: bytes_total,
        })
    })();
    match result {
        Ok(report) => {
            std::fs::rename(&tmp, dest)?;
            Ok(report)
        }
        Err(error) => {
            let _ = std::fs::remove_file(&tmp);
            Err(error)
        }
    }
}

/// Exports the user data under `data_dir` to `dest` (one zip).
/// The device-bound activation code is stripped from the copy.
pub fn export_user_data(
    data_dir: &Path,
    dest: &Path,
    app_version: &str,
) -> Result<ExportReport, UserDataError> {
    let files = collect(data_dir, true)?;
    write_zip(dest, &files, app_version)
}

fn whitelisted(name: &str) -> bool {
    if FILES.contains(&name) {
        return true;
    }
    DIRS.iter()
        .any(|dir| name.starts_with(&format!("{dir}/")) && name.len() > dir.len() + 1)
}

/// Reads and fully verifies an export zip: manifest schema, every
/// listed file present with matching size+hash, no unlisted or
/// non-whitelisted entries, settings/layout parse. Returns the
/// verified (path, bytes) list; nothing on disk is touched yet.
fn read_verified(src: &Path) -> Result<Vec<(String, Vec<u8>)>, UserDataError> {
    let file = std::fs::File::open(src)?;
    if file.metadata()?.len() > MAX_TOTAL_BYTES {
        return Err(invalid("数据包过大"));
    }
    let mut archive = zip::ZipArchive::new(file).map_err(|_| invalid("不是有效的 zip 数据包"))?;
    if archive.len() > MAX_FILES + 1 {
        return Err(invalid("数据包文件过多"));
    }
    let manifest: Manifest = {
        let mut entry = archive
            .by_name(MANIFEST_NAME)
            .map_err(|_| invalid("数据包缺少 manifest.json"))?;
        if entry.size() > 4 * 1024 * 1024 {
            return Err(invalid("数据包清单过大"));
        }
        let mut text = String::new();
        entry.read_to_string(&mut text)?;
        serde_json::from_str(&text).map_err(|_| invalid("数据包清单损坏"))?
    };
    if manifest.schema != SCHEMA || manifest.app != "EIRVAN" {
        return Err(invalid("不是 EIRVAN 用户数据包或版本不受支持"));
    }
    if manifest.files.len() > MAX_FILES {
        return Err(invalid("数据包文件过多"));
    }
    let listed: std::collections::BTreeSet<&str> =
        manifest.files.iter().map(|f| f.path.as_str()).collect();
    if listed.len() != manifest.files.len() {
        return Err(invalid("数据包清单有重复路径"));
    }
    // No unlisted passengers.
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|_| invalid("数据包损坏"))?;
        let name = entry.name().map_err(|_| invalid("数据包损坏"))?;
        if name != MANIFEST_NAME && !listed.contains(name.as_ref()) {
            return Err(invalid("数据包含有清单外的文件"));
        }
    }
    let mut out = Vec::new();
    let mut total: u64 = 0;
    for listed_file in &manifest.files {
        if !whitelisted(&listed_file.path)
            || listed_file.path.contains("..")
            || listed_file.path.starts_with('/')
            || listed_file.path.contains('\\')
        {
            return Err(invalid("数据包含有不允许的路径"));
        }
        if listed_file.size > MAX_FILE_BYTES {
            return Err(invalid("单个文件过大"));
        }
        total += listed_file.size;
        if total > MAX_TOTAL_BYTES {
            return Err(invalid("数据包过大"));
        }
        let mut entry = archive
            .by_name(&listed_file.path)
            .map_err(|_| invalid("数据包缺少清单里的文件"))?;
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 != listed_file.size
            || blake3::hash(&bytes).to_hex().as_str() != listed_file.blake3.to_ascii_lowercase()
        {
            return Err(invalid("数据包校验失败：文件哈希不一致"));
        }
        out.push((listed_file.path.clone(), bytes));
    }
    // Settings/layout must parse before they replace working ones.
    for (path, bytes) in &out {
        if path == "settings.json" {
            serde_json::from_slice::<Settings>(bytes)
                .map_err(|_| invalid("数据包里的设置文件损坏"))?;
        }
        if path == "layout.json" {
            serde_json::from_slice::<serde_json::Value>(bytes)
                .map_err(|_| invalid("数据包里的布局文件损坏"))?;
        }
    }
    Ok(out)
}

/// Imports a user-data zip into `data_dir`: verifies everything,
/// backs up the current user data, then replaces each area present
/// in the package. The caller reloads settings/layout/plugins/
/// theme/language afterwards.
pub fn import_user_data(
    data_dir: &Path,
    src: &Path,
    app_version: &str,
) -> Result<ImportReport, UserDataError> {
    let files = read_verified(src)?;
    std::fs::create_dir_all(data_dir)?;
    // Backup first (full copy, activation code kept: it never
    // leaves this machine).
    let backup_dir = data_dir.join("backups");
    std::fs::create_dir_all(&backup_dir)?;
    let backup = backup_dir.join(format!("user-data-backup-{}.zip", now_ms()));
    write_zip(&backup, &collect(data_dir, false)?, app_version)?;

    // Stage beside the data dir, then swap area by area.
    let staging = data_dir.join(format!(".import-staging-{}", now_ms()));
    let staged = (|| -> Result<(), UserDataError> {
        for (path, bytes) in &files {
            let target = staging.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, bytes)?;
        }
        Ok(())
    })();
    if let Err(error) = staged {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    let swap = (|| -> Result<(), UserDataError> {
        for file in FILES {
            let staged_file = staging.join(file);
            if staged_file.exists() {
                let target = data_dir.join(file);
                let tmp = data_dir.join(format!("{file}.import-tmp"));
                std::fs::copy(&staged_file, &tmp)?;
                std::fs::rename(&tmp, &target)?;
            }
        }
        for dir in DIRS {
            let staged_dir = staging.join(dir);
            if staged_dir.exists() {
                let target = data_dir.join(dir);
                let old = data_dir.join(format!(".{dir}-replaced-{}", now_ms()));
                if target.exists() {
                    std::fs::rename(&target, &old)?;
                }
                match std::fs::rename(&staged_dir, &target) {
                    Ok(()) => {
                        let _ = std::fs::remove_dir_all(&old);
                    }
                    Err(error) => {
                        // Put the original back; the backup zip is
                        // the second line of defence.
                        if old.exists() {
                            let _ = std::fs::rename(&old, &target);
                        }
                        return Err(error.into());
                    }
                }
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&staging);
    swap?;
    Ok(ImportReport {
        files: files.len(),
        backup,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_data_dir(dir: &Path) {
        std::fs::create_dir_all(dir.join("backgrounds")).unwrap();
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::create_dir_all(dir.join("plugins/eirvan.example")).unwrap();
        let settings = Settings {
            theme_id: "deep-sea".to_owned(),
            activation_code: "SECRET-CODE".to_owned(),
            ai_api_key: "sk-secret".to_owned(),
            ai_endpoint: "https://api.example.com/v1".to_owned(),
            ..Settings::default()
        };
        settings.save(&dir.join("settings.json")).unwrap();
        std::fs::write(dir.join("layout.json"), "{\"version\":1}").unwrap();
        std::fs::write(dir.join("backgrounds/bg.png"), b"png-bytes").unwrap();
        std::fs::write(dir.join("themes/x.json"), "{}").unwrap();
        std::fs::write(dir.join("plugins/state.json"), "{}").unwrap();
        std::fs::write(dir.join("plugins/eirvan.example/plugin.json"), "{}").unwrap();
        // Not user data: must not travel.
        std::fs::write(dir.join("notes.md"), "private").unwrap();
    }

    #[test]
    fn export_import_round_trip_with_backup_and_stripped_activation() {
        let source = tempfile::tempdir().unwrap();
        seed_data_dir(source.path());
        let package = source.path().join("export.zip");
        let report = export_user_data(source.path(), &package, "0.1.0").unwrap();
        assert_eq!(report.files, 6);

        let target = tempfile::tempdir().unwrap();
        let old = Settings {
            theme_id: "sakura".to_owned(),
            ..Settings::default()
        };
        old.save(&target.path().join("settings.json")).unwrap();
        std::fs::create_dir_all(target.path().join("plugins/old.plugin")).unwrap();
        std::fs::write(target.path().join("plugins/old.plugin/plugin.json"), "{}").unwrap();

        let imported = import_user_data(target.path(), &package, "0.1.0").unwrap();
        assert_eq!(imported.files, 6);
        assert!(imported.backup.exists());
        let settings = Settings::load(&target.path().join("settings.json")).unwrap();
        assert_eq!(settings.theme_id, "deep-sea");
        // Activation code never travels.
        assert!(settings.activation_code.is_empty());
        // The AI API key never travels either; the endpoint does.
        assert!(settings.ai_api_key.is_empty());
        assert_eq!(settings.ai_endpoint, "https://api.example.com/v1");
        assert!(target.path().join("backgrounds/bg.png").exists());
        assert!(
            target
                .path()
                .join("plugins/eirvan.example/plugin.json")
                .exists()
        );
        // Areas present in the package replace fully.
        assert!(!target.path().join("plugins/old.plugin").exists());
        assert!(!target.path().join("notes.md").exists());
    }

    #[test]
    fn tampered_or_foreign_packages_are_refused_before_touching_data() {
        let source = tempfile::tempdir().unwrap();
        seed_data_dir(source.path());
        let package = source.path().join("export.zip");
        export_user_data(source.path(), &package, "0.1.0").unwrap();

        // Flip a byte inside the zip payload area: hash check or
        // zip CRC must refuse it, and target data stays put.
        let mut bytes = std::fs::read(&package).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
        let tampered = source.path().join("tampered.zip");
        std::fs::write(&tampered, &bytes).unwrap();
        let target = tempfile::tempdir().unwrap();
        std::fs::write(target.path().join("settings.json"), "{}").unwrap();
        assert!(import_user_data(target.path(), &tampered, "0.1.0").is_err());
        assert_eq!(
            std::fs::read_to_string(target.path().join("settings.json")).unwrap(),
            "{}"
        );

        // A plain zip without our manifest is not user data.
        let foreign = source.path().join("foreign.zip");
        {
            let file = std::fs::File::create(&foreign).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file("settings.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"{}").unwrap();
            zip.finish().unwrap();
        }
        assert!(import_user_data(target.path(), &foreign, "0.1.0").is_err());
    }
}
