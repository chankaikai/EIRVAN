//! Pure logic for the assist tools: to-do summary （待办汇总）,
//! citation manager （引用库）, image compression sizing
//! （图片压缩）, night eye-care schedule （夜间护眼） and startup
//! session restore （启动恢复）. No files, no UI: the editor scans
//! the vault / settings and feeds text in here, so every rule is
//! unit-testable headlessly.

/// One Markdown task-list item: `- [ ] text` / `- [x] text`,
/// optionally carrying a due date written as `@2026-01-31` or
/// `📅 2026-01-31` anywhere in the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskItem {
    /// 1-based line number in the source text.
    pub line: usize,
    pub done: bool,
    /// Task text with the checkbox stripped (due marker kept, it
    /// is part of what the user wrote).
    pub text: String,
    /// `YYYY-MM-DD` due date when present and well-formed.
    pub due: Option<String>,
}

/// Extracts a `YYYY-MM-DD` date following `@` or `📅`.
fn due_date(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let marker_len = if bytes[index] == b'@' {
            1
        } else if text[index..].starts_with('📅') {
            '📅'.len_utf8()
        } else {
            index += text[index..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let rest = text[index + marker_len..].trim_start();
        let candidate: String = rest.chars().take(10).collect();
        if is_date(&candidate) {
            return Some(candidate);
        }
        index += marker_len;
    }
    None
}

/// Strict `YYYY-MM-DD` shape with sane month/day ranges.
pub fn is_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| value[range].chars().all(|c| c.is_ascii_digit());
    if !digits(0..4) || !digits(5..7) || !digits(8..10) {
        return false;
    }
    let month: u32 = value[5..7].parse().unwrap_or(0);
    let day: u32 = value[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// Parses every task-list item in a Markdown text. Indented items
/// and `*`/`+` bullets count; fenced code blocks do not (a task
/// shown in an example is not a task).
pub fn parse_tasks(text: &str) -> Vec<TaskItem> {
    let mut items = Vec::new();
    let mut in_fence = false;
    for (index, raw) in text.lines().enumerate() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        else {
            continue;
        };
        let (done, body) = if let Some(body) = rest.strip_prefix("[ ] ") {
            (false, body)
        } else if let Some(body) = rest
            .strip_prefix("[x] ")
            .or_else(|| rest.strip_prefix("[X] "))
        {
            (true, body)
        } else if rest == "[ ]" {
            (false, "")
        } else if rest == "[x]" || rest == "[X]" {
            (true, "")
        } else {
            continue;
        };
        let body = body.trim();
        if body.is_empty() {
            continue;
        }
        items.push(TaskItem {
            line: index + 1,
            done,
            text: body.to_owned(),
            due: due_date(body),
        });
    }
    items
}

/// Flips the checkbox on `line` (1-based) in `text`, preserving
/// indentation, bullet and line endings. `None` when that line is
/// not a task item (the file changed under us; never guess).
pub fn toggle_task_line(text: &str, line: usize) -> Option<String> {
    if line == 0 {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    for (index, part) in text.split_inclusive('\n').enumerate() {
        if index + 1 != line {
            out.push_str(part);
            continue;
        }
        let (body, ending) = if let Some(body) = part.strip_suffix("\r\n") {
            (body, "\r\n")
        } else if let Some(body) = part.strip_suffix('\n') {
            (body, "\n")
        } else {
            (part, "")
        };
        let flipped = flip_checkbox(body)?;
        out.push_str(&flipped);
        out.push_str(ending);
        found = true;
    }
    found.then_some(out)
}

fn flip_checkbox(line: &str) -> Option<String> {
    let indent_len = line.len() - line.trim_start().len();
    let (indent, rest) = line.split_at(indent_len);
    for bullet in ["- ", "* ", "+ "] {
        if let Some(after) = rest.strip_prefix(bullet) {
            if let Some(body) = after.strip_prefix("[ ]") {
                return Some(format!("{indent}{bullet}[x]{body}"));
            }
            if let Some(body) = after
                .strip_prefix("[x]")
                .or_else(|| after.strip_prefix("[X]"))
            {
                return Some(format!("{indent}{bullet}[ ]{body}"));
            }
            return None;
        }
    }
    None
}

/// Sort key for the summary: open before done, overdue first,
/// then due date, undated last. `today` is `YYYY-MM-DD`.
pub fn task_sort_key(item: &TaskItem, today: &str) -> (bool, bool, String) {
    let overdue = !item.done && item.due.as_deref().is_some_and(|due| due < today);
    (
        item.done,
        !overdue,
        item.due.clone().unwrap_or_else(|| "9999-99-99".to_owned()),
    )
}

/// One BibTeX entry, fields kept as written (braces stripped).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BibEntry {
    pub key: String,
    /// Entry type lowercased: article / book / inproceedings / …
    pub kind: String,
    pub author: String,
    pub title: String,
    pub year: String,
    /// Journal, booktitle or publisher — wherever it appeared.
    pub venue: String,
    pub pages: String,
}

/// Parses BibTeX text (`@article{key, author = {…}, …}`).
/// Brace-balanced values, quoted values and bare numbers are
/// understood; malformed entries are skipped, never fatal.
pub fn parse_bibtex(text: &str) -> Vec<BibEntry> {
    let mut entries = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '@' {
            index += 1;
            continue;
        }
        let Some((entry, next)) = parse_bib_entry(&chars, index) else {
            index += 1;
            continue;
        };
        if !entry.key.is_empty() && entry.kind != "comment" && entry.kind != "string" {
            entries.push(entry);
        }
        index = next.max(index + 1);
    }
    entries
}

