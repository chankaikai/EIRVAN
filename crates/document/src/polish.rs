//! Detail-polish pure logic: pinyin-initial search, Excel/TSV paste
//! conversion, huge-file classification, dropped-file Markdown and
//! a small throttle decision helper. No UI, no filesystem.

/// GB2312 level-1 hanzi are sorted by pinyin, so the first code of
/// each initial partitions the range 0xB0A1..=0xD7F9. Boundaries are
/// the codes of 啊芭擦搭蛾发噶哈击喀拉妈拿哦啪七然撒他挖西压匝
/// (verified against the GB2312 table); a handful of characters at
/// a boundary may take the neighbouring initial, which only affects
/// initial-letter search recall for those characters.
const PINYIN_BOUNDS: &[(u16, u8)] = &[
    (0xB0A1, b'a'),
    (0xB0C5, b'b'),
    (0xB2C1, b'c'),
    (0xB4EE, b'd'),
    (0xB6EA, b'e'),
    (0xB7A2, b'f'),
    (0xB8C1, b'g'),
    (0xB9FE, b'h'),
    (0xBBF7, b'j'),
    (0xBFA6, b'k'),
    (0xC0AC, b'l'),
    (0xC2E8, b'm'),
    (0xC4C3, b'n'),
    (0xC5B6, b'o'),
    (0xC5BE, b'p'),
    (0xC6DA, b'q'),
    (0xC8BB, b'r'),
    (0xC8F6, b's'),
    (0xCBFA, b't'),
    (0xCDDA, b'w'),
    (0xCEF4, b'x'),
    (0xD1B9, b'y'),
    (0xD4D1, b'z'),
];

/// Common characters outside GB2312 level 1 (or polyphonic with a
/// dominant reading in file/tool names) mapped by hand.
fn pinyin_override(ch: char) -> Option<u8> {
    Some(match ch {
        '档' => b'd',
        '册' => b'c',
        '签' => b'q',
        '录' => b'l',
        '盘' => b'p',
        '链' => b'l',
        '键' => b'j',
        '辑' => b'j',
        '贴' => b't',
        '缩' => b's',
        '览' | '蓝' => b'l',
        _ => return None,
    })
}

/// Pinyin initial (a-z, no i/u/v initials exist) for a hanzi, or
/// `None` for non-hanzi / characters outside the covered table.
pub fn pinyin_initial(ch: char) -> Option<char> {
    if let Some(initial) = pinyin_override(ch) {
        return Some(initial as char);
    }
    let mut buf = [0u8; 4];
    let encoded = encoding_rs::GB18030.encode(ch.encode_utf8(&mut buf)).0;
    if encoded.len() != 2 {
        return None;
    }
    let code = u16::from_be_bytes([encoded[0], encoded[1]]);
    if !(0xB0A1..=0xD7F9).contains(&code) {
        return None;
    }
    PINYIN_BOUNDS
        .iter()
        .rev()
        .find(|(bound, _)| code >= *bound)
        .map(|(_, initial)| *initial as char)
}

/// Initials string for mixed text: hanzi become their pinyin
/// initial, ASCII alphanumerics stay (lower-cased), everything else
/// is dropped. `"中文搜索 v2"` -> `"zwssv2"`.
pub fn pinyin_initials(text: &str) -> String {
    text.chars()
        .filter_map(|ch| {
            if ch.is_ascii_alphanumeric() {
                Some(ch.to_ascii_lowercase())
            } else {
                pinyin_initial(ch)
            }
        })
        .collect()
}

/// Search match with pinyin-initial support: the (trimmed,
/// lower-cased) query matches when it appears in the haystack, or
/// when it is all ASCII letters/digits and appears in the
/// haystack's pinyin initials. Every whitespace token must match.
pub fn search_matches_pinyin(query: &str, haystack: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let lower = haystack.to_lowercase();
    let initials = pinyin_initials(haystack);
    query.split_whitespace().all(|token| {
        lower.contains(token)
            || (token.bytes().all(|b| b.is_ascii_alphanumeric()) && initials.contains(token))
    })
}

