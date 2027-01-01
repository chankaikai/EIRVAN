//! Vault file operations, independent of the UI: copy / move / rename /
//! delete with collision handling, per-entry metadata (colour tag, folder
//! colour, pin, favourite) stored in the vault's `.eirvan/` folder, and
//! property statistics. The editor's command dispatch is the only caller
//! that matters for feature switches; this crate just does the work and
//! refuses unsafe operations (moving a folder into itself, overwriting).

use eirvan_i18n::t;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug)]
pub enum FileOpsError {
    Io(std::io::Error),
    IntoItself(String),
    Exists(String),
    BadName,
}

impl std::fmt::Display for FileOpsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(v0) => write!(
                f,
                "{}",
                t("文件操作失败：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::IntoItself(v0) => write!(
                f,
                "{}",
                t("不能把「{0}」移动到它自己或它的子文件夹里")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::Exists(v0) => write!(
                f,
                "{}",
                t("目标已存在：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::BadName => write!(f, "{}", t("名称不能为空，也不能包含非法字符").to_owned()),
        }
    }
}

impl std::error::Error for FileOpsError {}

impl From<std::io::Error> for FileOpsError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// True when `target_dir` is `path` itself or inside it (for folders).
pub fn is_inside(path: &Path, target_dir: &Path) -> bool {
    let path = canonical(path);
    let target = canonical(target_dir);
    target == path || target.starts_with(&path)
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// A free destination for `name` inside `dir`: the name itself, or
/// `name (2)`, `name (3)`, … before the extension. Never overwrites.
pub fn unique_destination(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, Some(extension)),
        _ => (name, None),
    };
    for index in 2.. {
        let renamed = match extension {
            Some(extension) => format!("{stem} ({index}).{extension}"),
            None => format!("{stem} ({index})"),
        };
        let candidate = dir.join(renamed);
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

fn copy_recursive(source: &Path, destination: &Path) -> Result<(), FileOpsError> {
    if source.is_dir() {
        std::fs::create_dir_all(destination)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            if entry.file_name() == ".eirvan" && source.file_name().is_none() {
                continue;
            }
            copy_recursive(&entry.path(), &destination.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source, destination)?;
        Ok(())
    }
}

/// Copies each path into `target_dir`, auto-renaming on collision.
/// Returns the created paths. Copying a folder into itself is refused.
pub fn copy_into(paths: &[PathBuf], target_dir: &Path) -> Result<Vec<PathBuf>, FileOpsError> {
    let mut created = Vec::new();
    for path in paths {
        if path.is_dir() && is_inside(path, target_dir) {
            return Err(FileOpsError::IntoItself(display_name(path)));
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or(FileOpsError::BadName)?;
        let destination = unique_destination(target_dir, &name);
        copy_recursive(path, &destination)?;
        created.push(destination);
    }
    Ok(created)
}

/// Moves each path into `target_dir`, auto-renaming on collision and
/// falling back to copy+delete across volumes. Moving into the current
/// parent is a no-op for that path. Returns the resulting paths.
pub fn move_into(paths: &[PathBuf], target_dir: &Path) -> Result<Vec<PathBuf>, FileOpsError> {
    let mut moved = Vec::new();
    for path in paths {
        if path.is_dir() && is_inside(path, target_dir) {
            return Err(FileOpsError::IntoItself(display_name(path)));
        }
        if path
            .parent()
            .is_some_and(|parent| canonical(parent) == canonical(target_dir))
        {
            moved.push(path.clone());
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or(FileOpsError::BadName)?;
        let destination = unique_destination(target_dir, &name);
        if std::fs::rename(path, &destination).is_err() {
            copy_recursive(path, &destination)?;
            delete_permanent(path)?;
        }
        moved.push(destination);
    }
    Ok(moved)
}

/// Windows file-name rules shared by rename and create: non-empty,
/// no separators or `<>:"/\\|?*`, no trailing dot, and not a reserved
/// device name (CON, PRN, AUX, NUL, COM1-9, LPT1-9, with or without
/// an extension). Returns the trimmed name when valid.
pub fn validate_name(name: &str) -> Result<&str, FileOpsError> {
    let name = name.trim();
    let stem = name.split('.').next().unwrap_or_default();
    let reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
    ) || (stem.len() == 4
        && stem.is_ascii()
        && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT"))
        && stem.as_bytes()[3].is_ascii_digit()
        && stem.as_bytes()[3] != b'0');
    if name.is_empty()
        || name.ends_with('.')
        || name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        || reserved
    {
        return Err(FileOpsError::BadName);
    }
    Ok(name)
}

/// Renames in place; refuses empty names, separators, and collisions.
pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, FileOpsError> {
    let new_name = validate_name(new_name)?;
    let destination = path
        .parent()
        .map(|parent| parent.join(new_name))
        .ok_or(FileOpsError::BadName)?;
    if destination != path && destination.exists() {
        return Err(FileOpsError::Exists(new_name.to_owned()));
    }
    std::fs::rename(path, &destination)?;
    Ok(destination)
}

fn delete_permanent(path: &Path) -> Result<(), FileOpsError> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)?;
    } else if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Deletes paths, sending them to the Windows recycle bin when
/// possible. Uses the shell recycle-bin API in-process (the
/// `trash` crate): no PowerShell, no console/shell window flash.
/// Falls back to permanent deletion off Windows or for paths the
/// recycle bin refuses; the returned flag says whether everything
/// reached the recycle bin.
pub fn delete(paths: &[PathBuf]) -> Result<bool, FileOpsError> {
    #[cfg(windows)]
    {
        if trash::delete_all(paths).is_ok() && paths.iter().all(|path| !path.exists()) {
            return Ok(true);
        }
        let mut all_recycled = true;
        for path in paths {
            if !path.exists() {
                continue;
            }
            if trash::delete(path).is_ok() && !path.exists() {
                continue;
            }
            all_recycled = false;
            delete_permanent(path)?;
        }
        return Ok(all_recycled);
    }
    #[cfg(not(windows))]
    {
        for path in paths {
            delete_permanent(path)?;
        }
        Ok(false)
    }
}

pub fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Aggregate statistics for the properties view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Properties {
    pub files: usize,
    pub folders: usize,
    pub bytes: u64,
}

/// Walks `path` (bounded) counting files, subfolders, and total bytes.
pub fn properties(path: &Path) -> Properties {
    const MAX_VISITED: usize = 20_000;
    let mut result = Properties::default();
    if !path.is_dir() {
        result.files = 1;
        result.bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        return result;
    }
    let mut visited = 0usize;
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            visited += 1;
            if visited > MAX_VISITED {
                return result;
            }
            if entry.file_name() == ".eirvan" {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    result.folders += 1;
                    stack.push(entry.path());
                }
                Ok(_) => {
                    result.files += 1;
                    result.bytes += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                }
                Err(_) => {}
            }
        }
    }
    result
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Colour tags offered in the context menu (macOS-style priority dots).
pub const TAG_COLORS: &[(&str, u32)] = &[
    ("红色", 0xe5484d),
    ("橙色", 0xf76b15),
    ("黄色", 0xffc53d),
    ("绿色", 0x46a758),
    ("蓝色", 0x0090ff),
    ("紫色", 0x8e4ec6),
    ("灰色", 0x8b8d98),
];