fn parse_bib_entry(chars: &[char], start: usize) -> Option<(BibEntry, usize)> {
    let mut index = start + 1;
    let kind_start = index;
    while index < chars.len() && chars[index].is_ascii_alphabetic() {
        index += 1;
    }
    if index == kind_start {
        return None;
    }
    let kind: String = chars[kind_start..index]
        .iter()
        .collect::<String>()
        .to_ascii_lowercase();
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    if index >= chars.len() || chars[index] != '{' {
        return None;
    }
    index += 1;
    // Key runs to the first comma.
    let key_start = index;
    while index < chars.len() && chars[index] != ',' && chars[index] != '}' {
        index += 1;
    }
    let key: String = chars[key_start..index].iter().collect::<String>();
    let mut entry = BibEntry {
        key: key.trim().to_owned(),
        kind,
        ..BibEntry::default()
    };
    while index < chars.len() {
        // Skip separators between fields.
        while index < chars.len() && (chars[index].is_whitespace() || chars[index] == ',') {
            index += 1;
        }
        if index >= chars.len() {
            break;
        }
        if chars[index] == '}' {
            index += 1;
            break;
        }
        let name_start = index;
        while index < chars.len()
            && (chars[index].is_ascii_alphanumeric() || chars[index] == '_' || chars[index] == '-')
        {
            index += 1;
        }
        if index == name_start {
            index += 1;
            continue;
        }
        let name: String = chars[name_start..index]
            .iter()
            .collect::<String>()
            .to_ascii_lowercase();
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        if index >= chars.len() || chars[index] != '=' {
            continue;
        }
        index += 1;
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        let (value, next) = parse_bib_value(chars, index);
        index = next;
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        match name.as_str() {
            "author" => entry.author = value,
            "title" => entry.title = value,
            "year" => entry.year = value,
            "journal" | "booktitle" | "publisher" | "school" | "institution" => {
                if entry.venue.is_empty() {
                    entry.venue = value;
                }
            }
            "pages" => entry.pages = value.replace("--", "-"),
            _ => {}
        }
    }
    Some((entry, index))
}

