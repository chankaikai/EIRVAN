//! Pure text-formatting logic for the Markdown editor: inline marks,
//! headings, lists, quotes, alignment, block templates, tables, table of
//! contents, word counting, and lightweight Mermaid / math parsing for
//! native rendering.
//!
//! Everything here is a pure function over `&str`. Ranges are byte ranges
//! into the source text; out-of-bounds or non-char-boundary ranges are
//! clamped instead of panicking. Editing functions return the new text
//! plus the selection the editor should show afterwards (usually the
//! affected content, so typing replaces placeholders and toggling again
//! hits the same span).

use std::collections::HashMap;
use std::ops::Range;

// ---------------------------------------------------------------------------
// Range / line helpers
// ---------------------------------------------------------------------------

fn floor_boundary(text: &str, mut pos: usize) -> usize {
    pos = pos.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn ceil_boundary(text: &str, mut pos: usize) -> usize {
    pos = pos.min(text.len());
    while pos < text.len() && !text.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

/// Normalizes a caller-supplied range: swaps reversed ends, clamps to the
/// text and snaps to char boundaries (empty ranges snap down).
fn clamp_range(text: &str, range: Range<usize>) -> Range<usize> {
    let (start, end) = if range.start <= range.end {
        (range.start, range.end)
    } else {
        (range.end, range.start)
    };
    if start == end {
        let pos = floor_boundary(text, start);
        return pos..pos;
    }
    floor_boundary(text, start)..ceil_boundary(text, end)
}

fn replace_range(text: &str, range: Range<usize>, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len() - (range.end - range.start) + replacement.len());
    out.push_str(&text[..range.start]);
    out.push_str(replacement);
    out.push_str(&text[range.end..]);
    out
}

/// One physical line: content range excludes the newline (and a `\r`).
#[derive(Debug, Clone, Copy)]
struct Line {
    start: usize,
    content_end: usize,
    next_start: usize,
}

fn all_lines(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            let content_end = if i > start && text.as_bytes()[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            lines.push(Line {
                start,
                content_end,
                next_start: i + 1,
            });
            start = i + 1;
        }
    }
    lines.push(Line {
        start,
        content_end: text.len(),
        next_start: text.len(),
    });
    lines
}

/// Indices (into `lines`) of the lines touched by `range`. A non-empty
/// range ending exactly at a line start does not touch that last line.
fn touched_lines(lines: &[Line], range: &Range<usize>) -> (usize, usize) {
    let first = lines
        .iter()
        .rposition(|l| l.start <= range.start)
        .unwrap_or(0);
    let last = if range.is_empty() {
        first
    } else {
        lines
            .iter()
            .rposition(|l| l.start < range.end)
            .unwrap_or(first)
            .max(first)
    };
    (first, last)
}

/// Replaces lines `first..=last` with `new_contents` and returns the new
/// text plus a selection covering the replaced lines.
fn rebuild_lines(
    text: &str,
    lines: &[Line],
    first: usize,
    last: usize,
    new_contents: &[String],
) -> (String, Range<usize>) {
    let sep = if text[lines[first].start..lines[last].content_end].contains("\r\n")
        || text[lines[first].content_end..lines[last].next_start].contains("\r\n")
    {
        "\r\n"
    } else {
        "\n"
    };
    let joined = new_contents.join(sep);
    let start = lines[first].start;
    let end = lines[last].content_end;
    let selection = start..start + joined.len();
    (replace_range(text, start..end, &joined), selection)
}

// ---------------------------------------------------------------------------
// Inline formatting
// ---------------------------------------------------------------------------

/// Inline marks the ribbon / shortcuts can toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineFormat {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Highlight,
    Superscript,
    Subscript,
    InlineCode,
    InlineMath,
}

impl InlineFormat {
    /// `(open, close)` markers for this format.
    pub fn markers(self) -> (&'static str, &'static str) {
        match self {
            InlineFormat::Bold => ("**", "**"),
            InlineFormat::Italic => ("*", "*"),
            InlineFormat::Underline => ("<u>", "</u>"),
            InlineFormat::Strikethrough => ("~~", "~~"),
            InlineFormat::Highlight => ("==", "=="),
            InlineFormat::Superscript => ("<sup>", "</sup>"),
            InlineFormat::Subscript => ("<sub>", "</sub>"),
            InlineFormat::InlineCode => ("`", "`"),
            InlineFormat::InlineMath => ("$", "$"),
        }
    }

    /// For symmetric single-character markers: `(char, count)`.
    fn symmetric(self) -> Option<(char, usize)> {
        match self {
            InlineFormat::Bold => Some(('*', 2)),
            InlineFormat::Italic => Some(('*', 1)),
            InlineFormat::Strikethrough => Some(('~', 2)),
            InlineFormat::Highlight => Some(('=', 2)),
            InlineFormat::InlineCode => Some(('`', 1)),
            InlineFormat::InlineMath => Some(('$', 1)),
            _ => None,
        }
    }
}

/// Whether a run of `run` marker chars already contains this format.
/// Italic inside `**bold**` (run 2) is *not* present, so toggling italic
/// there adds a third `*`; inside `***both***` (run 3) it is present.
fn run_contains(format: InlineFormat, run: usize, needed: usize) -> bool {
    if format == InlineFormat::Italic {
        run % 2 == 1
    } else {
        run >= needed
    }
}

fn equivalent_markers(format: InlineFormat) -> &'static [(&'static str, &'static str)] {
    match format {
        InlineFormat::Bold => &[("<b>", "</b>"), ("<strong>", "</strong>"), ("__", "__")],
        InlineFormat::Italic => &[("<i>", "</i>"), ("<em>", "</em>"), ("_", "_")],
        InlineFormat::Strikethrough => &[("<s>", "</s>"), ("<del>", "</del>")],
        InlineFormat::Highlight => &[("<mark>", "</mark>")],
        InlineFormat::Underline => &[("<ins>", "</ins>")],
        _ => &[],
    }
}

/// Is `caret` strictly inside a span of `format` on its line?
/// Marker parity before the caret plus a closer after it; good
/// enough for the pending-format toggle (exact span parsing is
/// the wysiwyg model's job in preview).
fn caret_inside_span(text: &str, caret: usize, format: InlineFormat) -> bool {
    let line_start = text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[caret..].find('\n').map_or(text.len(), |at| caret + at);
    let before = &text[line_start..caret];
    let after = &text[caret..line_end];
    let (open, close) = format.markers();
    let mut pairs: Vec<(&str, &str)> = vec![(open, close)];
    pairs.extend_from_slice(equivalent_markers(format));
    pairs.iter().any(|(open, close)| {
        if open == close {
            before.matches(open).count() % 2 == 1 && after.contains(close)
        } else {
            before.matches(open).count() > before.matches(close).count() && after.contains(close)
        }
    })
}

/// Toggles an inline mark over `range`.
///
/// - Selection already marked (markers inside the selection or hugging it
///   from outside) → markers removed, inner text selected.
/// - Selection unmarked → markers added, original text stays selected.
/// - Empty range → Word-style: empty markers are inserted with
///   the caret between them, so the next typed text carries the
///   format (never placeholder words like 文本/上标 showing as
///   document text). Pressing again with the caret still inside
///   the empty pair removes the pair (toggle off).
pub fn toggle_inline(
    text: &str,
    range: Range<usize>,
    format: InlineFormat,
) -> (String, Range<usize>) {
    let range = clamp_range(text, range);
    let (open, close) = format.markers();

    if range.is_empty() {
        // Empty-pair forms: markdown markers where they fold
        // cleanly, HTML tags where the markdown pair would be
        // misread alone on a line (`****` is a horizontal rule,
        // `~~~~` a fence, `====` a setext underline).
        let (empty_open, empty_close) = match format {
            InlineFormat::Bold => ("<b>", "</b>"),
            InlineFormat::Italic => ("<i>", "</i>"),
            InlineFormat::Strikethrough => ("<s>", "</s>"),
            InlineFormat::Highlight => ("<mark>", "</mark>"),
            _ => (open, close),
        };
        // Caret between a close and a reopen (`**ab**|**cd**`,
        // the pending-off state below): toggle back on by
        // removing both markers.
        if text[..range.start].ends_with(close)
            && text[range.end..].starts_with(open)
            && close != open
        {
            let mut out = String::with_capacity(text.len() - open.len() - close.len());
            out.push_str(&text[..range.start - close.len()]);
            out.push_str(&text[range.end + open.len()..]);
            let at = range.start - close.len();
            return (out, at..at);
        }
        if close == open
            && text[..range.start].ends_with(close)
            && text[range.end..].starts_with(open)
            && !text[..range.start - close.len()].ends_with(close)
        {
            // `**ab**|**cd**`: pending-off for symmetric markers.
            // (Guard above keeps `****` empty-pair handling below.)
            let before = &text[..range.start - close.len()];
            let after = &text[range.end + open.len()..];
            if before.contains(open) && after.contains(close) {
                let mut out = String::with_capacity(text.len() - open.len() * 2);
                out.push_str(before);
                out.push_str(after);
                let at = before.len();
                return (out, at..at);
            }
        }
        // Caret already inside an empty pair: toggle it away
        // instead of nesting another one.
        for (held_open, held_close) in [(open, close), (empty_open, empty_close)] {
            if text[..range.start].ends_with(held_open) && text[range.end..].starts_with(held_close)
            {
                let mut out =
                    String::with_capacity(text.len() - held_open.len() - held_close.len());
                out.push_str(&text[..range.start - held_open.len()]);
                out.push_str(&text[range.end + held_close.len()..]);
                let at = range.start - held_open.len();
                return (out, at..at);
            }
        }
        // Caret inside an existing span of this format: Word
        // turns the format OFF for the next typed text. Split
        // the span (`**ab**|**cd**`) instead of nesting an empty
        // pair inside it (which stayed bold).
        if caret_inside_span(text, range.start, format) {
            let inserted = format!("{close}{open}");
            let at = range.start + close.len();
            return (replace_range(text, range, &inserted), at..at);
        }
        let inserted = format!("{empty_open}{empty_close}");
        let at = range.start + empty_open.len();
        return (replace_range(text, range, &inserted), at..at);
    }

    let selected = &text[range.clone()];

    // Equivalent marker forms remove too: selection inside
    // <b>…</b> toggles Bold off, <mark> toggles Highlight, etc.
    // (The no-selection path inserts the HTML forms, so without
    // this a selection over them could never toggle off.)
    for (held_open, held_close) in equivalent_markers(format) {
        if selected.len() > held_open.len() + held_close.len()
            && selected.starts_with(held_open)
            && selected.ends_with(held_close)
        {
            let inner = &selected[held_open.len()..selected.len() - held_close.len()];
            let selection = range.start..range.start + inner.len();
            return (replace_range(text, range, inner), selection);
        }
        if text[..range.start].ends_with(held_open) && text[range.end..].starts_with(held_close) {
            let mut out = String::with_capacity(text.len() - held_open.len() - held_close.len());
            out.push_str(&text[..range.start - held_open.len()]);
            out.push_str(selected);
            out.push_str(&text[range.end + held_close.len()..]);
            let selection = range.start - held_open.len()..range.end - held_open.len();
            return (out, selection);
        }
    }

    if let Some((marker, needed)) = format.symmetric() {
        // Markers inside the selection?
        let lead = selected.chars().take_while(|&c| c == marker).count();
        let trail = selected.chars().rev().take_while(|&c| c == marker).count();
        if lead >= needed
            && trail >= needed
            && run_contains(format, lead, needed)
            && run_contains(format, trail, needed)
            && selected.len() > needed * 2
        {
            let inner = &selected[needed..selected.len() - needed];
            let selection = range.start..range.start + inner.len();
            return (replace_range(text, range, inner), selection);
        }
        // Markers hugging the selection?
        let before = text[..range.start]
            .chars()
            .rev()
            .take_while(|&c| c == marker)
            .count();
        let after = text[range.end..]
            .chars()
            .take_while(|&c| c == marker)
            .count();
        if before >= needed
            && after >= needed
            && run_contains(format, before, needed)
            && run_contains(format, after, needed)
        {
            let mut out = String::with_capacity(text.len() - needed * 2);
            out.push_str(&text[..range.start - needed]);
            out.push_str(selected);
            out.push_str(&text[range.end + needed..]);
            let selection = range.start - needed..range.end - needed;
            return (out, selection);
        }
    } else {
        // Tag-style markers (<u>…</u>, <sup>…</sup>, <sub>…</sub>).
        if selected.len() > open.len() + close.len()
            && selected.starts_with(open)
            && selected.ends_with(close)
        {
            let inner = &selected[open.len()..selected.len() - close.len()];
            let selection = range.start..range.start + inner.len();
            return (replace_range(text, range, inner), selection);
        }
        if text[..range.start].ends_with(open) && text[range.end..].starts_with(close) {
            let mut out = String::with_capacity(text.len() - open.len() - close.len());
            out.push_str(&text[..range.start - open.len()]);
            out.push_str(selected);
            out.push_str(&text[range.end + close.len()..]);
            let selection = range.start - open.len()..range.end - open.len();
            return (out, selection);
        }
    }

    let wrapped = format!("{open}{selected}{close}");
    let selection = range.start + open.len()..range.end + open.len();
    (replace_range(text, range, &wrapped), selection)
}

// ---------------------------------------------------------------------------
// Headings, lists, quotes, alignment
// ---------------------------------------------------------------------------

