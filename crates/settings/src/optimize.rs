//! Optimization-pass pure logic （设置重做 + 优化批）: human-readable
//! error wording, auto-save timing, settings-search matching and the
//! performance-panel estimates. Pure functions only — the editor view
//! owns rendering and dispatch, so everything here is unit-testable
//! without GPUI.

use eirvan_i18n::t;

/// Turns a raw OS/library error string into a sentence a person can
/// act on: what happened, the likely cause, and what to try. The raw
/// text is kept in parentheses at the end so bug reports still carry
/// the exact failure. Unknown errors pass through unchanged (never
/// invent a cause we do not know).
pub fn human_error(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let friendly = if lower.contains("permission denied")
        || lower.contains("access is denied")
        || lower.contains("os error 5")
        || lower.contains("os error 13")
    {
        Some(t(
            "没有权限操作这个文件。可能是文件被设为只读，或所在文件夹不允许写入；换个位置保存，或检查文件属性后重试。",
        ))
    } else if lower.contains("no such file")
        || lower.contains("not found")
        || lower.contains("os error 2")
        || lower.contains("os error 3")
    {
        Some(t(
            "找不到这个文件或文件夹，可能已被移动、改名或删除。刷新文档库后重新打开试试。",
        ))
    } else if lower.contains("already exists") || lower.contains("os error 17") {
        Some(t(
            "同名的文件已经存在。换个名字，或先处理掉已有的那个文件再重试。",
        ))
    } else if lower.contains("no space")
        || lower.contains("disk full")
        || lower.contains("os error 28")
        || lower.contains("os error 112")
    {
        Some(t(
            "磁盘空间不够了。清理一些空间后重试，你的修改还保留在编辑器里。",
        ))
    } else if lower.contains("being used by another")
        || lower.contains("sharing violation")
        || lower.contains("os error 32")
        || lower.contains("locked")
    {
        Some(t(
            "这个文件正被其他程序占用。关掉占用它的程序（或等它释放）后重试。",
        ))
    } else if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("connection")
        || lower.contains("network")
        || lower.contains("dns")
    {
        Some(t("网络连接出了问题。检查网络后重试；本地文档不受影响。"))
    } else if lower.contains("invalid data")
        || lower.contains("invalid utf-8")
        || lower.contains("expected value")
        || lower.contains("eof while parsing")
    {
        Some(t(
            "这个文件的内容格式不对或已损坏，无法读取。确认选对了文件，或从备份恢复。",
        ))
    } else if lower.contains("read-only") || lower.contains("readonly") {
        Some(t(
            "这个文件是只读的，无法写入。用「另存为」存到别处，或取消文件的只读属性。",
        ))
    } else {
        None
    };
    match friendly {
        Some(text) => format!("{text}（{raw}）"),
        None => raw.to_owned(),
    }
}

/// Whether an auto-save pass is due: enabled, at least one dirty
/// document that has a path, and the interval has elapsed since the
/// last pass (or no pass has run yet).
pub fn auto_save_due(
    enabled: bool,
    interval_secs: u32,
    secs_since_last: Option<u64>,
    dirty_with_path: usize,
) -> bool {
    if !enabled || dirty_with_path == 0 {
        return false;
    }
    match secs_since_last {
        None => true,
        Some(elapsed) => elapsed >= u64::from(interval_secs.max(5)),
    }
}

/// Settings-page search match: the query (already lower-cased and
/// trimmed by the caller, empty matches everything) must appear in
/// the section title or its Chinese/English keyword string. Every
/// whitespace-separated token must match, so "theme dark" narrows.
pub fn settings_search_matches(query: &str, title: &str, keywords: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let haystack = format!("{} {}", title.to_lowercase(), keywords.to_lowercase());
    query
        .split_whitespace()
        .all(|token| haystack.contains(token))
}

/// Rough resident-memory estimate for the performance panel, in
/// bytes: open document text plus cached directory listings and
/// thumbnails. Deliberately labelled an estimate in the UI — it
/// counts what the app itself holds, not GPU/driver allocations.
pub fn memory_estimate_bytes(
    document_text_bytes: usize,
    tree_cache_entries: usize,
    thumbnail_count: usize,
    image_count: usize,
) -> usize {
    // A DirEntry (path + name + metadata) is a few hundred bytes;
    // a decoded thumbnail/image is budgeted at 256 KiB each.
    document_text_bytes
        + tree_cache_entries.saturating_mul(320)
        + (thumbnail_count + image_count).saturating_mul(256 * 1024)
}

/// Human byte size for the performance panel (B / KB / MB / GB).
pub fn format_bytes(bytes: usize) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Frame-rate from the smoothed frame interval; 0 when unknown.
pub fn fps_from_frame_ms(frame_ms: f32) -> f32 {
    if frame_ms.is_finite() && frame_ms > 0.0 {
        1000.0 / frame_ms
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_error_maps_known_failures_and_keeps_raw() {
        let text = human_error("Permission denied (os error 13)");
        assert!(text.contains("没有权限"));
        assert!(text.contains("os error 13"));
        assert!(human_error("No such file or directory").contains("找不到"));
        assert!(human_error("connection timed out").contains("网络"));
        // Unknown errors pass through untouched.
        assert_eq!(human_error("something odd"), "something odd");
    }

    #[test]
    fn auto_save_due_respects_switch_dirty_and_interval() {
        assert!(auto_save_due(true, 30, None, 1));
        assert!(!auto_save_due(false, 30, None, 1));
        assert!(!auto_save_due(true, 30, None, 0));
        assert!(!auto_save_due(true, 30, Some(29), 2));
        assert!(auto_save_due(true, 30, Some(30), 2));
        // A hand-edited tiny interval is floored, never a busy loop.
        assert!(!auto_save_due(true, 0, Some(4), 1));
        assert!(auto_save_due(true, 0, Some(5), 1));
    }

    #[test]
    fn settings_search_matches_title_and_keywords() {
        assert!(settings_search_matches("", "界面", "theme"));
        assert!(settings_search_matches("theme", "界面", "theme language"));
        assert!(settings_search_matches(
            "主题 深色",
            "主题商店",
            "主题 深色 theme"
        ));
        assert!(!settings_search_matches(
            "theme dark",
            "界面",
            "theme language"
        ));
        assert!(!settings_search_matches("xyz", "界面", "theme"));
    }

    #[test]
    fn memory_estimate_and_formatting() {
        assert_eq!(memory_estimate_bytes(1000, 0, 0, 0), 1000);
        assert!(memory_estimate_bytes(0, 10, 2, 0) > 500 * 1024);
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
        assert!((fps_from_frame_ms(16.7) - 59.9).abs() < 0.2);
        assert_eq!(fps_from_frame_ms(0.0), 0.0);
    }
}