pub fn tag_color_hex(name: &str) -> Option<u32> {
    if let Some(hex) = name.strip_prefix('#') {
        // Custom colour stored as "#RRGGBB" (colour picker).
        return u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6);
    }
    TAG_COLORS
        .iter()
        .find(|(label, _)| *label == name)
        .map(|(_, hex)| *hex)
}

/// Parses a user-typed colour code ("#RRGGBB", "RRGGBB" or "#RGB")
/// into canonical "#RRGGBB" (uppercase), for the colour picker.
pub fn parse_color_code(text: &str) -> Option<String> {
    let hex = text.trim().trim_start_matches('#');
    let expanded;
    let hex = if hex.len() == 3 {
        expanded = hex.chars().flat_map(|c| [c, c]).collect::<String>();
        &expanded
    } else {
        hex
    };
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_uppercase()))
}

/// Per-entry metadata, keyed by vault-relative path in `.eirvan/meta.json`.
/// User files themselves are never modified.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EntryMeta {
    /// Colour tag (priority dot) label from `TAG_COLORS`.
    pub tag: Option<String>,
    /// Folder colour label from `TAG_COLORS`.
    pub folder_color: Option<String>,
    pub pinned: bool,
    pub favorite: bool,
}

impl EntryMeta {
    fn is_empty(&self) -> bool {
        self.tag.is_none() && self.folder_color.is_none() && !self.pinned && !self.favorite
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultMeta {
    pub version: u32,
    pub entries: BTreeMap<String, EntryMeta>,
}

impl VaultMeta {
    fn file(vault: &Path) -> PathBuf {
        vault.join(".eirvan").join("meta.json")
    }

    pub fn load(vault: &Path) -> Self {
        std::fs::read_to_string(Self::file(vault))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(|| Self {
                version: 1,
                entries: BTreeMap::new(),
            })
    }

    pub fn save(&self, vault: &Path) -> Result<(), FileOpsError> {
        let file = Self::file(vault);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &file)?;
        Ok(())
    }

    fn key(vault: &Path, path: &Path) -> Option<String> {
        if let Ok(relative) = path.strip_prefix(vault) {
            return Some(relative.to_string_lossy().replace('\\', "/"));
        }
        // Mapped drives / symlinks / case differences can make the
        // same folder arrive under two spellings; canonicalising
        // both sides keeps colour/pin/favourite from silently
        // vanishing (update used to no-op and report success).
        let vault = std::fs::canonicalize(vault).ok()?;
        let path = std::fs::canonicalize(path).ok()?;
        path.strip_prefix(&vault)
            .ok()
            .map(|relative| relative.to_string_lossy().replace('\\', "/"))
    }

    pub fn get(&self, vault: &Path, path: &Path) -> EntryMeta {
        Self::key(vault, path)
            .and_then(|key| self.entries.get(&key).cloned())
            .unwrap_or_default()
    }

    pub fn update(
        &mut self,
        vault: &Path,
        path: &Path,
        change: impl FnOnce(&mut EntryMeta),
    ) -> Result<(), FileOpsError> {
        let Some(key) = Self::key(vault, path) else {
            return Ok(());
        };
        let mut meta = self.entries.get(&key).cloned().unwrap_or_default();
        change(&mut meta);
        if meta.is_empty() {
            self.entries.remove(&key);
        } else {
            self.entries.insert(key, meta);
        }
        self.save(vault)
    }

    /// Re-keys metadata after a rename/move (including children of a
    /// moved folder), and drops entries for deleted paths.
    pub fn remap(&mut self, vault: &Path, from: &Path, to: Option<&Path>) {
        let (Some(from_key), to_key) =
            (Self::key(vault, from), to.and_then(|t| Self::key(vault, t)))
        else {
            return;
        };
        let prefix = format!("{from_key}/");
        let affected: Vec<String> = self
            .entries
            .keys()
            .filter(|key| *key == &from_key || key.starts_with(&prefix))
            .cloned()
            .collect();
        for key in affected {
            if let Some(meta) = self.entries.remove(&key)
                && let Some(to_key) = &to_key
            {
                let suffix = key.strip_prefix(&from_key).unwrap_or_default();
                self.entries.insert(format!("{to_key}{suffix}"), meta);
            }
        }
        let _ = self.save(vault);
    }

    /// Clones metadata (colour/pin/favourite, including children
    /// of a copied folder) onto a copy, so a pasted entry keeps
    /// its icon state immediately, like Explorer.
    pub fn copy_meta(&mut self, vault: &Path, from: &Path, to: &Path) {
        let (Some(from_key), Some(to_key)) = (Self::key(vault, from), Self::key(vault, to)) else {
            return;
        };
        let prefix = format!("{from_key}/");
        let cloned: Vec<(String, EntryMeta)> = self
            .entries
            .iter()
            .filter(|(key, _)| *key == &from_key || key.starts_with(&prefix))
            .map(|(key, meta)| {
                let suffix = key.strip_prefix(&from_key).unwrap_or_default();
                (format!("{to_key}{suffix}"), meta.clone())
            })
            .collect();
        if cloned.is_empty() {
            return;
        }
        for (key, meta) in cloned {
            self.entries.insert(key, meta);
        }
        let _ = self.save(vault);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn custom_colour_codes() {
        assert_eq!(parse_color_code("#12abEF").as_deref(), Some("#12ABEF"));
        assert_eq!(parse_color_code("abc").as_deref(), Some("#AABBCC"));
        assert_eq!(parse_color_code("#xyz"), None);
        assert_eq!(tag_color_hex("#12ABEF"), Some(0x12abef));
        assert_eq!(tag_color_hex("蓝色"), Some(0x0090ff));
    }

    #[test]
    fn copy_and_move_auto_rename_and_refuse_self() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("a/note.md"), "一");
        write(&root.join("b/note.md"), "二");
        let created = copy_into(&[root.join("a/note.md")], &root.join("b")).unwrap();
        assert_eq!(created[0].file_name().unwrap(), "note (2).md");
        assert_eq!(std::fs::read_to_string(&created[0]).unwrap(), "一");

        let moved = move_into(&[root.join("a")], &root.join("b")).unwrap();
        assert!(moved[0].join("note.md").exists());
        assert!(!root.join("a").exists());

        assert!(matches!(
            move_into(&[root.join("b")], &root.join("b")),
            Err(FileOpsError::IntoItself(_))
        ));
        assert!(matches!(
            copy_into(&[root.join("b")], &moved[0]),
            Err(FileOpsError::IntoItself(_))
        ));
    }