/// Sets the heading level of the line containing `cursor`.
/// `level` 0 means body text (marker removed), 1..=6 are ATX headings;
/// values above 6 clamp to 6. Returns the new text and the adjusted
/// cursor as an empty range.
pub fn set_heading(text: &str, cursor: usize, level: u8) -> (String, Range<usize>) {
    let level = level.min(6);
    let cursor = floor_boundary(text, cursor);
    let lines = all_lines(text);
    let (idx, _) = touched_lines(&lines, &(cursor..cursor));
    let line = lines[idx];
    let content = &text[line.start..line.content_end];

    let indent = content.len() - content.trim_start_matches([' ', '\t']).len();
    let rest = &content[indent..];
    let hashes = rest.chars().take_while(|&c| c == '#').count();
    let is_heading = (1..=6).contains(&hashes)
        && (rest.len() == hashes || rest[hashes..].starts_with([' ', '\t']));
    let (existing_level, body_start) = if is_heading {
        let after = &rest[hashes..];
        let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
        (hashes as u8, indent + hashes + spaces)
    } else {
        (0, indent)
    };

    if level == 0 && existing_level == 0 {
        // Already body text: leave indentation and cursor untouched.
        return (text.to_string(), cursor..cursor);
    }
    let body = &content[body_start..];
    let new_line = if level == 0 {
        body.to_string()
    } else {
        format!("{} {}", "#".repeat(level as usize), body)
    };
    let new_body_start = line.start + (new_line.len() - body.len());
    let offset_in_body = cursor.saturating_sub(line.start + body_start);
    let new_cursor = (new_body_start + offset_in_body).min(line.start + new_line.len());
    let out = replace_range(text, line.start..line.content_end, &new_line);
    (out, new_cursor..new_cursor)
}

/// List flavours for [`toggle_list`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListKind {
    Unordered,
    Ordered,
    Task,
}

/// Splits a line into `(indent, existing kind, body)`.
fn strip_list_marker(line: &str) -> (&str, Option<ListKind>, &str) {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = line.split_at(indent_len);
    let bytes = rest.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'-' | b'*' | b'+') {
        let after = &rest[1..];
        if after.is_empty() || after.starts_with([' ', '\t']) {
            let body = after.trim_start_matches([' ', '\t']);
            // Task item: "- [ ] …" / "- [x] …"
            let bb = body.as_bytes();
            if bb.len() >= 3
                && bb[0] == b'['
                && matches!(bb[1], b' ' | b'x' | b'X')
                && bb[2] == b']'
                && (body.len() == 3 || body[3..].starts_with([' ', '\t']))
            {
                return (
                    indent,
                    Some(ListKind::Task),
                    body[3..].trim_start_matches([' ', '\t']),
                );
            }
            return (indent, Some(ListKind::Unordered), body);
        }
    }
    // Ordered: "1. …" / "2) …"
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < rest.len() {
        let after = &rest[digits..];
        if (after.starts_with('.') || after.starts_with(')'))
            && (after.len() == 1 || after[1..].starts_with([' ', '\t']))
        {
            return (
                indent,
                Some(ListKind::Ordered),
                after[1..].trim_start_matches([' ', '\t']),
            );
        }
    }
    (indent, None, rest)
}

/// Toggles a list over every line touched by `range`. If all non-empty
/// lines already are that list kind, markers are removed; otherwise each
/// line is converted (existing markers of another kind are replaced,
/// ordered lists renumber from 1, indentation is preserved). Blank lines
/// are left alone. The returned selection covers the touched lines.
pub fn toggle_list(text: &str, range: Range<usize>, kind: ListKind) -> (String, Range<usize>) {
    let range = clamp_range(text, range);
    let lines = all_lines(text);
    let (first, last) = touched_lines(&lines, &range);
    let contents: Vec<&str> = (first..=last)
        .map(|i| &text[lines[i].start..lines[i].content_end])
        .collect();
    let non_empty: Vec<&&str> = contents.iter().filter(|l| !l.trim().is_empty()).collect();
    let all_same = !non_empty.is_empty()
        && non_empty
            .iter()
            .all(|l| strip_list_marker(l).1 == Some(kind));

    let mut number = 0usize;
    let new_contents: Vec<String> = contents
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                if contents.len() == 1 && !all_same {
                    // Single blank line: still drop a marker to type after.
                    number += 1;
                    let marker = match kind {
                        ListKind::Unordered => "- ".to_string(),
                        ListKind::Ordered => format!("{number}. "),
                        ListKind::Task => "- [ ] ".to_string(),
                    };
                    return marker.trim_end().to_string() + " ";
                }
                return line.to_string();
            }
            let (indent, _, body) = strip_list_marker(line);
            if all_same {
                format!("{indent}{body}")
            } else {
                number += 1;
                let marker = match kind {
                    ListKind::Unordered => "- ".to_string(),
                    ListKind::Ordered => format!("{number}. "),
                    ListKind::Task => "- [ ] ".to_string(),
                };
                format!("{indent}{marker}{body}")
            }
        })
        .collect();
    rebuild_lines(text, &lines, first, last, &new_contents)
}

/// Splits a line into `(indent, quoted?, body)` removing one `>` level.
fn strip_quote_marker(line: &str) -> (&str, bool, &str) {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = line.split_at(indent_len);
    if let Some(after) = rest.strip_prefix('>') {
        let body = after.strip_prefix(' ').unwrap_or(after);
        (indent, true, body)
    } else {
        (indent, false, rest)
    }
}

/// Toggles block-quote (`> `) over every line touched by `range`.
/// If all non-empty lines are quoted, one quote level is removed;
/// otherwise every line gains one (blank lines become `>` so the quote
/// stays connected). The returned selection covers the touched lines.
pub fn toggle_quote(text: &str, range: Range<usize>) -> (String, Range<usize>) {
    let range = clamp_range(text, range);
    let lines = all_lines(text);
    let (first, last) = touched_lines(&lines, &range);
    let contents: Vec<&str> = (first..=last)
        .map(|i| &text[lines[i].start..lines[i].content_end])
        .collect();
    let non_empty: Vec<&&str> = contents.iter().filter(|l| !l.trim().is_empty()).collect();
    let all_quoted = !non_empty.is_empty() && non_empty.iter().all(|l| strip_quote_marker(l).1);

    let new_contents: Vec<String> = contents
        .iter()
        .map(|line| {
            let (indent, quoted, body) = strip_quote_marker(line);
            if all_quoted {
                if quoted {
                    format!("{indent}{body}")
                } else {
                    line.to_string()
                }
            } else if line.trim().is_empty() {
                if contents.len() == 1 {
                    "> ".to_string()
                } else {
                    format!("{indent}>")
                }
            } else {
                format!("{indent}> {body}")
            }
        })
        .collect();
    rebuild_lines(text, &lines, first, last, &new_contents)
}

/// Paragraph alignment for [`set_align`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

impl TextAlign {
    fn attr(self) -> &'static str {
        match self {
            TextAlign::Left => "left",
            TextAlign::Center => "center",
            TextAlign::Right => "right",
        }
    }
}

/// Parses a `<div align="center">` (or `style="text-align: center"`) line.
fn parse_div_open(line: &str) -> Option<TextAlign> {
    let lower = line.trim().to_ascii_lowercase();
    if !lower.starts_with("<div") || !lower.ends_with('>') {
        return None;
    }
    for (needle, align) in [
        ("center", TextAlign::Center),
        ("right", TextAlign::Right),
        ("left", TextAlign::Left),
    ] {
        if lower.contains(&format!("align=\"{needle}\""))
            || lower.contains(&format!("align='{needle}'"))
            || lower.contains(&format!("align={needle}"))
            || lower.contains(&format!("text-align: {needle}"))
            || lower.contains(&format!("text-align:{needle}"))
        {
            return Some(align);
        }
    }
    None
}

fn is_div_close(line: &str) -> bool {
    line.trim().eq_ignore_ascii_case("</div>")
}

/// Aligns the paragraph(s) touched by `range` by wrapping them in
/// `<div align="…">`. Applying the alignment that is already there
/// removes the wrapper; applying a different one switches it. The
/// returned selection is the inner content.
pub fn set_align(text: &str, range: Range<usize>, align: TextAlign) -> (String, Range<usize>) {
    let range = clamp_range(text, range);
    let lines = all_lines(text);
    let (mut first, mut last) = touched_lines(&lines, &range);
    let line_text = |i: usize| &text[lines[i].start..lines[i].content_end];

    // Expand to paragraph boundaries (blank-line separated).
    while first > 0 && !line_text(first - 1).trim().is_empty() {
        first -= 1;
    }
    while last + 1 < lines.len() && !line_text(last + 1).trim().is_empty() {
        last += 1;
    }

    // Detect an existing wrapper: either the block itself starts/ends
    // with the div lines, or div lines hug the paragraph across blanks.
    let mut block_first = first;
    let mut block_last = last;
    let mut existing: Option<(TextAlign, Range<usize>)> = None;

    if first < last
        && let Some(found) = parse_div_open(line_text(first))
        && is_div_close(line_text(last))
    {
        let inner = inner_range(text, &lines, first + 1, last - 1);
        existing = Some((found, inner));
    }
    if existing.is_none() && first == last {
        // Single-line inline wrapper: <div align="center">text</div>
        let line = line_text(first).trim();
        let open_tag = format!("{}>", line.split('>').next().unwrap_or(""));
        if let Some(found) = parse_div_open(&open_tag)
            && line.to_ascii_lowercase().ends_with("</div>")
            && let Some(open_end) = line.find('>')
        {
            let inner_start = lines[first].start
                + (line_text(first).len() - line_text(first).trim_start().len())
                + open_end
                + 1;
            let inner_end = inner_start + (line.len() - open_end - 1 - "</div>".len());
            existing = Some((found, inner_start..inner_end));
        }
    }
    if existing.is_none() {
        // Look outward across blank lines for hugging div lines.
        let mut above = first;
        while above > 0 && line_text(above - 1).trim().is_empty() {
            above -= 1;
        }
        let mut below = last;
        while below + 1 < lines.len() && line_text(below + 1).trim().is_empty() {
            below += 1;
        }
        if above > 0
            && below + 1 < lines.len()
            && let Some(found) = parse_div_open(line_text(above - 1))
            && is_div_close(line_text(below + 1))
        {
            block_first = above - 1;
            block_last = below + 1;
            let inner = inner_range(text, &lines, above, below);
            existing = Some((found, inner));
        }
    }

    let block_range = lines[block_first].start..lines[block_last].content_end;
    let inner_text = match &existing {
        Some((_, inner)) => text[inner.clone()].to_string(),
        None => {
            let raw = &text[lines[first].start..lines[last].content_end];
            if raw.trim().is_empty() {
                String::new()
            } else {
                raw.to_string()
            }
        }
    };

    if let Some((found, _)) = existing
        && found == align
    {
        // Toggle off: unwrap.
        let selection = block_range.start..block_range.start + inner_text.len();
        return (replace_range(text, block_range, &inner_text), selection);
    }
    let open = format!("<div align=\"{}\">", align.attr());
    let replacement = format!("{open}\n\n{inner_text}\n\n</div>");
    let inner_start = block_range.start + open.len() + 2;
    let selection = inner_start..inner_start + inner_text.len();
    (replace_range(text, block_range, &replacement), selection)
}

/// Byte range of lines `first..=last` trimmed of blank edge lines.
fn inner_range(text: &str, lines: &[Line], mut first: usize, mut last: usize) -> Range<usize> {
    if first > last {
        let pos = lines.get(first).map_or(text.len(), |l| l.start);
        return pos..pos;
    }
    while first < last
        && text[lines[first].start..lines[first].content_end]
            .trim()
            .is_empty()
    {
        first += 1;
    }
    while last > first
        && text[lines[last].start..lines[last].content_end]
            .trim()
            .is_empty()
    {
        last -= 1;
    }
    lines[first].start..lines[last].content_end
}

// ---------------------------------------------------------------------------
// Block templates
// ---------------------------------------------------------------------------

/// Insertable block / inline templates for [`insert_block_template`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockTemplate {
    HorizontalRule,
    CodeBlock { language: String },
    MermaidFlowchart,
    MermaidSequence,
    MathBlock,
    Link,
    Image,
    Footnote,
}

/// Largest numeric footnote label `[^n]` already used in `text`.
fn max_footnote_number(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut max = 0usize;
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 1] == b'^' {
            let mut j = i + 2;
            let mut value = 0usize;
            let mut digits = 0usize;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                value = value.saturating_mul(10) + (bytes[j] - b'0') as usize;
                digits += 1;
                j += 1;
            }
            if digits > 0 && j < bytes.len() && bytes[j] == b']' {
                max = max.max(value);
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    max
}