/// One BibTeX field value: `{brace balanced}`, `"quoted"` or bare.
fn parse_bib_value(chars: &[char], start: usize) -> (String, usize) {
    if start >= chars.len() {
        return (String::new(), start);
    }
    match chars[start] {
        '{' => {
            let mut depth = 0usize;
            let mut index = start;
            let mut value = String::new();
            while index < chars.len() {
                match chars[index] {
                    '{' => {
                        depth += 1;
                        if depth > 1 {
                            value.push(chars[index]);
                        }
                    }
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return (value, index + 1);
                        }
                        value.push(chars[index]);
                    }
                    c => value.push(c),
                }
                index += 1;
            }
            (value, index)
        }
        '"' => {
            let mut index = start + 1;
            let mut value = String::new();
            while index < chars.len() && chars[index] != '"' {
                value.push(chars[index]);
                index += 1;
            }
            (value, (index + 1).min(chars.len()))
        }
        _ => {
            let mut index = start;
            let mut value = String::new();
            while index < chars.len() && chars[index] != ',' && chars[index] != '}' {
                value.push(chars[index]);
                index += 1;
            }
            (value.trim().to_owned(), index)
        }
    }
}

/// Citation keys used in a document: Pandoc style `[@key]`,
/// `[@a; @b]` and LaTeX `\cite{a,b}`, in first-use order.
///
/// Linear in the document length. The previous version called
/// `char_byte(text, index)` for *every* character to test for
/// `\cite{`, and `char_byte` walks `char_indices().nth(index)`
/// from the start — O(n^2) overall, on the UI thread when the
/// citation scan landed. A large open document froze the app
/// for seconds-to-minutes on clicking 引用库， even with an
/// empty library. Dedup is a HashSet for the same reason
/// (a document citing thousands of keys was O(cited^2)).
pub fn cited_keys(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut push = |key: &str, keys: &mut Vec<String>| {
        let key = key.trim();
        if !key.is_empty() && seen.insert(key.to_owned()) {
            keys.push(key.to_owned());
        }
    };
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '[' {
            // Pandoc bracket: collect @keys up to the closing ].
            let mut end = index + 1;
            let mut found = Vec::new();
            while end < chars.len() && chars[end] != ']' && chars[end] != '\n' {
                if chars[end] == '@' {
                    let mut stop = end + 1;
                    while stop < chars.len()
                        && (chars[stop].is_ascii_alphanumeric()
                            || matches!(chars[stop], '_' | '-' | ':' | '.'))
                    {
                        stop += 1;
                    }
                    if stop > end + 1 {
                        found.push(chars[end + 1..stop].iter().collect::<String>());
                    }
                    end = stop;
                } else {
                    end += 1;
                }
            }
            if end < chars.len() && chars[end] == ']' {
                for key in &found {
                    push(key, &mut keys);
                }
                index = end + 1;
                continue;
            }
            // No closing bracket on this line: no citation can
            // start inside it either, so skip the whole span
            // instead of rescanning it from every '['.
            index = end.max(index + 1);
            continue;
        }
        if chars[index..].starts_with(&['\\', 'c', 'i', 't', 'e', '{']) {
            let inner_start = index + 6;
            let mut end = inner_start;
            while end < chars.len() && chars[end] != '}' {
                end += 1;
            }
            let inner: String = chars[inner_start..end].iter().collect();
            for key in inner.split(',') {
                push(key, &mut keys);
            }
            index = end + 1;
            continue;
        }
        index += 1;
    }
    keys
}

/// Cited keys with no entry in the library, from an already
/// computed [`cited_keys`] list (callers that have it must not
/// rescan the document just to ask this).
pub fn missing_cited_keys(cited: &[String], entries: &[BibEntry]) -> Vec<String> {
    let known: std::collections::HashSet<&str> =
        entries.iter().map(|entry| entry.key.as_str()).collect();
    cited
        .iter()
        .filter(|key| !known.contains(key.as_str()))
        .cloned()
        .collect()
}

/// Keys cited in the document but missing from the library.
pub fn missing_citations(text: &str, entries: &[BibEntry]) -> Vec<String> {
    missing_cited_keys(&cited_keys(text), entries)
}

