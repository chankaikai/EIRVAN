//! Workspace-plus pure logic: dark-mode schedule, font files,
//! keybinding overrides, workspace snapshots and the notification
//! centre store. Pure functions and plain data only — the editor
//! view owns rendering and dispatch, so everything here is
//! unit-testable without GPUI. Print pagination lives in
//! `eirvan_document::print` (it is document logic, not settings).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use eirvan_i18n::t;

// ---- 深色定时 (dark schedule) ----

/// Whether the dark period is active at `hour` (0..=23) for a
/// schedule that starts dark at `start` and returns to light at
/// `end`. Wraps past midnight (19 -> 7); `start == end` means the
/// whole day is one period and counts as dark, matching the
/// night-eye rule so both schedules read the same way.
pub fn dark_active(hour: u8, start: u8, end: u8) -> bool {
    let hour = hour % 24;
    let start = start % 24;
    let end = end % 24;
    if start == end {
        return true;
    }
    if start < end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}

/// The theme id a schedule wants right now, or `None` when the
/// schedule is off (the manually picked theme stands).
pub fn scheduled_theme_id(
    enabled: bool,
    hour: u8,
    start: u8,
    end: u8,
    light_theme: &str,
    dark_theme: &str,
) -> Option<String> {
    if !enabled {
        return None;
    }
    Some(
        if dark_active(hour, start, end) {
            dark_theme
        } else {
            light_theme
        }
        .to_owned(),
    )
}

// ---- 字体 (font manager) ----

/// Font file extensions the manager accepts for import. GPUI's
/// text system registers TTF/OTF data; TTC collections are
/// accepted too and every face inside becomes available.
pub fn font_file_extension(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    for ext in ["ttf", "otf", "ttc"] {
        if lower.ends_with(&format!(".{ext}")) {
            return Some(match ext {
                "ttf" => "ttf",
                "otf" => "otf",
                _ => "ttc",
            });
        }
    }
    None
}

/// Sniffs font data by magic bytes, never by file name alone:
/// TrueType (`00 01 00 00` / `true`), OpenType (`OTTO`) and
/// TrueType Collection (`ttcf`). Returns the canonical extension.
pub fn font_data_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 4 {
        return None;
    }
    match &bytes[..4] {
        [0, 1, 0, 0] | b"true" => Some("ttf"),
        b"OTTO" => Some("otf"),
        b"ttcf" => Some("ttc"),
        _ => None,
    }
}

/// Folder imported fonts are copied into, beside settings.json so
/// user-data export packs them.
pub fn fonts_dir() -> PathBuf {
    crate::user_data_dir().join("fonts")
}

/// Full path of an imported font by file name, reduced to its
/// file-name component so a hand-edited settings file cannot
/// point outside the fonts folder.
pub fn imported_font_path(name: &str) -> PathBuf {
    let file = Path::new(name)
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    fonts_dir().join(file)
}