/// Inserts a template at `range` and returns the new text plus the
/// selection to show (placeholder / inner content / link target).
///
/// - Block templates (rule, code, Mermaid, math) get blank lines around
///   them as needed; a non-empty selection becomes the code / math body.
/// - Link / image use the selection as link text / alt text and select
///   the target placeholder; with no selection the text placeholder is
///   selected instead.
/// - Footnote appends the next free `[^n]` after the selection and adds
///   its definition at the end of the document, selecting the definition
///   placeholder.
pub fn insert_block_template(
    text: &str,
    range: Range<usize>,
    template: &BlockTemplate,
) -> (String, Range<usize>) {
    let range = clamp_range(text, range);
    let selected = &text[range.clone()];

    match template {
        BlockTemplate::Link | BlockTemplate::Image => {
            let is_image = matches!(template, BlockTemplate::Image);
            let bang = if is_image { "!" } else { "" };
            let target = if is_image { "图片路径" } else { "url" };
            if selected.is_empty() {
                // No placeholder words as document text: empty
                // label, caret inside it, target placeholder
                // stays in the (hidden) destination.
                let inserted = format!("{bang}[]({target})");
                let at = range.start + bang.len() + 1;
                (replace_range(text, range, &inserted), at..at)
            } else {
                let escaped = selected.replace(']', "\\]");
                let inserted = format!("{bang}[{escaped}]({target})");
                let sel_start = range.start + bang.len() + 1 + escaped.len() + 2;
                let selection = sel_start..sel_start + target.len();
                (replace_range(text, range, &inserted), selection)
            }
        }
        BlockTemplate::Footnote => {
            let number = max_footnote_number(text) + 1;
            let reference = format!("[^{number}]");
            let mut out = replace_range(text, range.end..range.end, &reference);
            if !out.ends_with("\n\n") {
                if out.ends_with('\n') {
                    out.push('\n');
                } else {
                    out.push_str("\n\n");
                }
            }
            out.push_str(&format!("[^{number}]: \n"));
            let at = out.len() - 1;
            (out, at..at)
        }
        _ => {
            // Block templates: (body, selection offset in body, sel len).
            let (body, sel_offset, sel_len) = match template {
                BlockTemplate::HorizontalRule => ("---".to_string(), 3, 0),
                BlockTemplate::CodeBlock { language } => {
                    let lang: String = language
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| *c != '`')
                        .collect();
                    // Typora-style: an empty insert is an EMPTY
                    // code block with the caret inside it, never
                    // placeholder text the user then has to fight
                    // (the old "代码" placeholder read as body
                    // text and typing appended to it).
                    let inner = selected.to_string();
                    let fence = if inner.contains("```") { "````" } else { "```" };
                    let offset = fence.len() + lang.len() + 1;
                    let len = inner.len();
                    let body = if inner.is_empty() {
                        format!("{fence}{lang}\n{fence}")
                    } else {
                        format!("{fence}{lang}\n{inner}\n{fence}")
                    };
                    (body, offset, len)
                }
                BlockTemplate::MermaidFlowchart => {
                    let inner = "flowchart TD\n    A[开始] --> B[结束]";
                    (
                        format!("```mermaid\n{inner}\n```"),
                        "```mermaid\n".len(),
                        inner.len(),
                    )
                }
                BlockTemplate::MermaidSequence => {
                    let inner = "sequenceDiagram\n    participant A as 甲\n    participant B as 乙\n    A->>B: 消息";
                    (
                        format!("```mermaid\n{inner}\n```"),
                        "```mermaid\n".len(),
                        inner.len(),
                    )
                }
                BlockTemplate::MathBlock => {
                    let inner = selected.to_string();
                    let len = inner.len();
                    (format!("$$\n{inner}\n$$"), 3, len)
                }
                _ => unreachable!(),
            };
            let prefix = if range.start == 0 || text[..range.start].ends_with("\n\n") {
                ""
            } else if text[..range.start].ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            let suffix = if range.end >= text.len() || text[range.end..].starts_with("\n\n") {
                ""
            } else if text[range.end..].starts_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            let inserted = format!("{prefix}{body}{suffix}");
            let sel_start = range.start + prefix.len() + sel_offset;
            let selection = sel_start..sel_start + sel_len;
            (replace_range(text, range, &inserted), selection)
        }
    }
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

/// Column alignment in a Markdown table separator row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColumnAlign {
    #[default]
    None,
    Left,
    Center,
    Right,
}

/// A parsed Markdown table. `cells[0]` is the header row; every row is
/// padded to the same column count by the functions in this module.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Table {
    pub cells: Vec<Vec<String>>,
    pub aligns: Vec<ColumnAlign>,
}

impl Table {
    /// Column count (the widest of header, body rows and alignments).
    pub fn cols(&self) -> usize {
        self.cells
            .iter()
            .map(|row| row.len())
            .max()
            .unwrap_or(0)
            .max(self.aligns.len())
    }

    /// Row count including the header row.
    pub fn rows(&self) -> usize {
        self.cells.len()
    }
}

/// Generates a Markdown table with `rows` rows in total (header included,
/// at least 1) and `cols` columns (at least 1). Header cells are named
/// 列1, 列2, … and body cells are empty.
pub fn make_table(rows: usize, cols: usize) -> String {
    let rows = rows.max(1);
    let cols = cols.max(1);
    let mut cells = vec![(1..=cols).map(|i| format!("列{i}")).collect::<Vec<_>>()];
    for _ in 1..rows {
        cells.push(vec![String::new(); cols]);
    }
    render_table(&Table {
        cells,
        aligns: vec![ColumnAlign::None; cols],
    })
}

/// Splits one table row line into trimmed cells, honouring `\|` escapes.
fn split_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let mut body = trimmed;
    if let Some(rest) = body.strip_prefix('|') {
        body = rest;
    }
    if body.ends_with('|') && !body.ends_with("\\|") {
        body = &body[..body.len() - 1];
    }
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                current.push('|');
            }
            '|' => {
                cells.push(current.trim().to_string());
                current = String::new();
            }
            _ => current.push(c),
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn parse_separator_cell(cell: &str) -> Option<ColumnAlign> {
    let cell = cell.trim();
    if cell.is_empty() || !cell.chars().all(|c| matches!(c, '-' | ':' | ' ')) {
        return None;
    }
    if !cell.contains('-') {
        return None;
    }
    let left = cell.starts_with(':');
    let right = cell.ends_with(':');
    Some(match (left, right) {
        (true, true) => ColumnAlign::Center,
        (true, false) => ColumnAlign::Left,
        (false, true) => ColumnAlign::Right,
        (false, false) => ColumnAlign::None,
    })
}

/// Parses a Markdown table block. Returns `None` when the first two
/// non-blank lines are not a header row plus separator row. Body rows
/// are padded / truncated to the header column count; parsing stops at
/// the first blank line.
pub fn parse_table(block: &str) -> Option<Table> {
    let mut lines = block.lines().skip_while(|l| l.trim().is_empty());
    let header_line = lines.next()?;
    if !header_line.contains('|') {
        return None;
    }
    let separator_line = lines.next()?;
    if !separator_line.contains('-') {
        return None;
    }
    let header = split_table_row(header_line);
    if header.is_empty() {
        return None;
    }
    let cols = header.len();
    let mut aligns: Vec<ColumnAlign> = split_table_row(separator_line)
        .iter()
        .map(|c| parse_separator_cell(c))
        .collect::<Option<Vec<_>>>()?;
    aligns.resize(cols, ColumnAlign::None);
    aligns.truncate(cols);

    let mut cells = vec![header];
    for line in lines {
        if line.trim().is_empty() {
            break;
        }
        let mut row = split_table_row(line);
        row.resize(cols, String::new());
        row.truncate(cols);
        cells.push(row);
    }
    Some(Table { cells, aligns })
}

/// Renders a table back to Markdown (no trailing newline). Pipes inside
/// cells are escaped and newlines become spaces.
pub fn render_table(table: &Table) -> String {
    let cols = table.cols().max(1);
    let escape = |cell: &str| cell.replace(['\r', '\n'], " ").replace('|', "\\|");
    let render_row = |row: &[String]| {
        let mut parts: Vec<String> = (0..cols)
            .map(|i| escape(row.get(i).map_or("", String::as_str)))
            .collect();
        for part in &mut parts {
            if part.is_empty() {
                *part = " ".to_string();
            }
        }
        format!("| {} |", parts.join(" | "))
    };
    let separator: Vec<&str> = (0..cols)
        .map(|i| match table.aligns.get(i).copied().unwrap_or_default() {
            ColumnAlign::None => "---",
            ColumnAlign::Left => ":---",
            ColumnAlign::Center => ":---:",
            ColumnAlign::Right => "---:",
        })
        .collect();

    let mut out = String::new();
    let header: &[String] = table.cells.first().map_or(&[], Vec::as_slice);
    out.push_str(&render_row(header));
    out.push_str(&format!("\n| {} |", separator.join(" | ")));
    for row in table.cells.iter().skip(1) {
        out.push('\n');
        out.push_str(&render_row(row));
    }
    out
}

fn padded_table(table: &Table) -> Table {
    let cols = table.cols().max(1);
    let mut out = table.clone();
    if out.cells.is_empty() {
        out.cells.push(vec![String::new(); cols]);
    }
    for row in &mut out.cells {
        row.resize(cols, String::new());
    }
    out.aligns.resize(cols, ColumnAlign::None);
    out
}

/// Returns a copy with an empty row inserted at `at` (clamped so the
/// header row stays first: `at` 0 inserts right below the header).
pub fn table_add_row(table: &Table, at: usize) -> Table {
    let mut out = padded_table(table);
    let cols = out.cols();
    let at = at.clamp(1, out.cells.len());
    out.cells.insert(at, vec![String::new(); cols]);
    out
}

/// Returns a copy with an empty column inserted at `at` (clamped to
/// `0..=cols`), with default alignment.
pub fn table_add_col(table: &Table, at: usize) -> Table {
    let mut out = padded_table(table);
    let at = at.min(out.cols());
    for row in &mut out.cells {
        row.insert(at, String::new());
    }
    out.aligns.insert(at, ColumnAlign::None);
    out
}

/// Returns a copy without row `at`. The header row (0) and out-of-range
/// indices are a no-op.
pub fn table_delete_row(table: &Table, at: usize) -> Table {
    let mut out = padded_table(table);
    if at > 0 && at < out.cells.len() {
        out.cells.remove(at);
    }
    out
}

/// Returns a copy without column `at`. Deleting the last remaining
/// column or an out-of-range index is a no-op.
pub fn table_delete_col(table: &Table, at: usize) -> Table {
    let mut out = padded_table(table);
    if out.cols() > 1 && at < out.cols() {
        for row in &mut out.cells {
            row.remove(at);
        }
        out.aligns.remove(at);
    }
    out
}

/// Returns a copy with column `col` set to `align` (no-op out of range).
pub fn table_set_align_col(table: &Table, col: usize, align: ColumnAlign) -> Table {
    let mut out = padded_table(table);
    if col < out.aligns.len() {
        out.aligns[col] = align;
    }
    out
}

/// Finds the byte range of the Markdown table containing `cursor`, if
/// any, so the editor can parse / replace exactly that block.
pub fn table_block_range(text: &str, cursor: usize) -> Option<Range<usize>> {
    let cursor = floor_boundary(text, cursor);
    let lines = all_lines(text);
    let (cursor_line, _) = touched_lines(&lines, &(cursor..cursor));
    let has_pipe = |i: usize| text[lines[i].start..lines[i].content_end].contains('|');
    if !has_pipe(cursor_line) {
        return None;
    }
    // Contiguous pipe-line run around the cursor.
    let mut run_first = cursor_line;
    while run_first > 0 && has_pipe(run_first - 1) {
        run_first -= 1;
    }
    let mut run_last = cursor_line;
    while run_last + 1 < lines.len() && has_pipe(run_last + 1) {
        run_last += 1;
    }
    // Prefer the largest sub-range containing the cursor that parses.
    let mut best: Option<(usize, usize)> = None;
    for first in run_first..=cursor_line {
        for last in cursor_line..=run_last {
            if last - first < 1 {
                continue;
            }
            let segment = &text[lines[first].start..lines[last].content_end];
            if parse_table(segment).is_some() {
                let better = match best {
                    None => true,
                    Some((bf, bl)) => {
                        (last - first) > (bl - bf) || ((last - first) == (bl - bf) && first < bf)
                    }
                };
                if better {
                    best = Some((first, last));
                }
            }
        }
    }
    best.map(|(first, last)| lines[first].start..lines[last].content_end)
}

// ---------------------------------------------------------------------------
// Headings / table of contents
// ---------------------------------------------------------------------------

/// One ATX heading found in a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub title: String,
    /// GitHub-style anchor slug, deduplicated within the document.
    pub slug: String,
    /// Byte offset of the heading line, for outline click-to-jump.
    pub offset: usize,
}