/// Document-type marker in the GB/T 7714 style: [J] journal,
/// [M] book, [C] conference, [D] thesis, [EB/OL] online, else [Z].
fn type_marker(kind: &str) -> &'static str {
    match kind {
        "article" => "[J]",
        "book" | "inbook" | "incollection" => "[M]",
        "inproceedings" | "conference" | "proceedings" => "[C]",
        "phdthesis" | "mastersthesis" | "thesis" => "[D]",
        "online" | "electronic" | "misc" => "[EB/OL]",
        _ => "[Z]",
    }
}

/// One formatted reference line: `[n] 作者. 标题[J]. 期刊, 年: 页.`
/// Missing fields are omitted rather than left as holes.
pub fn format_reference(entry: &BibEntry, number: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !entry.author.is_empty() {
        parts.push(entry.author.replace(" and ", ", "));
    }
    if !entry.title.is_empty() {
        parts.push(format!("{}{}", entry.title, type_marker(&entry.kind)));
    }
    let mut tail = String::new();
    if !entry.venue.is_empty() {
        tail.push_str(&entry.venue);
    }
    if !entry.year.is_empty() {
        if !tail.is_empty() {
            tail.push_str(", ");
        }
        tail.push_str(&entry.year);
    }
    if !entry.pages.is_empty() {
        if !tail.is_empty() {
            tail.push_str(": ");
        }
        tail.push_str(&entry.pages);
    }
    if !tail.is_empty() {
        parts.push(tail);
    }
    if parts.is_empty() {
        return format!("[{number}] {}", entry.key);
    }
    format!("[{number}] {}.", parts.join(". "))
}

/// Bibliography block for the entries cited in `text` (in
/// citation order); when nothing is cited yet, every entry.
/// Missing keys are listed as a warning comment at the end so
/// the user sees the hole instead of silently losing a reference.
pub fn bibliography(text: &str, entries: &[BibEntry], heading: &str) -> String {
    let cited = cited_keys(text);
    let chosen: Vec<&BibEntry> = if cited.is_empty() {
        entries.iter().collect()
    } else {
        let by_key: std::collections::HashMap<&str, &BibEntry> = entries
            .iter()
            .map(|entry| (entry.key.as_str(), entry))
            .collect();
        cited
            .iter()
            .filter_map(|key| by_key.get(key.as_str()).copied())
            .collect()
    };
    let mut out = format!("## {heading}\n\n");
    for (index, entry) in chosen.iter().enumerate() {
        out.push_str(&format_reference(entry, index + 1));
        out.push_str("\n\n");
    }
    let missing = missing_cited_keys(&cited, entries);
    if !missing.is_empty() {
        out.push_str(&format!("<!-- 缺少文献条目：{} -->\n", missing.join(", ")));
    }
    out
}

/// Image compression preset: longest edge cap (0 = keep size)
/// and JPEG quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompressPreset {
    pub max_edge: u32,
    pub quality: u8,
}

pub const COMPRESS_PRESETS: [CompressPreset; 4] = [
    CompressPreset {
        max_edge: 1920,
        quality: 85,
    },
    CompressPreset {
        max_edge: 1280,
        quality: 75,
    },
    CompressPreset {
        max_edge: 800,
        quality: 60,
    },
    CompressPreset {
        max_edge: 0,
        quality: 85,
    },
];

/// Dimensions after capping the longest edge, aspect preserved,
/// never upscaled, never zero.
pub fn scaled_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (width.max(1), height.max(1));
    }
    let longest = width.max(height);
    if max_edge == 0 || longest <= max_edge {
        return (width, height);
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let scaled = |value: u32| ((f64::from(value) * scale).round() as u32).max(1);
    (scaled(width), scaled(height))
}

/// Output file name for a compressed image: `photo-compressed.jpg`.
pub fn compressed_file_name(file_name: &str, extension: &str) -> String {
    let stem = file_name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .filter(|stem| !stem.is_empty())
        .unwrap_or(file_name);
    format!("{stem}-compressed.{extension}")
}