/// Families present in `after` but not in `before` — what an
/// `add_fonts` call actually registered, used to name an imported
/// font file in the manager. Sorted, deduplicated.
pub fn new_font_families(before: &[String], after: &[String]) -> Vec<String> {
    let mut out: Vec<String> = after
        .iter()
        .filter(|name| !before.contains(name))
        .cloned()
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

// ---- 快捷键自定义 (keybindings) ----

/// Normalizes a recorded keystroke into GPUI keymap syntax
/// (`ctrl-alt-shift-k`): modifiers in ctrl/alt/shift/platform
/// order, key lower-cased. Returns `None` for a bare modifier, an
/// empty key, or a plain printable key with no modifier (typing
/// must never be hijacked; function keys may stand alone).
pub fn normalize_keystroke(
    ctrl: bool,
    alt: bool,
    shift: bool,
    platform: bool,
    key: &str,
) -> Option<String> {
    let key = key.trim().to_ascii_lowercase();
    if key.is_empty()
        || matches!(
            key.as_str(),
            "control" | "ctrl" | "alt" | "shift" | "platform" | "meta" | "super" | "win"
        )
    {
        return None;
    }
    let function_key =
        key.len() >= 2 && key.starts_with('f') && key[1..].chars().all(|c| c.is_ascii_digit());
    if !ctrl && !alt && !platform && !function_key {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        parts.push("ctrl");
    }
    if alt {
        parts.push("alt");
    }
    if shift {
        parts.push("shift");
    }
    if platform {
        parts.push("platform");
    }
    let mut out = parts.join("-");
    if !out.is_empty() {
        out.push('-');
    }
    out.push_str(&key);
    Some(out)
}

/// Human label for a stored keystroke (`ctrl-alt-shift-k` ->
/// `Ctrl+Alt+Shift+K`). Empty means the action is disabled.
pub fn keystroke_label(keystroke: &str) -> String {
    if keystroke.is_empty() {
        return t("已禁用").to_owned();
    }
    keystroke
        .split('-')
        .map(|part| match part {
            "ctrl" => "Ctrl".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "platform" => "Win".to_owned(),
            other if other.len() == 1 => other.to_ascii_uppercase(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Effective keystroke for one action: the user's override when
/// present (empty string = disabled), else the built-in default.
pub fn effective_keystroke<'a>(
    overrides: &'a [(String, String)],
    action_id: &str,
    default: &'a str,
) -> &'a str {
    overrides
        .iter()
        .find(|(id, _)| id == action_id)
        .map(|(_, key)| key.as_str())
        .unwrap_or(default)
}

/// Which other action already uses `keystroke` effectively, if
/// any — recording a conflicting combo is refused with the
/// owner's name instead of silently stealing it.
pub fn keystroke_conflict<'a>(
    overrides: &[(String, String)],
    catalog: &[(&str, &'a str, &str)],
    action_id: &str,
    keystroke: &str,
) -> Option<&'a str> {
    if keystroke.is_empty() {
        return None;
    }
    catalog.iter().find_map(|(id, label, default)| {
        if *id == action_id {
            return None;
        }
        (effective_keystroke(overrides, id, default) == keystroke).then_some(*label)
    })
}

/// Sets or clears one override in place: `Some(key)` records it
/// (empty key disables the action), `None` removes the override
/// so the default stands again.
pub fn set_keybinding_override(
    overrides: &mut Vec<(String, String)>,
    action_id: &str,
    keystroke: Option<&str>,
) {
    overrides.retain(|(id, _)| id != action_id);
    if let Some(key) = keystroke {
        overrides.push((action_id.to_owned(), key.to_owned()));
    }
}

// ---- 工作区快照 (workspace snapshots) ----

/// One named workspace snapshot: the dock layout (the same
/// versioned layout JSON the layout file uses), the open file
/// tabs and which one was active, and the vault folder. Document
/// contents are never copied — restoring reopens the files, and
/// unsaved buffers in the current window are left alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSnapshot {
    pub name: String,
    /// Unix seconds when captured (or last overwritten).
    pub created_at: i64,
    /// Versioned layout JSON (`LayoutFile::to_json`).
    pub layout_json: String,
    /// Open file-tab paths in tab order (untitled tabs skipped).
    pub tabs: Vec<String>,
    /// Path of the active tab, when it had one.
    pub active_tab: String,
    /// Vault folder open at capture time (empty = none).
    pub vault: String,
}

/// All snapshots, newest first, capped so the file stays small.
pub const MAX_SNAPSHOTS: usize = 30;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapshotStore {
    pub version: u32,
    pub snapshots: Vec<WorkspaceSnapshot>,
}

impl SnapshotStore {
    /// Inserts or overwrites by name (same name = update in
    /// place, moved to the front), capped at [`MAX_SNAPSHOTS`].
    pub fn upsert(&mut self, snapshot: WorkspaceSnapshot) {
        self.snapshots.retain(|held| held.name != snapshot.name);
        self.snapshots.insert(0, snapshot);
        self.snapshots.truncate(MAX_SNAPSHOTS);
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.snapshots.len();
        self.snapshots.retain(|held| held.name != name);
        self.snapshots.len() != before
    }

    pub fn get(&self, name: &str) -> Option<&WorkspaceSnapshot> {
        self.snapshots.iter().find(|held| held.name == name)
    }
}

/// Snapshot file beside settings.json, so user-data export packs
/// it with the layout it references.
pub fn snapshots_path() -> PathBuf {
    crate::user_data_dir().join("snapshots.json")
}

pub fn load_snapshots() -> SnapshotStore {
    let Ok(text) = std::fs::read_to_string(snapshots_path()) else {
        return SnapshotStore {
            version: 1,
            snapshots: Vec::new(),
        };
    };
    let mut store: SnapshotStore = serde_json::from_str(&text).unwrap_or_default();
    store.snapshots.retain(|held| !held.name.trim().is_empty());
    store.snapshots.truncate(MAX_SNAPSHOTS);
    store
}

pub fn save_snapshots(store: &SnapshotStore) -> Result<(), String> {
    let path = snapshots_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(store).map_err(|error| error.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|error| error.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|error| error.to_string())
}

// ---- 通知中心 (notification centre) ----

/// One recorded notification: a status-bar report kept for later
/// reading. Session memory only — a restart starts clean, like
/// the clipboard history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub id: u64,
    /// Unix seconds when recorded.
    pub at: i64,
    pub text: String,
    /// Looks like a failure (失败/错误/无法…): shown with a red
    /// marker and kept even in errors-only mode.
    pub error: bool,
    pub read: bool,
}

/// Whether a report text reads as a failure. Deliberately a
/// small keyword list over our own status copy, not a classifier.
pub fn looks_like_error(text: &str) -> bool {
    [
        "失败",
        "错误",
        "无法",
        "不能",
        "已被远程关闭",
        "需要先",
        "没有权限",
        "找不到",
    ]
    .iter()
    .any(|word| text.contains(word))
}

/// Bounded notification list, newest first. Consecutive identical
/// reports collapse into one entry (auto-save ticks, repeated
/// polls) with the timestamp refreshed.
#[derive(Clone, Debug, Default)]
pub struct NotificationStore {
    pub items: Vec<Notification>,
    next_id: u64,
}

pub const MAX_NOTIFICATIONS: usize = 100;

impl NotificationStore {
    /// Records one report. Returns false when it collapsed into
    /// the previous identical entry.
    pub fn push(&mut self, text: &str, at: i64) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        if let Some(first) = self.items.first_mut()
            && first.text == text
        {
            first.at = at;
            return false;
        }
        self.next_id += 1;
        self.items.insert(
            0,
            Notification {
                id: self.next_id,
                at,
                text: text.to_owned(),
                error: looks_like_error(text),
                read: false,
            },
        );
        self.items.truncate(MAX_NOTIFICATIONS);
        true
    }

    pub fn unread(&self) -> usize {
        self.items.iter().filter(|item| !item.read).count()
    }

    pub fn mark_all_read(&mut self) {
        for item in &mut self.items {
            item.read = true;
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|item| item.id != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_schedule_wraps_midnight() {
        assert!(dark_active(19, 19, 7));
        assert!(dark_active(23, 19, 7));
        assert!(dark_active(3, 19, 7));
        assert!(!dark_active(7, 19, 7));
        assert!(!dark_active(12, 19, 7));
        // Same-day window and degenerate all-dark window.
        assert!(dark_active(10, 9, 17));
        assert!(!dark_active(20, 9, 17));
        assert!(dark_active(12, 0, 0));
        assert_eq!(
            scheduled_theme_id(true, 22, 19, 7, "light", "dark").as_deref(),
            Some("dark")
        );
        assert_eq!(
            scheduled_theme_id(true, 10, 19, 7, "light", "dark").as_deref(),
            Some("light")
        );
        assert_eq!(scheduled_theme_id(false, 22, 19, 7, "light", "dark"), None);
    }

    #[test]
    fn font_files_are_sniffed_by_magic() {
        assert_eq!(font_file_extension("A.TTF"), Some("ttf"));
        assert_eq!(font_file_extension("a.otf"), Some("otf"));
        assert_eq!(font_file_extension("a.woff2"), None);
        assert_eq!(font_data_extension(&[0, 1, 0, 0, 9]), Some("ttf"));
        assert_eq!(font_data_extension(b"OTTOxxxx"), Some("otf"));
        assert_eq!(font_data_extension(b"ttcfxxxx"), Some("ttc"));
        assert_eq!(font_data_extension(b"not a font"), None);
        assert_eq!(font_data_extension(&[0, 1]), None);
        let before = vec!["Arial".to_owned()];
        let after = vec!["Arial".to_owned(), "Zed".to_owned(), "Zed".to_owned()];
        assert_eq!(new_font_families(&before, &after), vec!["Zed".to_owned()]);
    }

    #[test]
    fn keystrokes_normalize_and_conflicts_are_found() {
        assert_eq!(
            normalize_keystroke(true, true, true, false, "K").as_deref(),
            Some("ctrl-alt-shift-k")
        );
        assert_eq!(
            normalize_keystroke(false, false, false, false, "f5").as_deref(),
            Some("f5")
        );
        // Plain typing and bare modifiers never bind.
        assert_eq!(normalize_keystroke(false, false, true, false, "k"), None);
        assert_eq!(
            normalize_keystroke(true, false, false, false, "control"),
            None
        );
        assert_eq!(normalize_keystroke(true, false, false, false, ""), None);
        assert_eq!(keystroke_label("ctrl-alt-shift-k"), "Ctrl+Alt+Shift+K");
        assert_eq!(keystroke_label("f5"), "F5");

        let catalog: &[(&str, &str, &str)] =
            &[("new", "新建", "ctrl-n"), ("open", "打开", "ctrl-o")];
        let mut overrides = Vec::new();
        assert_eq!(effective_keystroke(&overrides, "new", "ctrl-n"), "ctrl-n");
        assert_eq!(
            keystroke_conflict(&overrides, catalog, "open", "ctrl-n"),
            Some("新建")
        );
        set_keybinding_override(&mut overrides, "new", Some("ctrl-alt-n"));
        assert_eq!(
            effective_keystroke(&overrides, "new", "ctrl-n"),
            "ctrl-alt-n"
        );
        // The freed default no longer conflicts.
        assert_eq!(
            keystroke_conflict(&overrides, catalog, "open", "ctrl-n"),
            None
        );
        set_keybinding_override(&mut overrides, "new", Some(""));
        assert_eq!(effective_keystroke(&overrides, "new", "ctrl-n"), "");
        set_keybinding_override(&mut overrides, "new", None);
        assert_eq!(effective_keystroke(&overrides, "new", "ctrl-n"), "ctrl-n");
    }

    #[test]
    fn snapshots_upsert_overwrite_and_cap() {
        let mut store = SnapshotStore {
            version: 1,
            snapshots: Vec::new(),
        };
        let snap = |name: &str| WorkspaceSnapshot {
            name: name.to_owned(),
            ..Default::default()
        };
        store.upsert(snap("写作"));
        store.upsert(snap("审稿"));
        store.upsert(snap("写作"));
        assert_eq!(store.snapshots.len(), 2);
        assert_eq!(store.snapshots[0].name, "写作");
        assert!(store.remove("审稿"));
        assert!(!store.remove("审稿"));
        for index in 0..40 {
            store.upsert(snap(&format!("s{index}")));
        }
        assert_eq!(store.snapshots.len(), MAX_SNAPSHOTS);
        // Round-trips through JSON.
        let text = serde_json::to_string(&store).unwrap();
        assert_eq!(serde_json::from_str::<SnapshotStore>(&text).unwrap(), store);
    }

    #[test]
    fn notifications_dedupe_cap_and_track_unread() {
        let mut store = NotificationStore::default();
        assert!(store.push("已保存", 100));
        assert!(!store.push("已保存", 101));
        assert_eq!(store.items.len(), 1);
        assert_eq!(store.items[0].at, 101);
        assert!(store.push("保存失败：磁盘满", 102));
        assert!(store.items[0].error);
        assert_eq!(store.unread(), 2);
        store.mark_all_read();
        assert_eq!(store.unread(), 0);
        for index in 0..150 {
            store.push(&format!("n{index}"), 200 + index);
        }
        assert_eq!(store.items.len(), MAX_NOTIFICATIONS);
        let id = store.items[0].id;
        store.remove(id);
        assert_eq!(store.items.len(), MAX_NOTIFICATIONS - 1);
        store.clear();
        assert!(store.items.is_empty());
        assert!(looks_like_error("该功能已被远程关闭"));
        assert!(!looks_like_error("已自动保存"));
    }
}