/// Converts clipboard tabular text (Excel/WPS copy = TSV, also
/// plain CSV) into a GitHub-flavoured Markdown table. Returns
/// `None` when the text is not tabular (single column or single
/// row), so ordinary paste is untouched. Quoted CSV cells, embedded
/// newlines inside quotes and `|` escaping are handled; ragged rows
/// are padded, the first row becomes the header.
pub fn tabular_to_markdown_table(text: &str) -> Option<String> {
    if text.contains("<table") || text.contains("<TABLE") {
        return html_table_to_markdown(text);
    }
    let text = text.trim_end_matches(['\r', '\n']);
    if text.is_empty() {
        return None;
    }
    let rows = if text.contains('\t') {
        // Excel/WPS TSV quotes cells containing tabs/newlines/
        // quotes ("" escapes a quote); a naive lines()+split
        // shattered those cells into extra rows and left the
        // quotes in the table.
        parse_delimited(text, '\t')
    } else if text.contains(',') {
        let rows = parse_csv(text);
        // Ordinary prose/code with commas must never hijack
        // Ctrl+V: only a consistent rectangle (every row the
        // same column count) with no code-like line endings
        // counts as CSV.
        let cols = rows.first().map(Vec::len).unwrap_or(0);
        let code_like = text
            .lines()
            .any(|line| line.trim_end().ends_with([';', '{', '}']));
        if cols < 2 || code_like || rows.iter().any(|row| row.len() != cols) {
            return None;
        }
        rows
    } else {
        return None;
    };
    let rows: Vec<Vec<String>> = rows
        .into_iter()
        .filter(|row| row.iter().any(|cell| !cell.is_empty()))
        .collect();
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.len() < 2 || cols < 2 {
        return None;
    }
    let render = |row: &[String]| {
        let cells: Vec<String> = (0..cols)
            .map(|i| {
                row.get(i)
                    .map(|cell| cell.replace('|', "\\|").replace('\n', "<br>"))
                    .unwrap_or_default()
            })
            .collect();
        format!("| {} |", cells.join(" | "))
    };
    let mut out = render(&rows[0]);
    out.push('\n');
    out.push_str(&format!("|{}", " --- |".repeat(cols)));
    for row in &rows[1..] {
        out.push('\n');
        out.push_str(&render(row));
    }
    Some(out)
}

/// `<table>` HTML (copied table markup) -> Markdown table:
/// rows from `<tr>`, cells from `<td>`/`<th>`, inner tags
/// stripped, entities decoded, whitespace collapsed.
pub fn html_table_to_markdown(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut at = 0usize;
    while let Some(found) = lower[at..].find("<tr") {
        let row_start = at + found;
        let row_end = lower[row_start..]
            .find("</tr>")
            .map(|end| row_start + end)
            .unwrap_or(html.len());
        let row_html = &html[row_start..row_end];
        let row_lower = &lower[row_start..row_end];
        let mut cells = Vec::new();
        let mut cell_at = 0usize;
        loop {
            let td = row_lower[cell_at..].find("<td").map(|f| cell_at + f);
            let th = row_lower[cell_at..].find("<th").map(|f| cell_at + f);
            let Some(start) = [td, th].into_iter().flatten().min() else {
                break;
            };
            let Some(open_end) = row_html[start..].find('>') else {
                break;
            };
            let inner_start = start + open_end + 1;
            let inner_end = ["</td>", "</th>"]
                .iter()
                .filter_map(|tag| row_lower[inner_start..].find(tag).map(|f| inner_start + f))
                .min()
                .unwrap_or(row_html.len());
            cells.push(strip_html_text(&row_html[inner_start..inner_end]));
            cell_at = inner_end;
        }
        if cells.iter().any(|cell| !cell.is_empty()) {
            rows.push(cells);
        }
        at = row_end + 5;
        if at >= html.len() {
            break;
        }
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.len() < 2 || cols < 2 {
        return None;
    }
    let render = |row: &[String]| {
        let cells: Vec<String> = (0..cols)
            .map(|i| {
                row.get(i)
                    .map(|cell| cell.replace('|', "\\|"))
                    .unwrap_or_default()
            })
            .collect();
        format!("| {} |", cells.join(" | "))
    };
    let mut out = render(&rows[0]);
    out.push('\n');
    out.push_str(&format!("|{}", " --- |".repeat(cols)));
    for row in &rows[1..] {
        out.push('\n');
        out.push_str(&render(row));
    }
    Some(out)
}

fn strip_html_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    parse_delimited(text, ',')
}