/// Strips inline Markdown (emphasis, code, links, images, HTML tags)
/// leaving the visible text.
fn clean_inline(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '!' if chars.get(i + 1) == Some(&'[') => {
                i += 1; // fall through to link handling next round
            }
            '[' => {
                // [label](url) / [label][ref] -> label
                if let Some(close) = (i + 1..chars.len()).find(|&j| chars[j] == ']') {
                    let label: String = chars[i + 1..close].iter().collect();
                    out.push_str(&clean_inline(&label));
                    i = close + 1;
                    if chars.get(i) == Some(&'(') {
                        while i < chars.len() && chars[i] != ')' {
                            i += 1;
                        }
                        i = (i + 1).min(chars.len());
                    } else if chars.get(i) == Some(&'[') {
                        while i < chars.len() && chars[i] != ']' {
                            i += 1;
                        }
                        i = (i + 1).min(chars.len());
                    }
                } else {
                    out.push('[');
                    i += 1;
                }
            }
            '<' => {
                if let Some(close) = (i + 1..chars.len()).find(|&j| chars[j] == '>') {
                    i = close + 1;
                } else {
                    out.push('<');
                    i += 1;
                }
            }
            '*' | '`' | '~' => {
                i += 1;
            }
            '=' if chars.get(i + 1) == Some(&'=') => {
                i += 2;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out.trim().to_string()
}

/// GitHub-style anchor slug for a heading title: lowercased, spaces to
/// `-`, punctuation dropped, CJK and other alphanumerics kept.
pub fn heading_slug(title: &str) -> String {
    let mut slug = String::new();
    let mut last_was_dash = true; // also trims leading dashes
    for c in title.chars() {
        if c.is_alphanumeric() || c == '_' {
            slug.extend(c.to_lowercase());
            last_was_dash = false;
        } else if (c.is_whitespace() || c == '-') && !last_was_dash {
            slug.push('-');
            last_was_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "heading".to_string()
    } else {
        slug
    }
}

/// All ATX headings in `text`, skipping fenced code blocks.
pub fn headings(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut slug_counts: HashMap<String, usize> = HashMap::new();
    let mut fence: Option<char> = None;
    let lines = all_lines(text);
    for line in &lines {
        let content = &text[line.start..line.content_end];
        let trimmed = content.trim_start();
        // Fenced code tracking (``` or ~~~).
        let fence_char = if trimmed.starts_with("```") {
            Some('`')
        } else if trimmed.starts_with("~~~") {
            Some('~')
        } else {
            None
        };
        if let Some(c) = fence_char {
            match fence {
                None => fence = Some(c),
                Some(open) if open == c => fence = None,
                _ => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let indent = content.len() - trimmed.len();
        if indent > 3 {
            continue;
        }
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if !(1..=6).contains(&hashes) {
            continue;
        }
        let after = &trimmed[hashes..];
        if !after.is_empty() && !after.starts_with([' ', '\t']) {
            continue;
        }
        let mut title = after.trim();
        // Strip a closing hash run: "## Title ##"
        if let Some(pos) = title.rfind(" #")
            && title[pos + 1..].chars().all(|c| c == '#')
        {
            title = title[..pos].trim_end();
        }
        let title = clean_inline(title);
        if title.is_empty() {
            continue;
        }
        let base = heading_slug(&title);
        let count = slug_counts.entry(base.clone()).or_insert(0);
        let slug = if *count == 0 {
            base
        } else {
            format!("{base}-{count}")
        };
        *count += 1;
        out.push(Heading {
            level: hashes as u8,
            title,
            slug,
            offset: line.start,
        });
    }
    out
}

/// Generates a Markdown table of contents from the headings in `text`:
/// an indented link list with anchor slugs, indented relative to the
/// shallowest heading. Empty when the document has no headings.
pub fn toc(text: &str) -> String {
    let found = headings(text);
    if found.is_empty() {
        return String::new();
    }
    let base = found.iter().map(|h| h.level).min().unwrap_or(1);
    found
        .iter()
        .map(|h| {
            format!(
                "{}- [{}](#{})",
                "  ".repeat((h.level - base) as usize),
                h.title,
                h.slug
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// Word count
// ---------------------------------------------------------------------------

fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{1100}'..='\u{11FF}'   // Hangul jamo
        | '\u{3040}'..='\u{30FF}' // Hiragana + Katakana
        | '\u{3400}'..='\u{4DBF}' // Han extension A
        | '\u{4E00}'..='\u{9FFF}' // Han
        | '\u{AC00}'..='\u{D7AF}' // Hangul syllables
        | '\u{F900}'..='\u{FAFF}' // Han compatibility
    )
}

/// Counts `(chars_no_space, words)` for mixed Chinese / English text.
/// Each CJK character counts as one word; runs of other alphanumerics
/// (with internal `'`, `-`, `.`, `_` joiners, so `don't`, `well-known`,
/// `3.14`, `snake_case` each count once) count as one word.
pub fn word_count(text: &str) -> (usize, usize) {
    let mut counter = WordCounter::default();
    counter.push_str(text);
    counter.finish()
}

/// Incremental [`word_count`] over chunks (document blocks): the
/// count of the concatenation without building it. Joining a
/// 100k-line document into one String just to count it cost a
/// full copy per status-bar frame; feeding block texts through
/// this keeps the same numbers with no allocation. The
/// `in_word` state carries across chunk boundaries, so a word
/// split between blocks still counts once.
#[derive(Clone, Copy, Debug, Default)]
pub struct WordCounter {
    chars_no_space: usize,
    words: usize,
    in_word: bool,
}

impl WordCounter {
    #[inline]
    pub fn push_str(&mut self, text: &str) {
        // Byte loop with an ASCII fast path: the char-by-char
        // Unicode property lookups (is_whitespace /
        // is_alphanumeric per char) cost ~21ms on a 100k-line
        // document, more than a whole frame. ASCII bytes take
        // table-free checks; multi-byte chars decode and take
        // the exact original path, so counts are unchanged.
        let bytes = text.as_bytes();
        let mut i = 0;
        // Local accumulators: per-char field traffic through
        // &mut self kept the loop memory-bound.
        let mut chars_no_space = self.chars_no_space;
        let mut words = self.words;
        let mut in_word = self.in_word;
        while i < bytes.len() {
            let byte = bytes[i];
            if byte.is_ascii() {
                i += 1;
                // char::is_whitespace also covers U+000B, which
                // is_ascii_whitespace does not.
                if !byte.is_ascii_whitespace() && byte != 0x0b {
                    chars_no_space += 1;
                }
                if byte.is_ascii_alphanumeric() {
                    if !in_word {
                        words += 1;
                        in_word = true;
                    }
                } else if matches!(byte, b'\'' | b'-' | b'.' | b'_') && in_word {
                    // Joiner inside a word (see below).
                } else {
                    in_word = false;
                }
                continue;
            }
            // Manual 3-byte decode: Han/Hiragana/Katakana/
            // Hangul are all 3-byte UTF-8, and decoding through
            // chars() plus range matching cost ~12ns/char
            // (23ms over a 100k-line document). The code point
            // falls out of the bytes directly; only non-CJK
            // chars pay for a real char + property lookups.
            if (0xe0..=0xef).contains(&byte) && i + 2 < bytes.len() {
                let cp = ((byte as u32 & 0x0f) << 12)
                    | ((bytes[i + 1] as u32 & 0x3f) << 6)
                    | (bytes[i + 2] as u32 & 0x3f);
                if (0x4e00..=0x9fff).contains(&cp)
                    || (0x3400..=0x4dbf).contains(&cp)
                    || (0x3040..=0x30ff).contains(&cp)
                    || (0xac00..=0xd7af).contains(&cp)
                    || (0xf900..=0xfaff).contains(&cp)
                {
                    i += 3;
                    chars_no_space += 1;
                    words += 1;
                    in_word = false;
                    continue;
                }
                // Common punctuation blocks (fullwidth / CJK /
                // general punctuation): verified non-whitespace
                // and non-alphanumeric outside the exclusions
                // below, so they take the separator path without
                // Unicode property lookups. These were the bulk
                // of the remaining scan cost — every Chinese
                // paragraph carries several ，。：；.
                let punctuation = match cp {
                    0x3001..=0x303f => !matches!(
                        cp,
                        0x3005
                            | 0x3006
                            | 0x3007
                            | 0x3021..=0x3029
                            | 0x3031..=0x3035
                            | 0x3038..=0x303c
                    ),
                    0xff01..=0xff65 => !matches!(
                        cp,
                        0xff10..=0xff19 | 0xff21..=0xff3a | 0xff41..=0xff5a
                    ),
                    0x2000..=0x206f => !matches!(
                        cp,
                        0x2000..=0x200a | 0x2019 | 0x2028 | 0x2029 | 0x202f | 0x205f
                    ),
                    0xfe30..=0xfe6f => true,
                    _ => false,
                };
                if punctuation {
                    i += 3;
                    chars_no_space += 1;
                    in_word = false;
                    continue;
                }
            }
            let c = text[i..].chars().next().unwrap_or('\u{fffd}');
            i += c.len_utf8();
            if is_cjk(c) {
                // Remaining CJK (Hangul jamo, extension planes):
                // never whitespace, one word each.
                chars_no_space += 1;
                words += 1;
                in_word = false;
                continue;
            }
            if !c.is_whitespace() {
                chars_no_space += 1;
            }
            if c.is_alphanumeric() {
                if !in_word {
                    words += 1;
                    in_word = true;
                }
            } else if c == '\u{2019}' && in_word {
                // Joiner inside a word; the word continues if more
                // alphanumerics follow, otherwise the next separator or the
                // end of text closes it (it was already counted).
            } else {
                in_word = false;
            }
        }
        self.chars_no_space = chars_no_space;
        self.words = words;
        self.in_word = in_word;
    }

    pub fn finish(self) -> (usize, usize) {
        (self.chars_no_space, self.words)
    }
}

/// [`word_count`] over a selection range of `text`.
pub fn word_count_range(text: &str, range: Range<usize>) -> (usize, usize) {
    let range = clamp_range(text, range);
    word_count(&text[range])
}

// ---------------------------------------------------------------------------
// Mermaid parsing (flowchart + sequence, tolerant of unknown lines)
// ---------------------------------------------------------------------------

/// Which Mermaid diagram family a source belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MermaidKind {
    #[default]
    Flowchart,
    Sequence,
}

/// Flowchart node shape from its bracket style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NodeShape {
    /// `A[文本]`
    #[default]
    Rectangle,
    /// `A(文本)`
    Rounded,
    /// `A{文本}`
    Diamond,
    /// `A((文本))`
    Circle,
    /// `A([文本])`
    Stadium,
    /// `A[[文本]]`
    Subroutine,
    /// `A[(文本)]`
    Database,
    /// `A>文本]`
    Flag,
}

/// Flowchart edge line style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EdgeStyle {
    /// `-->`
    #[default]
    Arrow,
    /// `---`
    Line,
    /// `-.->`
    DottedArrow,
    /// `-.-`
    DottedLine,
    /// `==>`
    ThickArrow,
    /// `===`
    ThickLine,
    /// `--x`
    Cross,
    /// `--o`
    CircleEnd,
}

/// Sequence-diagram message arrow style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MessageArrow {
    /// `->>`
    #[default]
    SolidArrow,
    /// `-->>`
    DashedArrow,
    /// `->`
    Solid,
    /// `-->`
    Dashed,
    /// `-x`
    Cross,
    /// `--x`
    DashedCross,
    /// `-)`
    Async,
    /// `--)`
    DashedAsync,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidNode {
    pub id: String,
    pub label: String,
    pub shape: NodeShape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub style: EdgeStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidParticipant {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidMessage {
    pub from: String,
    pub to: String,
    pub text: String,
    pub arrow: MessageArrow,
}

/// A parsed Mermaid diagram, ready for native rendering. Flowcharts fill
/// `nodes` / `edges` / `direction`; sequence diagrams fill
/// `participants` / `messages`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MermaidDiagram {
    pub kind: MermaidKind,
    /// Flowchart direction (`TD`, `LR`, …) when declared.
    pub direction: Option<String>,
    pub nodes: Vec<MermaidNode>,
    pub edges: Vec<MermaidEdge>,
    pub participants: Vec<MermaidParticipant>,
    pub messages: Vec<MermaidMessage>,
}

impl MermaidDiagram {
    fn upsert_node(&mut self, id: &str, label: Option<(&str, NodeShape)>) {
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == id) {
            if let Some((label, shape)) = label {
                node.label = label.to_string();
                node.shape = shape;
            }
        } else {
            let (label, shape) = match label {
                Some((label, shape)) => (label.to_string(), shape),
                None => (id.to_string(), NodeShape::Rectangle),
            };
            self.nodes.push(MermaidNode {
                id: id.to_string(),
                label,
                shape,
            });
        }
    }

    fn upsert_participant(&mut self, id: &str, label: Option<&str>) {
        if let Some(p) = self.participants.iter_mut().find(|p| p.id == id) {
            if let Some(label) = label {
                p.label = label.to_string();
            }
        } else {
            self.participants.push(MermaidParticipant {
                id: id.to_string(),
                label: label.unwrap_or(id).to_string(),
            });
        }
    }
}

fn unquote(label: &str) -> &str {
    let label = label.trim();
    label
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(label)
}

/// Parses one node spec at `pos`: an id plus optional shaped label.
/// Advances `pos` past the spec. Returns `(id, Option<(label, shape)>)`.
fn parse_node_spec<'a>(
    s: &'a str,
    pos: &mut usize,
) -> Option<(String, Option<(&'a str, NodeShape)>)> {
    let rest = &s[*pos..];
    let rest = rest.trim_start();
    *pos = s.len() - rest.len();
    let id_len: usize = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(|c| c.len_utf8())
        .sum();
    if id_len == 0 {
        return None;
    }
    let id = rest[..id_len].to_string();
    *pos += id_len;
    let after = &s[*pos..];
    const SHAPES: &[(&str, &str, NodeShape)] = &[
        ("((", "))", NodeShape::Circle),
        ("([", "])", NodeShape::Stadium),
        ("[[", "]]", NodeShape::Subroutine),
        ("[(", ")]", NodeShape::Database),
        ("[", "]", NodeShape::Rectangle),
        ("(", ")", NodeShape::Rounded),
        ("{", "}", NodeShape::Diamond),
        (">", "]", NodeShape::Flag),
    ];
    for (open, close, shape) in SHAPES {
        if let Some(inner_start) = after.strip_prefix(open) {
            if let Some(close_at) = inner_start.find(close) {
                let label = unquote(&inner_start[..close_at]);
                *pos += open.len() + close_at + close.len();
                return Some((id, Some((label, *shape))));
            }
            // Unclosed bracket: treat as a bare reference.
            return Some((id, None));
        }
    }
    Some((id, None))
}

/// Parses an edge operator at `pos`, including `-- label -->` forms and a
/// trailing `|label|`. Returns `(style, label)`; `None` if no operator.
fn parse_edge_operator(s: &str, pos: &mut usize) -> Option<(EdgeStyle, Option<String>)> {
    let rest = s[*pos..].trim_start();
    let mut consumed = s.len() - rest.len() - *pos;
    let (style, op_len, mut label) = if let Some(r) = rest.strip_prefix("-.->") {
        let _ = r;
        (EdgeStyle::DottedArrow, 4, None)
    } else if rest.starts_with("-.-") {
        (EdgeStyle::DottedLine, 3, None)
    } else if rest.starts_with("-->") {
        (EdgeStyle::Arrow, 3, None)
    } else if rest.starts_with("---") {
        (EdgeStyle::Line, 3, None)
    } else if rest.starts_with("--x") {
        (EdgeStyle::Cross, 3, None)
    } else if rest.starts_with("--o") {
        (EdgeStyle::CircleEnd, 3, None)
    } else if rest.starts_with("==>") {
        (EdgeStyle::ThickArrow, 3, None)
    } else if rest.starts_with("===") {
        (EdgeStyle::ThickLine, 3, None)
    } else if let Some(after) = rest.strip_prefix("--") {
        // -- label --> / -- label ---
        if let Some(end) = after.find("-->") {
            (
                EdgeStyle::Arrow,
                2 + end + 3,
                Some(unquote(after[..end].trim()).to_string()),
            )
        } else {
            let end = after.find("---")?;
            (
                EdgeStyle::Line,
                2 + end + 3,
                Some(unquote(after[..end].trim()).to_string()),
            )
        }
    } else if let Some(after) = rest.strip_prefix("-.") {
        // -. label .-> / -. label .-
        if let Some(end) = after.find(".->") {
            (
                EdgeStyle::DottedArrow,
                2 + end + 3,
                Some(unquote(after[..end].trim()).to_string()),
            )
        } else {
            let end = after.find(".-")?;
            (
                EdgeStyle::DottedLine,
                2 + end + 2,
                Some(unquote(after[..end].trim()).to_string()),
            )
        }
    } else {
        let after = rest.strip_prefix("==")?;
        {
            let end = after.find("==>")?;
            (
                EdgeStyle::ThickArrow,
                2 + end + 3,
                Some(unquote(after[..end].trim()).to_string()),
            )
        }
    };
    consumed += op_len;
    // Optional |label| right after the operator.
    let tail = &rest[op_len..];
    let tail_trimmed = tail.trim_start();
    if let Some(after_pipe) = tail_trimmed.strip_prefix('|')
        && let Some(end) = after_pipe.find('|')
    {
        label = Some(unquote(after_pipe[..end].trim()).to_string());
        consumed += (tail.len() - tail_trimmed.len()) + 1 + end + 1;
    }
    if let Some(l) = &label
        && l.is_empty()
    {
        label = None;
    }
    *pos += consumed;
    Some((style, label))
}

/// Splits a flowchart line into statements on `;` outside brackets/quotes.
fn split_statements(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut in_quote = false;
    let mut start = 0usize;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_quote = !in_quote,
            '[' | '(' | '{' if !in_quote => depth += 1,
            ']' | ')' | '}' if !in_quote => depth -= 1,
            ';' if !in_quote && depth <= 0 => {
                parts.push(&line[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&line[start..]);
    parts
}

fn parse_flowchart_statement(diagram: &mut MermaidDiagram, statement: &str) {
    let statement = statement.trim();
    if statement.is_empty() {
        return;
    }
    let first_word = statement.split_whitespace().next().unwrap_or("");
    if matches!(
        first_word,
        "subgraph"
            | "end"
            | "classDef"
            | "class"
            | "style"
            | "click"
            | "linkStyle"
            | "direction"
            | "accTitle"
            | "accDescr"
    ) {
        return;
    }
    let mut pos = 0usize;
    let Some((id, label)) = parse_node_spec(statement, &mut pos) else {
        return;
    };
    diagram.upsert_node(&id, label);
    let mut prev_set = vec![id];
    while let Some((style, label)) = parse_edge_operator(statement, &mut pos) {
        // One or more targets joined by '&'.
        let mut targets = Vec::new();
        while let Some((id, node_label)) = parse_node_spec(statement, &mut pos) {
            diagram.upsert_node(&id, node_label);
            targets.push(id);
            let tail = statement[pos..].trim_start();
            if let Some(after_amp) = tail.strip_prefix('&') {
                pos = statement.len() - after_amp.len();
            } else {
                break;
            }
        }
        if targets.is_empty() {
            break;
        }
        for from in &prev_set {
            for to in &targets {
                let edge = MermaidEdge {
                    from: from.clone(),
                    to: to.clone(),
                    label: label.clone(),
                    style,
                };
                if !diagram.edges.contains(&edge) {
                    diagram.edges.push(edge);
                }
            }
        }
        prev_set = targets;
    }
}

fn parse_sequence_line(diagram: &mut MermaidDiagram, line: &str) {
    let line = line.trim().trim_end_matches(';').trim();
    if line.is_empty() {
        return;
    }
    let first_word = line.split_whitespace().next().unwrap_or("");
    match first_word {
        "participant" | "actor" => {
            let rest = line[first_word.len()..].trim();
            if rest.is_empty() {
                return;
            }
            if let Some((id, label)) = rest.split_once(" as ") {
                diagram.upsert_participant(id.trim(), Some(unquote(label.trim())));
            } else {
                let id = rest.split_whitespace().next().unwrap_or("");
                if !id.is_empty() {
                    diagram.upsert_participant(id, None);
                }
            }
            return;
        }
        "autonumber" | "activate" | "deactivate" | "loop" | "alt" | "opt" | "par" | "and"
        | "else" | "end" | "rect" | "box" | "Note" | "note" | "create" | "destroy" => return,
        _ => {}
    }
    const ARROWS: &[(&str, MessageArrow)] = &[
        ("-->>", MessageArrow::DashedArrow),
        ("->>", MessageArrow::SolidArrow),
        ("--x", MessageArrow::DashedCross),
        ("-x", MessageArrow::Cross),
        ("--)", MessageArrow::DashedAsync),
        ("-)", MessageArrow::Async),
        ("-->", MessageArrow::Dashed),
        ("->", MessageArrow::Solid),
    ];
    // Earliest arrow occurrence wins; longest pattern breaks ties.
    let mut found: Option<(usize, &str, MessageArrow)> = None;
    for (pattern, arrow) in ARROWS {
        if let Some(at) = line.find(pattern) {
            let better = match found {
                None => true,
                Some((best_at, best_pattern, _)) => {
                    at < best_at || (at == best_at && pattern.len() > best_pattern.len())
                }
            };
            if better {
                found = Some((at, pattern, *arrow));
            }
        }
    }
    let Some((at, pattern, arrow)) = found else {
        return;
    };
    let from = line[..at].trim();
    let from = from.split_whitespace().last().unwrap_or("");
    let rest = &line[at + pattern.len()..];
    let Some((to_part, text)) = rest.split_once(':') else {
        return;
    };
    let to = to_part
        .trim()
        .trim_start_matches(['+', '-'])
        .split_whitespace()
        .next()
        .unwrap_or("");
    if from.is_empty() || to.is_empty() {
        return;
    }
    diagram.upsert_participant(from, None);
    diagram.upsert_participant(to, None);
    diagram.messages.push(MermaidMessage {
        from: from.to_string(),
        to: to.to_string(),
        text: text.trim().to_string(),
        arrow,
    });
}

/// One problem found in Mermaid source, located by 1-based line
/// within the ```mermaid block. The UI translates `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MermaidDiagnostic {
    pub line: usize,
    pub kind: MermaidProblem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MermaidProblem {
    /// First line is not flowchart/graph/sequenceDiagram.
    UnknownHeader,
    /// Brackets or quotes do not balance on this line.
    Unbalanced,
    /// Edge/message arrow with nothing after it.
    DanglingArrow,
    /// Sequence message without the `:` before its text.
    MissingColon,
    /// The block has no drawable content at all.
    Empty,
}

/// Locates likely Mermaid mistakes by line so the preview can point
/// at the offending line instead of silently dropping it (the
/// parser itself stays tolerant). Empty result = looks fine.
pub fn mermaid_diagnostics(src: &str) -> Vec<MermaidDiagnostic> {
    let mut out = Vec::new();
    let mut kind: Option<MermaidKind> = None;
    let mut saw_content = false;
    for (index, raw) in src.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        saw_content = true;
        if kind.is_none() {
            if line.starts_with("sequenceDiagram") {
                kind = Some(MermaidKind::Sequence);
                continue;
            }
            if line.starts_with("flowchart") || line.starts_with("graph") {
                kind = Some(MermaidKind::Flowchart);
                continue;
            }
            out.push(MermaidDiagnostic {
                line: line_no,
                kind: MermaidProblem::UnknownHeader,
            });
            kind = Some(MermaidKind::Flowchart);
            // fall through: still check this line as a statement
        }
        let mut depth = 0i32;
        let mut in_quote = false;
        for c in line.chars() {
            match c {
                '"' => in_quote = !in_quote,
                '[' | '(' | '{' if !in_quote => depth += 1,
                ']' | ')' | '}' if !in_quote => depth -= 1,
                _ => {}
            }
        }
        if depth != 0 || in_quote {
            out.push(MermaidDiagnostic {
                line: line_no,
                kind: MermaidProblem::Unbalanced,
            });
            continue;
        }
        match kind {
            Some(MermaidKind::Sequence) => {
                let arrows = ["-->>", "->>", "--x", "-x", "--)", "-)", "-->", "->"];
                if let Some(at) = arrows.iter().filter_map(|a| line.find(a)).min() {
                    let rest = &line[at..];
                    if !rest.contains(':') {
                        out.push(MermaidDiagnostic {
                            line: line_no,
                            kind: MermaidProblem::MissingColon,
                        });
                    }
                }
            }
            _ => {
                let trimmed = line.trim_end_matches(';').trim_end();
                if ["-->", "---", "-.->", "-.-", "==>", "--x", "--o", "<-->"]
                    .iter()
                    .any(|op| trimmed.ends_with(op))
                {
                    out.push(MermaidDiagnostic {
                        line: line_no,
                        kind: MermaidProblem::DanglingArrow,
                    });
                }
            }
        }
    }
    if !saw_content {
        out.push(MermaidDiagnostic {
            line: 1,
            kind: MermaidProblem::Empty,
        });
    }
    out
}

/// Parses Mermaid source (the body of a ```mermaid block) into a diagram
/// model for native rendering.
///
/// Flowcharts: `flowchart`/`graph` with direction (`TD`, `LR`, …), node
/// shapes `A[文本]` `A(文本)` `A{文本}` (plus circle/stadium/subroutine/
/// database/flag), edges `-->`, `---`, `-.->`, `-.-`, `==>`, `--x`,
/// `--o`, labels via `-->|标签|` or `-- 标签 -->`, chains and `&`
/// fan-out. Sequence diagrams: `participant A as 甲`, messages
/// `A->>B: 文本` and the dashed/cross/async arrow variants. Unknown
/// lines are ignored; this never panics on malformed input.
pub fn parse_mermaid(src: &str) -> MermaidDiagram {
    let mut diagram = MermaidDiagram::default();
    for raw_line in src.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("sequenceDiagram")
            && (rest.is_empty() || rest.starts_with([' ', '\t', ';']))
        {
            diagram.kind = MermaidKind::Sequence;
            continue;
        }
        let header = ["flowchart", "graph"].iter().find_map(|kw| {
            line.strip_prefix(kw).and_then(|rest| {
                if rest.is_empty() || rest.starts_with([' ', '\t', ';']) {
                    Some(rest.trim().trim_end_matches(';').trim())
                } else {
                    None
                }
            })
        });
        if let Some(rest) = header {
            diagram.kind = MermaidKind::Flowchart;
            let direction = rest.split_whitespace().next().unwrap_or("TD");
            diagram.direction = Some(direction.to_ascii_uppercase());
            continue;
        }
        match diagram.kind {
            MermaidKind::Flowchart => {
                for statement in split_statements(line) {
                    parse_flowchart_statement(&mut diagram, statement);
                }
            }
            MermaidKind::Sequence => parse_sequence_line(&mut diagram, line),
        }
    }
    diagram
}

// ---------------------------------------------------------------------------
// Math parsing (lightweight TeX subset for native typesetting)
// ---------------------------------------------------------------------------

/// One token of a parsed math expression. Layout is sequential:
/// `Superscript` / `Subscript` attach to the token before them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MathToken {
    /// Plain run of letters, digits, operators and spaces, e.g. `x + 2`.
    Text(String),
    /// A mapped symbol: `\alpha` → `α`, `\times` → `×`, `\sum` → `∑`.
    Symbol(char),
    /// A named function written upright: `sin`, `\log`, `\lim`, …
    Function(String),
    /// Unknown `\command`, preserved by name for fallback rendering.
    Command(String),
    /// `{…}` group.
    Group(Vec<MathToken>),
    /// `^{…}` / `^2`, attaches to the previous token.
    Superscript(Vec<MathToken>),
    /// `_{…}` / `_i`, attaches to the previous token.
    Subscript(Vec<MathToken>),
    /// `\frac{a}{b}` (also `\dfrac`, `\tfrac`).
    Fraction {
        numerator: Vec<MathToken>,
        denominator: Vec<MathToken>,
    },
    /// `\binom{n}{k}`.
    Binomial {
        top: Vec<MathToken>,
        bottom: Vec<MathToken>,
    },
    /// `\sqrt{x}` / `\sqrt[3]{x}`.
    Sqrt {
        index: Option<Vec<MathToken>>,
        radicand: Vec<MathToken>,
    },
    /// Accent command such as `\hat{x}`, `\vec{v}`, `\overline{AB}`.
    Accent {
        kind: String,
        content: Vec<MathToken>,
    },
    /// Font command such as `\mathrm{d}`, `\mathbf{v}`, `\text{说明}`.
    Styled {
        style: String,
        content: Vec<MathToken>,
    },
    /// Explicit spacing: `\,` `\;` `\:` `\quad` `\qquad`.
    Space,
    /// `\\` line break (matrix rows, aligned equations).
    LineBreak,
    /// `\begin{pmatrix} a & b \\ c & d \end{pmatrix}` and the
    /// bmatrix/vmatrix/Vmatrix/Bmatrix/matrix/cases/array/aligned
    /// environments. `kind` is the environment name; rows split on
    /// `\\`, cells on `&`, each cell parsed recursively (so nested
    /// fractions inside a matrix work).
    Matrix {
        kind: String,
        rows: Vec<Vec<Vec<MathToken>>>,
    },
}

/// Symbol table for `\command` → Unicode char.
fn math_symbol(name: &str) -> Option<char> {
    Some(match name {
        // Greek lowercase
        "alpha" => 'α',
        "beta" => 'β',
        "gamma" => 'γ',
        "delta" => 'δ',
        "epsilon" => 'ε',
        "varepsilon" => 'ε',
        "zeta" => 'ζ',
        "eta" => 'η',
        "theta" => 'θ',
        "vartheta" => 'ϑ',
        "iota" => 'ι',
        "kappa" => 'κ',
        "lambda" => 'λ',
        "mu" => 'μ',
        "nu" => 'ν',
        "xi" => 'ξ',
        "pi" => 'π',
        "rho" => 'ρ',
        "sigma" => 'σ',
        "tau" => 'τ',
        "upsilon" => 'υ',
        "phi" => 'φ',
        "varphi" => 'φ',
        "chi" => 'χ',
        "psi" => 'ψ',
        "omega" => 'ω',
        // Greek uppercase
        "Gamma" => 'Γ',
        "Delta" => 'Δ',
        "Theta" => 'Θ',
        "Lambda" => 'Λ',
        "Xi" => 'Ξ',
        "Pi" => 'Π',
        "Sigma" => 'Σ',
        "Upsilon" => 'Υ',
        "Phi" => 'Φ',
        "Psi" => 'Ψ',
        "Omega" => 'Ω',
        // Operators and relations
        "times" => '×',
        "cdot" => '·',
        "div" => '÷',
        "pm" => '±',
        "mp" => '∓',
        "leq" | "le" => '≤',
        "geq" | "ge" => '≥',
        "neq" | "ne" => '≠',
        "approx" => '≈',
        "equiv" => '≡',
        "sim" => '∼',
        "simeq" => '≃',
        "cong" => '≅',
        "propto" => '∝',
        "infty" => '∞',
        "partial" => '∂',
        "nabla" => '∇',
        "sum" => '∑',
        "prod" => '∏',
        "int" => '∫',
        "oint" => '∮',
        "in" => '∈',
        "notin" => '∉',
        "subset" => '⊂',
        "supset" => '⊃',
        "subseteq" => '⊆',
        "supseteq" => '⊇',
        "cup" => '∪',
        "cap" => '∩',
        "emptyset" => '∅',
        "forall" => '∀',
        "exists" => '∃',
        "neg" => '¬',
        "land" | "wedge" => '∧',
        "lor" | "vee" => '∨',
        "oplus" => '⊕',
        "otimes" => '⊗',
        "perp" => '⊥',
        "parallel" => '∥',
        "angle" => '∠',
        "triangle" => '△',
        "prime" => '′',
        "degree" => '°',
        "to" | "rightarrow" => '→',
        "leftarrow" => '←',
        "Rightarrow" => '⇒',
        "Leftarrow" => '⇐',
        "Leftrightarrow" => '⇔',
        "leftrightarrow" => '↔',
        "mapsto" => '↦',
        "longrightarrow" => '⟶',
        "uparrow" => '↑',
        "downarrow" => '↓',
        "cdots" => '⋯',
        "ldots" | "dots" => '…',
        "vdots" => '⋮',
        "ddots" => '⋱',
        "aleph" => 'ℵ',
        "hbar" => 'ℏ',
        "ell" => 'ℓ',
        "Re" => 'ℜ',
        "Im" => 'ℑ',
        _ => return None,
    })
}

fn is_math_function(name: &str) -> bool {
    matches!(
        name,
        "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "log"
            | "ln"
            | "lg"
            | "exp"
            | "lim"
            | "max"
            | "min"
            | "sup"
            | "inf"
            | "det"
            | "dim"
            | "ker"
            | "gcd"
            | "arg"
            | "deg"
    )
}

/// Emits a plain-text run, splitting out bare function names (`sin`,
/// `log`, …) as [`MathToken::Function`] so they render upright.
fn push_plain(plain: &mut String, tokens: &mut Vec<MathToken>) {
    if plain.is_empty() {
        return;
    }
    let text = std::mem::take(plain);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut segment_start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].1.is_alphabetic() {
            let word_start = chars[i].0;
            while i < chars.len() && chars[i].1.is_alphabetic() {
                i += 1;
            }
            let word_end = chars.get(i).map_or(text.len(), |c| c.0);
            let word = &text[word_start..word_end];
            if is_math_function(word) {
                if segment_start < word_start {
                    tokens.push(MathToken::Text(text[segment_start..word_start].to_string()));
                }
                tokens.push(MathToken::Function(word.to_string()));
                segment_start = word_end;
            }
        } else {
            i += 1;
        }
    }
    if segment_start < text.len() {
        tokens.push(MathToken::Text(text[segment_start..].to_string()));
    }
}