    #[test]
    fn rename_refuses_collision_and_bad_names() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("a.md"), "");
        write(&dir.path().join("b.md"), "");
        assert!(matches!(
            rename(&dir.path().join("a.md"), "b.md"),
            Err(FileOpsError::Exists(_))
        ));
        assert!(matches!(
            rename(&dir.path().join("a.md"), "x/y.md"),
            Err(FileOpsError::BadName)
        ));
        for bad in [
            "", "  ", "a:b.md", "a*b.md", "a?.md", "CON", "con.md", "com1.txt", "name.",
        ] {
            assert!(
                matches!(validate_name(bad), Err(FileOpsError::BadName)),
                "{bad}"
            );
        }
        assert_eq!(validate_name(" 笔记 (2).md ").unwrap(), "笔记 (2).md");
        let renamed = rename(&dir.path().join("a.md"), "c.md").unwrap();
        assert!(renamed.exists());
    }

    #[test]
    fn metadata_round_trip_and_remap() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path();
        write(&vault.join("folder/note.md"), "");
        let mut meta = VaultMeta::load(vault);
        meta.update(vault, &vault.join("folder"), |entry| {
            entry.pinned = true;
            entry.folder_color = Some("蓝色".into());
        })
        .unwrap();
        meta.update(vault, &vault.join("folder/note.md"), |entry| {
            entry.tag = Some("红色".into());
        })
        .unwrap();
        let loaded = VaultMeta::load(vault);
        assert!(loaded.get(vault, &vault.join("folder")).pinned);
        assert_eq!(
            loaded
                .get(vault, &vault.join("folder/note.md"))
                .tag
                .as_deref(),
            Some("红色")
        );
        let mut loaded = loaded;
        loaded.remap(vault, &vault.join("folder"), Some(&vault.join("renamed")));
        assert!(loaded.get(vault, &vault.join("renamed")).pinned);
        assert_eq!(
            loaded
                .get(vault, &vault.join("renamed/note.md"))
                .tag
                .as_deref(),
            Some("红色")
        );
        loaded.remap(vault, &vault.join("renamed"), None);
        assert!(loaded.entries.is_empty());
    }

    #[test]
    fn favorite_and_tag_persist_for_nested_folder() {
        // Regression: right-click 收藏/标记 on a folder inside the
        // folder tab must persist under its vault-relative key and
        // read back, or the UI looks like the click did nothing.
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path();
        write(&vault.join("plan/resource/a.md"), "");
        let target = vault.join("plan/resource");
        let mut meta = VaultMeta::load(vault);
        meta.update(vault, &target, |entry| {
            entry.favorite = true;
            entry.tag = Some("红色".into());
            entry.folder_color = Some("绿色".into());
        })
        .unwrap();
        let loaded = VaultMeta::load(vault);
        let entry = loaded.get(vault, &target);
        assert!(entry.favorite);
        assert_eq!(entry.tag.as_deref(), Some("红色"));
        assert_eq!(entry.folder_color.as_deref(), Some("绿色"));
    }

    #[test]
    fn properties_count_and_format() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("a.md"), "12345");
        write(&dir.path().join("sub/b.md"), "123");
        let props = properties(dir.path());
        assert_eq!(props.files, 2);
        assert_eq!(props.folders, 1);
        assert_eq!(props.bytes, 8);
        assert_eq!(format_bytes(8), "8 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
    }

    #[test]
    fn copy_meta_clones_colour_and_children() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path();
        std::fs::create_dir_all(vault.join("src/inner")).unwrap();
        std::fs::create_dir_all(vault.join("dst")).unwrap();
        write(&vault.join("src/inner/note.md"), "x");
        let mut meta = VaultMeta::default();
        meta.update(vault, &vault.join("src"), |entry| {
            entry.folder_color = Some("蓝色".into());
            entry.pinned = true;
        })
        .unwrap();
        meta.update(vault, &vault.join("src/inner/note.md"), |entry| {
            entry.tag = Some("红色".into());
        })
        .unwrap();
        meta.copy_meta(vault, &vault.join("src"), &vault.join("dst"));
        let copied = meta.get(vault, &vault.join("dst"));
        assert_eq!(copied.folder_color.as_deref(), Some("蓝色"));
        assert!(copied.pinned);
        assert_eq!(
            meta.get(vault, &vault.join("dst/inner/note.md"))
                .tag
                .as_deref(),
            Some("红色")
        );
        // Source metadata is untouched.
        assert!(meta.get(vault, &vault.join("src")).pinned);
    }
}