/// Delimited text with CSV-style quoting (shared by CSV and
/// Excel TSV): quoted cells may contain the delimiter, newlines
/// and `""`-escaped quotes.
fn parse_delimited(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ch if ch == delimiter && !quoted => {
                row.push(std::mem::take(&mut cell).trim().to_owned())
            }
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell).trim().to_owned());
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            _ => cell.push(ch),
        }
    }
    row.push(cell.trim().to_owned());
    rows.push(row);
    rows
}

/// How a plain-text file's size should be treated on open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSizeClass {
    /// Open normally.
    Normal,
    /// Open, but the UI should warn and keep preview work throttled.
    Large,
    /// Refuse to open as text (protects memory / editor state).
    Huge,
}

/// Above this, warn + throttle preview.
pub const LARGE_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Above this, refuse plain-text open.
pub const HUGE_FILE_BYTES: u64 = 128 * 1024 * 1024;

pub fn file_size_class(bytes: u64) -> FileSizeClass {
    if bytes > HUGE_FILE_BYTES {
        FileSizeClass::Huge
    } else if bytes > LARGE_FILE_BYTES {
        FileSizeClass::Large
    } else {
        FileSizeClass::Normal
    }
}

/// What dropping a path onto the editor should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropKind {
    /// Image: insert `![name](path)` Markdown.
    Image,
    /// Markdown/text document: open it in a tab.
    Document,
    /// Anything else: insert a `[name](path)` link.
    Link,
}

pub fn drop_kind(file_name: &str) -> DropKind {
    let ext = file_name
        .rsplit('.')
        .next()
        .filter(|_| file_name.contains('.'))
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "avif" => DropKind::Image,
        "md" | "markdown" | "txt" | "van" => DropKind::Document,
        _ => DropKind::Link,
    }
}

/// Markdown inserted for a dropped image/link. `target` is the path
/// as written into the document (already made relative by caller).
pub fn drop_markdown(kind: DropKind, file_name: &str, target: &str) -> String {
    let label = file_name.replace(['[', ']'], "");
    let target = target
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29");
    match kind {
        DropKind::Image => format!("![{label}]({target})"),
        _ => format!("[{label}]({target})"),
    }
}