struct MathParser {
    chars: Vec<char>,
    pos: usize,
}

impl MathParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn skip_spaces(&mut self) {
        while self.peek() == Some(' ') {
            self.pos += 1;
        }
    }

    /// Parses a sequence until `stop` (consumed) or end of input.
    fn parse_seq(&mut self, stop: Option<char>) -> Vec<MathToken> {
        let mut tokens = Vec::new();
        let mut plain = String::new();
        let flush = |plain: &mut String, tokens: &mut Vec<MathToken>| {
            push_plain(plain, tokens);
        };
        while let Some(c) = self.peek() {
            if Some(c) == stop {
                self.pos += 1;
                break;
            }
            match c {
                '\\' => {
                    flush(&mut plain, &mut tokens);
                    if let Some(token) = self.parse_command() {
                        tokens.push(token);
                    }
                }
                '^' => {
                    flush(&mut plain, &mut tokens);
                    self.pos += 1;
                    tokens.push(MathToken::Superscript(self.parse_arg()));
                }
                '_' => {
                    flush(&mut plain, &mut tokens);
                    self.pos += 1;
                    tokens.push(MathToken::Subscript(self.parse_arg()));
                }
                '{' => {
                    flush(&mut plain, &mut tokens);
                    self.pos += 1;
                    tokens.push(MathToken::Group(self.parse_seq(Some('}'))));
                }
                '}' => {
                    // Unmatched closing brace: drop it.
                    self.pos += 1;
                }
                _ => {
                    plain.push(c);
                    self.pos += 1;
                }
            }
        }
        flush(&mut plain, &mut tokens);
        tokens
    }

    /// Parses one argument: a `{…}` group, a single command, or a
    /// single character (`\frac12`, `x^2`).
    fn parse_arg(&mut self) -> Vec<MathToken> {
        self.skip_spaces();
        match self.peek() {
            None => Vec::new(),
            Some('{') => {
                self.pos += 1;
                self.parse_seq(Some('}'))
            }
            Some('\\') => self.parse_command().into_iter().collect(),
            Some(c) => {
                self.pos += 1;
                vec![MathToken::Text(c.to_string())]
            }
        }
    }

    /// Raw contents of a `{…}` group (for `\text{…}`, `\begin{…}`).
    fn parse_raw_group(&mut self) -> String {
        self.skip_spaces();
        if self.peek() != Some('{') {
            return String::new();
        }
        self.pos += 1;
        let mut depth = 1i32;
        let mut out = String::new();
        while let Some(c) = self.bump() {
            match c {
                '{' => {
                    depth += 1;
                    out.push(c);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push(c);
                }
                _ => out.push(c),
            }
        }
        out
    }

    /// Collects raw text up to the matching `\end{env}` (nested
    /// same-name environments counted), consuming the end marker.
    fn collect_env_body(&mut self, env: &str) -> String {
        let begin = format!("\\begin{{{env}}}");
        let end = format!("\\end{{{env}}}");
        let rest: String = self.chars[self.pos..].iter().collect();
        let mut depth = 1i32;
        let mut idx = 0usize;
        while idx < rest.len() {
            if rest[idx..].starts_with(&begin) {
                depth += 1;
                idx += begin.len();
            } else if rest[idx..].starts_with(&end) {
                depth -= 1;
                if depth == 0 {
                    let body = rest[..idx].to_owned();
                    self.pos += rest[..idx + end.len()].chars().count();
                    return body;
                }
                idx += end.len();
            } else {
                idx += rest[idx..].chars().next().map_or(1, char::len_utf8);
            }
        }
        self.pos = self.chars.len();
        rest
    }

    /// Parses a `\command` (the backslash is at `pos`).
    fn parse_command(&mut self) -> Option<MathToken> {
        debug_assert_eq!(self.peek(), Some('\\'));
        self.pos += 1;
        let first = self.peek()?;
        if !first.is_alphabetic() {
            // Escaped single character: \{ \% \\ \, \; …
            self.pos += 1;
            return Some(match first {
                '\\' => MathToken::LineBreak,
                ',' | ';' | ':' | ' ' | '!' => MathToken::Space,
                other => MathToken::Text(other.to_string()),
            });
        }
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_alphabetic()) {
            self.pos += 1;
        }
        let name: String = self.chars[start..self.pos].iter().collect();
        match name.as_str() {
            "frac" | "dfrac" | "tfrac" => {
                let numerator = self.parse_arg();
                let denominator = self.parse_arg();
                Some(MathToken::Fraction {
                    numerator,
                    denominator,
                })
            }
            "binom" => {
                let top = self.parse_arg();
                let bottom = self.parse_arg();
                Some(MathToken::Binomial { top, bottom })
            }
            "sqrt" => {
                self.skip_spaces();
                let index = if self.peek() == Some('[') {
                    self.pos += 1;
                    Some(self.parse_seq(Some(']')))
                } else {
                    None
                };
                let radicand = self.parse_arg();
                Some(MathToken::Sqrt { index, radicand })
            }
            "text" | "mbox" => {
                let raw = self.parse_raw_group();
                Some(MathToken::Styled {
                    style: name,
                    content: vec![MathToken::Text(raw)],
                })
            }
            "mathrm" | "mathbf" | "mathit" | "mathbb" | "mathcal" | "mathfrak" | "boldsymbol"
            | "operatorname" | "textbf" | "textit" => {
                let content = self.parse_arg();
                Some(MathToken::Styled {
                    style: name,
                    content,
                })
            }
            "hat" | "widehat" | "bar" | "overline" | "underline" | "vec" | "dot" | "ddot"
            | "tilde" | "widetilde" | "check" | "breve" | "acute" | "grave" | "mathring"
            | "overbrace" | "underbrace" => {
                let content = self.parse_arg();
                Some(MathToken::Accent {
                    kind: name,
                    content,
                })
            }
            "left" | "right" => {
                self.skip_spaces();
                match self.peek() {
                    Some('.') => {
                        self.pos += 1;
                        None
                    }
                    Some('\\') => self.parse_command(),
                    Some(c) => {
                        self.pos += 1;
                        Some(MathToken::Text(c.to_string()))
                    }
                    None => None,
                }
            }
            "begin" => {
                let env = self.parse_raw_group();
                if matches!(
                    env.as_str(),
                    "matrix"
                        | "pmatrix"
                        | "bmatrix"
                        | "Bmatrix"
                        | "vmatrix"
                        | "Vmatrix"
                        | "cases"
                        | "array"
                        | "aligned"
                        | "align"
                        | "gathered"
                ) {
                    // array takes a column spec {cc} right after.
                    if env == "array" {
                        let _ = self.parse_raw_group();
                    }
                    let body = self.collect_env_body(&env);
                    let rows = body
                        .split("\\\\")
                        .map(|row| {
                            row.split('&')
                                .map(|cell| parse_math(cell.trim()))
                                .collect::<Vec<_>>()
                        })
                        .filter(|row: &Vec<Vec<MathToken>>| row.iter().any(|cell| !cell.is_empty()))
                        .collect();
                    Some(MathToken::Matrix { kind: env, rows })
                } else {
                    Some(MathToken::Command(format!("begin{{{env}}}")))
                }
            }
            "end" => {
                let env = self.parse_raw_group();
                Some(MathToken::Command(format!("end{{{env}}}")))
            }
            "quad" | "qquad" => Some(MathToken::Space),
            "hspace" | "vspace" => {
                let _ = self.parse_arg();
                Some(MathToken::Space)
            }
            "displaystyle" | "textstyle" | "scriptstyle" | "limits" | "nolimits" | "nonumber"
            | "notag" => None,
            _ => {
                if let Some(symbol) = math_symbol(&name) {
                    Some(MathToken::Symbol(symbol))
                } else if is_math_function(&name) {
                    Some(MathToken::Function(name))
                } else {
                    Some(MathToken::Command(name))
                }
            }
        }
    }
}