/// Whether the warm night overlay should be on: manual switch
/// plus optional schedule (`start`..`end` local hours, wrapping
/// past midnight; equal start/end means all day).
pub fn night_active(enabled: bool, auto: bool, hour: u8, start: u8, end: u8) -> bool {
    if !enabled {
        return false;
    }
    if !auto {
        return true;
    }
    let (hour, start, end) = (hour % 24, start % 24, end % 24);
    if start == end {
        return true;
    }
    if start < end {
        (start..end).contains(&hour)
    } else {
        hour >= start || hour < end
    }
}

/// Warm-overlay opacity for a 0..=1 strength setting: gentle at
/// the bottom, clearly amber at the top, NaN-proof.
pub fn night_tint_alpha(strength: f32) -> f32 {
    let strength = if strength.is_finite() {
        strength.clamp(0., 1.)
    } else {
        0.5
    };
    0.06 + strength * 0.30
}

/// Cleans a saved restore list: blanks and duplicates dropped
/// (first occurrence wins), capped, and the active index remapped
/// onto the surviving entries (clamped to the last one).
pub fn sanitize_restore(paths: &[String], active: usize, cap: usize) -> (Vec<String>, usize) {
    let mut kept: Vec<String> = Vec::new();
    let mut kept_active = 0usize;
    for (index, path) in paths.iter().enumerate() {
        let path = path.trim();
        if path.is_empty() || kept.iter().any(|held| held == path) {
            continue;
        }
        if kept.len() >= cap {
            break;
        }
        if index == active {
            kept_active = kept.len();
        }
        kept.push(path.to_owned());
    }
    if kept.is_empty() {
        return (kept, 0);
    }
    (kept.clone(), kept_active.min(kept.len() - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_parse_with_due_and_fences_skipped() {
        let text = "# 计划\n- [ ] 写周报 @2026-01-02\n  - [x] 交作业 📅 2026-01-01\n```\n- [ ] 示例不算\n```\n* [ ] 买菜\n- 普通列表\n- [ ] \n";
        let items = parse_tasks(text);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].line, 2);
        assert_eq!(items[0].due.as_deref(), Some("2026-01-02"));
        assert!(items[1].done);
        assert_eq!(items[1].due.as_deref(), Some("2026-01-01"));
        assert_eq!(items[2].text, "买菜");
        assert_eq!(items[2].due, None);
    }

    #[test]
    fn toggle_task_line_flips_and_preserves_shape() {
        let text = "a\r\n  - [ ] 写周报\r\n- [x] 交作业\n";
        let once = toggle_task_line(text, 2).expect("task line");
        assert_eq!(once, "a\r\n  - [x] 写周报\r\n- [x] 交作业\n");
        let twice = toggle_task_line(&once, 2).expect("task line");
        assert_eq!(twice, text);
        assert_eq!(toggle_task_line(text, 1), None);
        assert_eq!(toggle_task_line(text, 99), None);
        assert_eq!(toggle_task_line(text, 0), None);
    }

    #[test]
    fn task_sort_puts_overdue_open_first() {
        let today = "2026-01-10";
        let mut items = parse_tasks(
            "- [x] 完成 @2026-01-01\n- [ ] 无日期\n- [ ] 将来 @2026-02-01\n- [ ] 逾期 @2026-01-05\n",
        );
        items.sort_by_key(|item| task_sort_key(item, today));
        let order: Vec<&str> = items.iter().map(|item| item.text.as_str()).collect();
        assert_eq!(order[0], "逾期 @2026-01-05");
        assert_eq!(order[1], "将来 @2026-02-01");
        assert_eq!(order[2], "无日期");
        assert!(order[3].starts_with("完成"));
    }

    const BIB: &str = "@article{wang2024,\n  author = {王小明 and 李华},\n  title = {一种{嵌套}标题},\n  journal = \"计算机学报\",\n  year = 2024,\n  pages = {1--10}\n}\n@book{knuth,\n  author = {Knuth, Donald},\n  title = {The Art of Computer Programming},\n  publisher = {Addison-Wesley},\n  year = {1968}\n}\n@comment{忽略我}\n";

    #[test]
    fn bibtex_parses_entries_and_fields() {
        let entries = parse_bibtex(BIB);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].key, "wang2024");
        assert_eq!(entries[0].title, "一种{嵌套}标题");
        assert_eq!(entries[0].venue, "计算机学报");
        assert_eq!(entries[0].year, "2024");
        assert_eq!(entries[0].pages, "1-10");
        assert_eq!(entries[1].kind, "book");
    }

    #[test]
    fn citations_found_in_pandoc_and_latex_forms() {
        let text = "见 [@wang2024] 与 [@knuth; @wang2024]，另 \\cite{knuth,missing1}。";
        assert_eq!(cited_keys(text), vec!["wang2024", "knuth", "missing1"]);
        let entries = parse_bibtex(BIB);
        assert_eq!(missing_citations(text, &entries), vec!["missing1"]);
    }

    #[test]
    fn cited_keys_stays_linear_on_a_large_document() {
        // Regression for the 引用库 freeze: per-character
        // `char_byte` made this O(n^2); at this size the old
        // code needs ~10^10 steps and effectively hangs,
        // the linear scan finishes instantly.
        let paragraph = "正文 [链接](https://example.com) 与 [@wang2024]，\
                         还有 \\cite{knuth} 和没闭合的 [括号\n";
        let text = paragraph.repeat(4000);
        assert!(text.chars().count() > 200_000);
        assert_eq!(cited_keys(&text), vec!["wang2024", "knuth"]);
        // Bracket soup without closers must not rescan either.
        let soup = "[".repeat(200_000);
        assert!(cited_keys(&soup).is_empty());
    }

    #[test]
    fn bibliography_formats_cited_in_order_with_missing_note() {
        let entries = parse_bibtex(BIB);
        let out = bibliography("[@knuth] [@wang2024] [@nope]", &entries, "参考文献");
        assert!(out.starts_with("## 参考文献\n\n[1] Knuth, Donald."));
        assert!(out.contains("[M]. Addison-Wesley, 1968."));
        assert!(out.contains("[2] 王小明, 李华. 一种{嵌套}标题[J]. 计算机学报, 2024: 1-10."));
        assert!(out.contains("缺少文献条目：nope"));
        // Nothing cited: whole library.
        let all = bibliography("正文", &entries, "参考文献");
        assert!(all.contains("[1]") && all.contains("[2]"));
    }

    #[test]
    fn scaled_dimensions_caps_longest_edge() {
        assert_eq!(scaled_dimensions(4000, 3000, 1920), (1920, 1440));
        assert_eq!(scaled_dimensions(800, 600, 1920), (800, 600));
        assert_eq!(scaled_dimensions(800, 600, 0), (800, 600));
        assert_eq!(scaled_dimensions(10000, 10, 800), (800, 1));
        assert_eq!(compressed_file_name("a.b.png", "jpg"), "a.b-compressed.jpg");
        assert_eq!(compressed_file_name("photo", "png"), "photo-compressed.png");
    }

    #[test]
    fn night_schedule_wraps_midnight() {
        assert!(!night_active(false, false, 22, 19, 7));
        assert!(night_active(true, false, 12, 19, 7));
        assert!(night_active(true, true, 22, 19, 7));
        assert!(night_active(true, true, 3, 19, 7));
        assert!(!night_active(true, true, 12, 19, 7));
        assert!(night_active(true, true, 12, 0, 0));
        assert!((night_tint_alpha(f32::NAN) - 0.21).abs() < 0.001);
        assert!(night_tint_alpha(1.) > night_tint_alpha(0.));
    }

    #[test]
    fn sanitize_restore_dedupes_caps_and_remaps_active() {
        let paths: Vec<String> = ["a.md", "", "b.md", "a.md", "c.md", "d.md"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (kept, active) = sanitize_restore(&paths, 4, 3);
        assert_eq!(kept, vec!["a.md", "b.md", "c.md"]);
        assert_eq!(active, 2);
        let (kept, active) = sanitize_restore(&[], 5, 3);
        assert!(kept.is_empty() && active == 0);
    }
}