/// Throttle decision: run now when never run or the minimum
/// interval has elapsed. Times are monotonic milliseconds.
pub fn throttle_due(last_run_ms: Option<u64>, now_ms: u64, min_interval_ms: u64) -> bool {
    match last_run_ms {
        None => true,
        Some(last) => now_ms.saturating_sub(last) >= min_interval_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinyin_initials_common_words() {
        assert_eq!(pinyin_initials("中文搜索"), "zwss");
        assert_eq!(pinyin_initials("文件设置"), "wjsz");
        assert_eq!(pinyin_initials("指南表格"), "znbg");
        assert_eq!(pinyin_initials("公式矩阵"), "gsjz");
        assert_eq!(pinyin_initials("文档库 v2"), "wdkv2");
        assert_eq!(pinyin_initials(""), "");
    }

    #[test]
    fn pinyin_search_matches_initials_and_text() {
        assert!(search_matches_pinyin("zwss", "中文搜索"));
        assert!(search_matches_pinyin("中文", "中文搜索"));
        assert!(search_matches_pinyin("wj sz", "文件 设置"));
        assert!(search_matches_pinyin("", "任意"));
        assert!(!search_matches_pinyin("zwx", "中文搜索"));
        assert!(!search_matches_pinyin("文件x", "文件"));
    }

    #[test]
    fn excel_tsv_becomes_table() {
        let md = tabular_to_markdown_table("姓名\t年龄\n张三\t20\n李四\t21\n").unwrap();
        assert_eq!(
            md,
            "| 姓名 | 年龄 |\n| --- | --- |\n| 张三 | 20 |\n| 李四 | 21 |"
        );
    }

    #[test]
    fn csv_quotes_pipes_and_ragged_rows() {
        let md = tabular_to_markdown_table("a,b\n\"x,y\",p|q\n").unwrap();
        assert_eq!(md, "| a | b |\n| --- | --- |\n| x,y | p\\|q |");
        // Ragged TSV (Excel) still pads; ragged CSV is prose.
        let md = tabular_to_markdown_table("a\tb\nonly\n").unwrap();
        assert_eq!(md, "| a | b |\n| --- | --- |\n| only |  |");
    }

    #[test]
    fn html_table_becomes_markdown() {
        let md = tabular_to_markdown_table(
            "<table><tr><th>姓名</th><th>年龄</th></tr><tr><td>张<b>三</b></td><td>20</td></tr></table>",
        )
        .unwrap();
        assert_eq!(md, "| 姓名 | 年龄 |\n| --- | --- |\n| 张三 | 20 |");
    }

    #[test]
    fn excel_tsv_quoted_multiline_cells() {
        // Excel quotes a cell containing a newline; it is ONE
        // cell, rendered with <br>, quotes stripped.
        let md =
            tabular_to_markdown_table("姓名\t备注\n张三\t\"第一行\n第二行\"\n李四\t\"含\t制表\"\n")
                .unwrap();
        assert_eq!(
            md,
            "| 姓名 | 备注 |\n| --- | --- |\n| 张三 | 第一行<br>第二行 |\n| 李四 | 含\t制表 |"
        );
    }

    #[test]
    fn prose_and_code_with_commas_not_hijacked() {
        assert_eq!(
            tabular_to_markdown_table("hello, world\nfoo, bar, baz"),
            None
        );
        assert_eq!(tabular_to_markdown_table("foo(a, b);\nbar(c, d);"), None);
        assert_eq!(
            tabular_to_markdown_table("a,b\n1,2\n3,4").as_deref(),
            Some("| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |")
        );
    }

    #[test]
    fn non_tabular_paste_untouched() {
        assert_eq!(tabular_to_markdown_table("普通一行文字"), None);
        assert_eq!(tabular_to_markdown_table("只有\t一行"), None);
        assert_eq!(tabular_to_markdown_table("a\nb\nc"), None);
        assert_eq!(tabular_to_markdown_table(""), None);
    }

    #[test]
    fn file_size_classes() {
        assert_eq!(file_size_class(1024), FileSizeClass::Normal);
        assert_eq!(file_size_class(LARGE_FILE_BYTES + 1), FileSizeClass::Large);
        assert_eq!(file_size_class(HUGE_FILE_BYTES + 1), FileSizeClass::Huge);
    }

    #[test]
    fn drop_kinds_and_markdown() {
        assert_eq!(drop_kind("a.PNG"), DropKind::Image);
        assert_eq!(drop_kind("笔记.md"), DropKind::Document);
        assert_eq!(drop_kind("data.zip"), DropKind::Link);
        assert_eq!(drop_kind("noext"), DropKind::Link);
        assert_eq!(
            drop_markdown(DropKind::Image, "图 1.png", "assets/图 1.png"),
            "![图 1.png](assets/图%201.png)"
        );
    }

    #[test]
    fn throttle_decision() {
        assert!(throttle_due(None, 0, 100));
        assert!(!throttle_due(Some(1000), 1050, 100));
        assert!(throttle_due(Some(1000), 1100, 100));
        assert!(!throttle_due(Some(1000), 900, 100));
    }
}