/// Parses a TeX math expression (without the surrounding `$` / `$$`)
/// into tokens for native typesetting. Supports Greek letters and
/// common operators (`\alpha`, `\times`, `\leq`, `\sum`, …), super- and
/// subscripts (`x^2`, `x_{i+1}`), fractions (`\frac{a}{b}`), roots
/// (`\sqrt{x}`, `\sqrt[3]{x}`), binomials, accents, font commands and
/// named functions. Malformed input degrades gracefully, never panics.
pub fn parse_math(src: &str) -> Vec<MathToken> {
    let mut parser = MathParser {
        chars: src.chars().collect(),
        pos: 0,
    };
    parser.parse_seq(None)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // --- inline -----------------------------------------------------------

    #[test]
    fn bold_wrap_and_unwrap() {
        let (text, sel) = toggle_inline("hello world", 6..11, InlineFormat::Bold);
        assert_eq!(text, "hello **world**");
        assert_eq!(&text[sel.clone()], "world");
        // Markers inside the selection.
        let (text, sel) = toggle_inline(&text, 6..15, InlineFormat::Bold);
        assert_eq!(text, "hello world");
        assert_eq!(sel, 6..11);
        // Markers hugging the selection.
        let (text, sel) = toggle_inline("**world**", 2..7, InlineFormat::Bold);
        assert_eq!(text, "world");
        assert_eq!(sel, 0..5);
    }

    #[test]
    fn inline_empty_selection_inserts_empty_pair_caret_inside() {
        // Word-style: no placeholder word becomes document text;
        // the caret sits between the markers and typing fills it.
        let (text, sel) = toggle_inline("hello", 5..5, InlineFormat::Italic);
        assert_eq!(text, "hello<i></i>");
        assert_eq!(sel, 8..8);
        // Pressing again inside the empty pair toggles it away.
        let (text, sel) = toggle_inline(&text, sel, InlineFormat::Italic);
        assert_eq!(text, "hello");
        assert_eq!(sel, 5..5);
        for format in [
            InlineFormat::Bold,
            InlineFormat::Underline,
            InlineFormat::Strikethrough,
            InlineFormat::Highlight,
            InlineFormat::Superscript,
            InlineFormat::Subscript,
            InlineFormat::InlineCode,
            InlineFormat::InlineMath,
        ] {
            let (text, sel) = toggle_inline("", 0..0, format);
            assert!(sel.is_empty(), "{format:?} caret inside empty pair");
            assert!(
                sel.start > 0 && sel.start < text.len(),
                "{format:?} caret inside"
            );
            let (back, _) = toggle_inline(&text, sel, format);
            assert_eq!(back, "", "{format:?} empty pair toggles off");
        }
    }

    #[test]
    fn inline_all_formats_round_trip() {
        for format in [
            InlineFormat::Bold,
            InlineFormat::Italic,
            InlineFormat::Underline,
            InlineFormat::Strikethrough,
            InlineFormat::Highlight,
            InlineFormat::Superscript,
            InlineFormat::Subscript,
            InlineFormat::InlineCode,
            InlineFormat::InlineMath,
        ] {
            let (wrapped, sel) = toggle_inline("abc", 0..3, format);
            assert_ne!(wrapped, "abc", "{format:?} wraps");
            assert_eq!(&wrapped[sel.clone()], "abc");
            let (back, sel) = toggle_inline(&wrapped, sel, format);
            assert_eq!(back, "abc", "{format:?} unwraps");
            assert_eq!(sel, 0..3);
        }
    }

    #[test]
    fn italic_inside_bold_adds_third_star() {
        let (text, sel) = toggle_inline("**abc**", 2..5, InlineFormat::Italic);
        assert_eq!(text, "***abc***");
        assert_eq!(&text[sel], "abc");
        let (text, _) = toggle_inline("***abc***", 3..6, InlineFormat::Italic);
        assert_eq!(text, "**abc**");
        let (text, _) = toggle_inline("***abc***", 3..6, InlineFormat::Bold);
        assert_eq!(text, "*abc*");
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)] // deliberately reversed input
    fn inline_clamps_bad_ranges() {
        // Reversed range, out of bounds, and mid-char boundaries.
        let (text, _) = toggle_inline("abc", 3..0, InlineFormat::Bold);
        assert_eq!(text, "**abc**");
        let (text, _) = toggle_inline("你好世界", 1..7, InlineFormat::Bold);
        assert!(text.contains("**你好世**"));
        let (text, sel) = toggle_inline("abc", 99..99, InlineFormat::InlineCode);
        assert_eq!(text, "abc``");
        assert_eq!(sel, 4..4);
    }

    // --- heading / list / quote / align -----------------------------------

    #[test]
    fn heading_set_change_and_clear() {
        let (text, cursor) = set_heading("标题\n正文", 0, 2);
        assert_eq!(text, "## 标题\n正文");
        assert_eq!(cursor, 3..3);
        let (text, _) = set_heading("# 标题", 2, 3);
        assert_eq!(text, "### 标题");
        let (text, cursor) = set_heading("## 标题", 6, 0);
        assert_eq!(text, "标题");
        assert_eq!(cursor, 3..3);
        // Body text at level 0 is untouched, indentation included.
        let (text, cursor) = set_heading("  indented", 4, 0);
        assert_eq!(text, "  indented");
        assert_eq!(cursor, 4..4);
        // Level clamps to 6; only the cursor line changes.
        let (text, _) = set_heading("a\nb", 2, 9);
        assert_eq!(text, "a\n###### b");
        // "#tag" is not a heading.
        let (text, _) = set_heading("#tag 不是标题", 0, 1);
        assert_eq!(text, "# #tag 不是标题");
    }

    #[test]
    fn list_toggle_multiline() {
        let (text, sel) = toggle_list("a\nb\nc", 0..5, ListKind::Unordered);
        assert_eq!(text, "- a\n- b\n- c");
        assert_eq!(sel, 0..text.len());
        let (text, _) = toggle_list(&text, 0..text.len(), ListKind::Unordered);
        assert_eq!(text, "a\nb\nc");
    }

    #[test]
    fn list_convert_and_task() {
        let (text, _) = toggle_list("- a\n- b", 0..7, ListKind::Ordered);
        assert_eq!(text, "1. a\n2. b");
        let (text, _) = toggle_list(&text, 0..text.len(), ListKind::Task);
        assert_eq!(text, "- [ ] a\n- [ ] b");
        let (text, _) = toggle_list("- [x] a\n- [ ] b", 0..15, ListKind::Task);
        assert_eq!(text, "a\nb");
    }

    #[test]
    fn list_preserves_indent_and_blanks() {
        let (text, _) = toggle_list("  a\n\n  b", 0..8, ListKind::Unordered);
        assert_eq!(text, "  - a\n\n  - b");
        // Range ending at a line start does not touch that line.
        let (text, _) = toggle_list("a\nb", 0..2, ListKind::Unordered);
        assert_eq!(text, "- a\nb");
        // Single blank line still gets a marker.
        let (text, sel) = toggle_list("", 0..0, ListKind::Task);
        assert_eq!(text, "- [ ] ");
        assert_eq!(sel, 0..text.len());
    }

    #[test]
    fn quote_toggle() {
        let (text, _) = toggle_quote("a\n\nb", 0..4);
        assert_eq!(text, "> a\n>\n> b");
        let (text, _) = toggle_quote(&text, 0..text.len());
        assert_eq!(text, "a\n\nb");
        let (text, _) = toggle_quote("", 0..0);
        assert_eq!(text, "> ");
    }

    #[test]
    fn align_wrap_switch_unwrap() {
        let (text, sel) = set_align("段落", 0..0, TextAlign::Center);
        assert_eq!(text, "<div align=\"center\">\n\n段落\n\n</div>");
        assert_eq!(&text[sel.clone()], "段落");
        // Same alignment again (selection is the inner text) unwraps.
        let (back, sel) = set_align(&text, sel, TextAlign::Center);
        assert_eq!(back, "段落");
        assert_eq!(&back[sel], "段落");
        // Different alignment switches the attribute.
        let (text, sel) = set_align("段落", 0..0, TextAlign::Center);
        let (text, sel) = set_align(&text, sel, TextAlign::Right);
        assert_eq!(text, "<div align=\"right\">\n\n段落\n\n</div>");
        assert_eq!(&text[sel], "段落");
        // Left wraps explicitly too.
        let (text, _) = set_align("段落", 0..0, TextAlign::Left);
        assert!(text.starts_with("<div align=\"left\">"));
    }

    #[test]
    fn align_paragraph_scope() {
        // Cursor in one paragraph only wraps that paragraph.
        let (text, _) = set_align("甲\n\n乙", 0..0, TextAlign::Center);
        assert_eq!(text, "<div align=\"center\">\n\n甲\n\n</div>\n\n乙");
        // Selection spanning paragraphs wraps both.
        let (text, sel) = set_align("甲\n\n乙", 0..9, TextAlign::Center);
        assert_eq!(text, "<div align=\"center\">\n\n甲\n\n乙\n\n</div>");
        assert_eq!(&text[sel], "甲\n\n乙");
        // Empty line: wrapper with empty inner, caret inside —
        // no placeholder word as document text.
        let (text, sel) = set_align("", 0..0, TextAlign::Center);
        assert_eq!(text, "<div align=\"center\">\n\n\n\n</div>");
        assert!(sel.is_empty());
        // Inline single-line wrapper unwraps.
        let (text, _) = set_align("<div align=\"right\">hi</div>", 0..0, TextAlign::Right);
        assert_eq!(text, "hi");
    }

    // --- templates ----------------------------------------------------------

    #[test]
    fn template_horizontal_rule_and_code() {
        let (text, sel) = insert_block_template("a\n\nb", 2..2, &BlockTemplate::HorizontalRule);
        assert_eq!(text, "a\n\n---\n\nb");
        assert_eq!(sel, 6..6);
        let (text, _) = insert_block_template("abc", 3..3, &BlockTemplate::HorizontalRule);
        assert_eq!(text, "abc\n\n---");

        let code = BlockTemplate::CodeBlock {
            language: "rust".to_string(),
        };
        let (text, sel) = insert_block_template("", 0..0, &code);
        // Empty insert: empty block, caret inside (regression:
        // placeholder "代码" used to become body text).
        assert_eq!(text, "```rust\n```");
        assert_eq!(sel, 8..8);
        let code = BlockTemplate::CodeBlock {
            language: String::new(),
        };
        let (text, sel) = insert_block_template("let x = 1;", 0..10, &code);
        assert_eq!(text, "```\nlet x = 1;\n```");
        assert_eq!(&text[sel], "let x = 1;");
    }

    #[test]
    fn template_mermaid_and_math() {
        let (text, sel) = insert_block_template("", 0..0, &BlockTemplate::MermaidFlowchart);
        assert!(text.starts_with("```mermaid\nflowchart TD"));
        assert!(text.contains("A[开始] --> B[结束]"));
        assert!(text[sel].contains("flowchart TD"));

        let (text, _) = insert_block_template("", 0..0, &BlockTemplate::MermaidSequence);
        assert!(text.contains("sequenceDiagram"));
        assert!(text.contains("A->>B: 消息"));

        let (text, sel) = insert_block_template("x+y", 0..3, &BlockTemplate::MathBlock);
        assert_eq!(text, "$$\nx+y\n$$");
        assert_eq!(&text[sel], "x+y");
    }

    #[test]
    fn template_link_and_image() {
        let (text, sel) = insert_block_template("看", 3..3, &BlockTemplate::Link);
        assert_eq!(text, "看[](url)");
        assert_eq!(sel, 4..4);
        let (text, sel) = insert_block_template("官网", 0..6, &BlockTemplate::Link);
        assert_eq!(text, "[官网](url)");
        assert_eq!(&text[sel], "url");
        let (text, sel) = insert_block_template("风景", 0..6, &BlockTemplate::Image);
        assert_eq!(text, "![风景](图片路径)");
        assert_eq!(&text[sel], "图片路径");
    }

    #[test]
    fn template_footnote_numbers() {
        let (text, sel) = insert_block_template("正文", 6..6, &BlockTemplate::Footnote);
        assert_eq!(text, "正文[^1]\n\n[^1]: \n");
        assert!(sel.is_empty());

        let src = "甲[^1]乙[^3]\n\n[^1]: 一\n[^3]: 三\n";
        let (text, sel) = insert_block_template(src, 3..3, &BlockTemplate::Footnote);
        assert!(text.starts_with("甲[^4][^1]乙[^3]"), "{text}");
        assert!(text.contains("[^4]: \n"));
        assert!(sel.is_empty());
    }

    // --- tables -------------------------------------------------------------

    #[test]
    fn table_make_and_parse() {
        let text = make_table(3, 2);
        assert_eq!(text, "| 列1 | 列2 |\n| --- | --- |\n|   |   |\n|   |   |");
        let table = parse_table(&text).expect("generated table parses");
        assert_eq!(table.rows(), 3);
        assert_eq!(table.cols(), 2);
        assert_eq!(table.cells[0], vec!["列1", "列2"]);
        assert_eq!(make_table(0, 0), "| 列1 |\n| --- |");
    }

    #[test]
    fn table_parse_aligns_and_escapes() {
        let table = parse_table("| 名称 | 值 | 说明 |\n| :--- | :---: | ---: |\n| a\\|b | 1 | x |")
            .expect("parses");
        assert_eq!(
            table.aligns,
            vec![ColumnAlign::Left, ColumnAlign::Center, ColumnAlign::Right]
        );
        assert_eq!(table.cells[1][0], "a|b");
        // No outer pipes, short body row padded.
        let table = parse_table("a | b\n--- | ---\n1").expect("parses");
        assert_eq!(table.cells[1], vec!["1", ""]);
        // Not tables.
        assert!(parse_table("hello\nworld").is_none());
        assert!(parse_table("| a |\n| b |").is_none());
        assert!(parse_table("").is_none());
    }

    #[test]
    fn table_render_round_trip() {
        let table = Table {
            cells: vec![vec!["a|b".into(), "列".into()], vec!["1".into(), "".into()]],
            aligns: vec![ColumnAlign::Center, ColumnAlign::Right],
        };
        let rendered = render_table(&table);
        assert!(rendered.contains(":---:"));
        assert!(rendered.contains("a\\|b"));
        assert_eq!(parse_table(&rendered), Some(table));
    }

    #[test]
    fn table_row_col_edits() {
        let table = parse_table(&make_table(2, 2)).unwrap();
        let table = table_add_row(&table, 1);
        assert_eq!(table.rows(), 3);
        let table = table_add_col(&table, 0);
        assert_eq!(table.cols(), 3);
        assert_eq!(table.cells[0][1], "列1");
        // Header row cannot be deleted; body row can.
        assert_eq!(table_delete_row(&table, 0).rows(), 3);
        assert_eq!(table_delete_row(&table, 2).rows(), 2);
        let table = table_delete_col(&table, 0);
        assert_eq!(table.cols(), 2);
        // Last column cannot be deleted.
        let single = parse_table(&make_table(1, 1)).unwrap();
        assert_eq!(table_delete_col(&single, 0).cols(), 1);
        // Column alignment.
        let table = table_set_align_col(&table, 1, ColumnAlign::Center);
        assert_eq!(table.aligns[1], ColumnAlign::Center);
        assert!(render_table(&table).contains(":---:"));
        assert_eq!(table_set_align_col(&table, 99, ColumnAlign::Left), table);
    }

    #[test]
    fn table_block_range_finds_table() {
        let doc = "前言\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n后记";
        let cursor = doc.find("| 1").unwrap();
        let range = table_block_range(doc, cursor).expect("table found");
        assert_eq!(&doc[range], "| a | b |\n| --- | --- |\n| 1 | 2 |");
        assert!(table_block_range(doc, 0).is_none());
    }

    // --- toc / word count ---------------------------------------------------

    #[test]
    fn headings_and_toc() {
        let doc = "# 标题一\n\n## **粗** [链接](https://example.com)\n\n```\n# 不是标题\n```\n\n## 标题一\n";
        let found = headings(doc);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].slug, "标题一");
        assert_eq!(found[1].title, "粗 链接");
        assert_eq!(found[1].slug, "粗-链接");
        assert_eq!(found[2].slug, "标题一-1");
        assert_eq!(found[0].offset, 0);
        let toc = toc(doc);
        assert_eq!(
            toc,
            "- [标题一](#标题一)\n  - [粗 链接](#粗-链接)\n  - [标题一](#标题一-1)"
        );
    }

    #[test]
    fn toc_relative_indent_and_slug() {
        assert_eq!(toc("## 甲\n### 乙"), "- [甲](#甲)\n  - [乙](#乙)");
        assert_eq!(toc("没有标题"), "");
        assert_eq!(heading_slug("Hello, World! 你好"), "hello-world-你好");
        assert_eq!(heading_slug("C++ 入门"), "c-入门");
    }

    #[test]
    fn word_count_mixed() {
        assert_eq!(word_count(""), (0, 0));
        assert_eq!(word_count("你好 world"), (7, 3));
        assert_eq!(word_count("hello, world!"), (12, 2));
        assert_eq!(word_count("don't stop"), (9, 2));
        assert_eq!(word_count("3.14 是圆周率"), (8, 5));
        assert_eq!(word_count("well-known snake_case"), (20, 2));
        assert_eq!(word_count_range("你好 world", 0..6), (2, 2));
    }

    // --- mermaid --------------------------------------------------------------

    #[test]
    fn mermaid_flowchart_basic() {
        let diagram = parse_mermaid(
            "flowchart TD\n    A[开始] --> B{判断}\n    B -->|是| C(处理)\n    B -.->|否| D[结束]\n    C --> D",
        );
        assert_eq!(diagram.kind, MermaidKind::Flowchart);
        assert_eq!(diagram.direction.as_deref(), Some("TD"));
        assert_eq!(diagram.nodes.len(), 4);
        assert_eq!(diagram.nodes[0].label, "开始");
        assert_eq!(diagram.nodes[1].shape, NodeShape::Diamond);
        assert_eq!(diagram.nodes[2].shape, NodeShape::Rounded);
        assert_eq!(diagram.edges.len(), 4);
        assert_eq!(diagram.edges[1].label.as_deref(), Some("是"));
        assert_eq!(diagram.edges[2].style, EdgeStyle::DottedArrow);
        assert_eq!(diagram.edges[2].label.as_deref(), Some("否"));
    }

    #[test]
    fn mermaid_flowchart_variants() {
        let diagram = parse_mermaid("graph LR\nA --> B --> C\nA -- 标签 --> C\nB --- C\nA ==> C");
        assert_eq!(diagram.direction.as_deref(), Some("LR"));
        assert_eq!(diagram.nodes.len(), 3);
        assert_eq!(diagram.nodes[0].label, "A");
        assert_eq!(diagram.edges.len(), 5);
        assert!(
            diagram
                .edges
                .iter()
                .any(|e| e.label.as_deref() == Some("标签"))
        );
        assert!(diagram.edges.iter().any(|e| e.style == EdgeStyle::Line));
        let dotted = parse_mermaid("flowchart TD\nA -.- B");
        assert_eq!(dotted.edges[0].style, EdgeStyle::DottedLine);
        assert!(
            diagram
                .edges
                .iter()
                .any(|e| e.style == EdgeStyle::ThickArrow)
        );

        // Later definition fills in the label; '&' fans out; ';' splits.
        let diagram = parse_mermaid("flowchart TD\nA --> B & C\nB[乙]; D[丁]");
        assert_eq!(diagram.edges.len(), 2);
        assert_eq!(
            diagram.nodes.iter().find(|n| n.id == "B").unwrap().label,
            "乙"
        );
        assert!(diagram.nodes.iter().any(|n| n.id == "D"));
    }

    #[test]
    fn mermaid_tolerates_unknown_lines() {
        let diagram = parse_mermaid("flowchart TD\n%% 注释\nsubgraph 组\nend\n???\nA[甲]");
        assert_eq!(diagram.nodes.len(), 1);
        assert_eq!(parse_mermaid(""), MermaidDiagram::default());
        assert_eq!(parse_mermaid("随便写点什么").nodes.len(), 1);
    }

    #[test]
    fn mermaid_sequence_basic() {
        let diagram = parse_mermaid(
            "sequenceDiagram\n    participant A as 甲\n    participant B\n    A->>B: 你好\n    B-->>A: 收到: 谢谢\n    C->>A: 嗨",
        );
        assert_eq!(diagram.kind, MermaidKind::Sequence);
        assert_eq!(diagram.participants.len(), 3);
        assert_eq!(diagram.participants[0].label, "甲");
        assert_eq!(diagram.participants[2].id, "C");
        assert_eq!(diagram.messages.len(), 3);
        assert_eq!(diagram.messages[0].arrow, MessageArrow::SolidArrow);
        assert_eq!(diagram.messages[1].arrow, MessageArrow::DashedArrow);
        assert_eq!(diagram.messages[1].text, "收到: 谢谢");
    }

    #[test]
    fn mermaid_sequence_arrow_variants() {
        let diagram = parse_mermaid(
            "sequenceDiagram\nactor U as 用户\nU->S: 请求\nS-xU: 失败\nS-)U: 异步\nnote over U: 备注",
        );
        assert_eq!(diagram.participants[0].label, "用户");
        assert_eq!(diagram.messages.len(), 3);
        assert_eq!(diagram.messages[0].arrow, MessageArrow::Solid);
        assert_eq!(diagram.messages[1].arrow, MessageArrow::Cross);
        assert_eq!(diagram.messages[2].arrow, MessageArrow::Async);
    }

    // --- math -----------------------------------------------------------------

    #[test]
    fn math_scripts_and_fraction() {
        assert_eq!(
            parse_math("x^2"),
            vec![
                MathToken::Text("x".into()),
                MathToken::Superscript(vec![MathToken::Text("2".into())]),
            ]
        );
        assert_eq!(
            parse_math("x_{i+1}"),
            vec![
                MathToken::Text("x".into()),
                MathToken::Subscript(vec![MathToken::Text("i+1".into())]),
            ]
        );
        assert_eq!(
            parse_math(r"\frac{a}{b}"),
            vec![MathToken::Fraction {
                numerator: vec![MathToken::Text("a".into())],
                denominator: vec![MathToken::Text("b".into())],
            }]
        );
        // Single-character arguments.
        assert_eq!(
            parse_math(r"\frac12"),
            vec![MathToken::Fraction {
                numerator: vec![MathToken::Text("1".into())],
                denominator: vec![MathToken::Text("2".into())],
            }]
        );
    }

    #[test]
    fn math_symbols_and_functions() {
        let tokens = parse_math(r"\alpha + \beta \times \pi \leq \infty");
        let symbols: Vec<char> = tokens
            .iter()
            .filter_map(|t| match t {
                MathToken::Symbol(c) => Some(*c),
                _ => None,
            })
            .collect();
        assert_eq!(symbols, vec!['α', 'β', '×', 'π', '≤', '∞']);

        let tokens = parse_math(r"sin x + \log y");
        assert!(tokens.contains(&MathToken::Function("sin".into())));
        assert!(tokens.contains(&MathToken::Function("log".into())));
    }

    #[test]
    fn math_sqrt_accents_and_styles() {
        assert_eq!(
            parse_math(r"\sqrt[3]{x}"),
            vec![MathToken::Sqrt {
                index: Some(vec![MathToken::Text("3".into())]),
                radicand: vec![MathToken::Text("x".into())],
            }]
        );
        assert_eq!(
            parse_math(r"\sqrt{x+1}"),
            vec![MathToken::Sqrt {
                index: None,
                radicand: vec![MathToken::Text("x+1".into())],
            }]
        );
        let tokens = parse_math(r"\hat{v} + \mathrm{d}x + \text{说明}");
        assert!(matches!(&tokens[0], MathToken::Accent { kind, .. } if kind == "hat"));
        assert!(
            tokens
                .iter()
                .any(|t| matches!(t, MathToken::Styled { style, .. } if style == "mathrm"))
        );
        assert!(
            tokens
                .iter()
                .any(|t| matches!(t, MathToken::Styled { style, .. } if style == "text"))
        );
    }

    #[test]
    fn math_sum_with_limits_and_malformed() {
        let tokens = parse_math(r"\sum_{i=1}^{n} i");
        assert_eq!(tokens[0], MathToken::Symbol('∑'));
        assert!(matches!(tokens[1], MathToken::Subscript(_)));
        assert!(matches!(tokens[2], MathToken::Superscript(_)));

        // Unknown commands are preserved; malformed input never panics.
        let tokens = parse_math(r"\unknowncmd{x}");
        assert_eq!(tokens[0], MathToken::Command("unknowncmd".into()));
        assert!(matches!(tokens[1], MathToken::Group(_)));
        assert_eq!(parse_math(""), Vec::<MathToken>::new());
        assert_eq!(
            parse_math("x^"),
            vec![
                MathToken::Text("x".into()),
                MathToken::Superscript(Vec::new()),
            ]
        );
        let _ = parse_math(r"\frac{a}");
        let _ = parse_math(r"\left( x \right)");
        assert!(matches!(
            parse_math(r"\binom{n}{k}")[0],
            MathToken::Binomial { .. }
        ));
        let _ = parse_math("{{{");
    }
    #[test]
    fn math_matrix_and_nested_fraction() {
        let tokens = parse_math(r"\begin{pmatrix} a & \frac{1}{2} \\ c & d \end{pmatrix}");
        assert_eq!(tokens.len(), 1);
        let MathToken::Matrix { kind, rows } = &tokens[0] else {
            panic!("expected matrix, got {tokens:?}");
        };
        assert_eq!(kind, "pmatrix");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), 2);
        assert!(matches!(rows[0][1][0], MathToken::Fraction { .. }));
        // cases + missing end degrades without panic
        let tokens = parse_math(r"\begin{cases} x & a>0 \\ -x & a<0 \end{cases}");
        assert!(matches!(tokens[0], MathToken::Matrix { .. }));
        let _ = parse_math(r"\begin{pmatrix} a & b");
        // nested fraction in fraction
        let tokens = parse_math(r"\frac{\frac{a}{b}}{c}");
        let MathToken::Fraction { numerator, .. } = &tokens[0] else {
            panic!("expected fraction");
        };
        assert!(matches!(numerator[0], MathToken::Fraction { .. }));
    }

    #[test]
    fn mermaid_diagnostics_locate_lines() {
        assert!(mermaid_diagnostics("flowchart TD\n A[开始] --> B[结束]").is_empty());
        let d = mermaid_diagnostics("flowchart TD\n A[开始] -->\n B[未闭合 --> C");
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].line, d[0].kind), (2, MermaidProblem::DanglingArrow));
        assert_eq!((d[1].line, d[1].kind), (3, MermaidProblem::Unbalanced));
        let d = mermaid_diagnostics("sequenceDiagram\n 甲->>乙 你好");
        assert_eq!(d[0].kind, MermaidProblem::MissingColon);
        assert_eq!(d[0].line, 2);
        assert_eq!(
            mermaid_diagnostics("  \n%% 注释")[0].kind,
            MermaidProblem::Empty
        );
        assert_eq!(
            mermaid_diagnostics("pie title 占比")[0].kind,
            MermaidProblem::UnknownHeader
        );
    }

    #[test]
    fn toggle_inline_equivalent_markers_and_pending_off() {
        // Selection hugged by <b> toggles Bold off, not nesting.
        let (text, _) = toggle_inline("<b>粗</b>尾", 3..6, InlineFormat::Bold);
        assert_eq!(text, "粗尾");
        let (text, _) = toggle_inline("<mark>亮</mark>", 6..9, InlineFormat::Highlight);
        assert_eq!(text, "亮");
        // Caret inside a span: Word turns format off for next
        // typed text (split span), pressing again turns it back.
        let (text, sel) = toggle_inline("**abcd**", 4..4, InlineFormat::Bold);
        assert_eq!(text, "**ab****cd**");
        assert_eq!(sel, 6..6);
        let (text, sel) = toggle_inline(&text, sel, InlineFormat::Bold);
        assert_eq!(text, "**abcd**");
        assert_eq!(sel, 4..4);
        // Caret outside any span inserts the empty pair.
        let (text, sel) = toggle_inline("abcd", 2..2, InlineFormat::Bold);
        assert_eq!(text, "ab<b></b>cd");
        let (text, _) = toggle_inline(&text, sel, InlineFormat::Bold);
        assert_eq!(text, "abcd");
    }
}
