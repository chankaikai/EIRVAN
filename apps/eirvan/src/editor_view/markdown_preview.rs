//! Native preview rendering for the blocks TextView cannot draw
//! alone: Mermaid diagrams (flowchart + sequence, self-drawn with
//! GPUI boxes and canvas lines — no webview), block math (native
//! token layout: fractions, roots, super/subscripts), clickable
//! task-list checkboxes and the table sync toolbar. Everything else
//! (headings, tables, code highlighting, footnotes, inline math,
//! alignment divs, underline/sup/sub HTML) renders through
//! TextView's GFM + math parser; `==highlight==` is rewritten to
//! `<mark>` for it.
//!
//! The preview page itself is pure WYSIWYG live preview: one page,
//! no block frames and no finish button. The paragraph holding the
//! caret edits its display text in place — Markdown syntax
//! characters never show (see wysiwyg.rs for the hidden-markup
//! model); every other paragraph renders, and leaving the
//! paragraph re-renders it. The pure helpers below size that focus
//! paragraph like its rendered form and map clicks / split edits
//! back to source offsets.

use super::design;
use std::collections::HashMap;

use eirvan_document::{
    ColumnAlign, MathToken, MermaidDiagram, MermaidKind, MermaidProblem, NodeShape,
    mermaid_diagnostics, parse_math, parse_mermaid, parse_table,
};
use eirvan_i18n::{t, tf};
use gpui::{
    Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, PathBuilder,
    Pixels, Point, StatefulInteractiveElement as _, Styled as _, StyledImage as _, WeakEntity,
    canvas, div, point, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    text::TextView,
    theme::Theme,
    v_flex,
};

use super::markdown_format::TABLE_ALIGNS;
use super::{Command, EditorView, ImageResolver, TableOpKind};

/// What a preview block needs beyond plain TextView rendering.
pub(super) enum BlockKind {
    Plain,
    /// Horizontal rule alone on the block (native, darker than
    /// TextView's hairline so it is actually visible).
    Rule,
    /// ATX heading, including `#标题` with no space (CJK habit):
    /// level + body, rendered natively so render and click-edit
    /// agree and the hashes never show.
    Heading(u8, String),
    /// Score block: notation kind + body (drawn by score.rs).
    Score(eirvan_score::ScoreKind, String),
    Mermaid(String),
    MathBlock(String),
    Table,
    TaskList,
    /// Single image block: alt, src, width percent of the
    /// column (Obsidian `![alt|50%](src)`; default 100).
    Image(String, String, u16),
    /// Callout card `> [!note]` + quoted body lines:
    /// (id, body markdown without quote prefixes, explicit
    /// title after the marker, empty = configured title).
    Callout(String, String, String),
}

pub(super) fn classify(trimmed: &str) -> BlockKind {
    // Score/mermaid recognition goes through the fence parser:
    // ~~~ fences, indented fences and info aliases (guitar-tab)
    // used to render as plain code and never play/draw.
    if let Some(parsed) = eirvan_document::code::parse_fence(trimmed) {
        if let Some(kind) = eirvan_score::ScoreKind::from_fence(&parsed.info) {
            return BlockKind::Score(kind, parsed.body.trim().to_owned());
        }
        if parsed.info.eq_ignore_ascii_case("mermaid") {
            return BlockKind::Mermaid(parsed.body.trim().to_owned());
        }
    }
    if trimmed.starts_with("$$") && trimmed.ends_with("$$") && trimmed.len() > 4 {
        return BlockKind::MathBlock(trimmed[2..trimmed.len() - 2].trim().to_owned());
    }
    if let Some((id, body, title)) = parse_callout(trimmed) {
        return BlockKind::Callout(id, body, title);
    }
    if parse_table(trimmed).is_some() {
        return BlockKind::Table;
    }
    if !trimmed.contains('\n')
        && let Some((alt, src, percent)) = parse_image_block(trimmed)
    {
        return BlockKind::Image(alt, src, percent);
    }
    if is_rule(trimmed) {
        return BlockKind::Rule;
    }
    if !trimmed.contains('\n')
        && let Some(level) = heading_level(trimmed)
    {
        let body = trimmed[level as usize..].trim().to_owned();
        return BlockKind::Heading(level, body);
    }
    let mut any_task = false;
    let all_list = trimmed.lines().all(|line| {
        let line = line.trim_start();
        if line.starts_with("- [ ]") || line.starts_with("- [x]") || line.starts_with("- [X]") {
            any_task = true;
            true
        } else {
            line.starts_with("- ") || line.starts_with("* ") || line.is_empty()
        }
    });
    if any_task && all_list {
        return BlockKind::TaskList;
    }
    BlockKind::Plain
}

/// Parse a Typora/GitHub callout block:
/// `> [!note]` first line, then `> body` lines.
pub(super) fn parse_callout(trimmed: &str) -> Option<(String, String, String)> {
    let mut lines = trimmed.lines();
    let first = lines.next()?.trim();
    let rest = first.strip_prefix("> [!")?;
    let close = rest.find(']')?;
    let id = rest[..close].trim().to_lowercase();
    let title = rest[close + 1..].trim().to_owned();
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let mut body = String::new();
    for line in lines {
        let line = line.trim_start();
        let text = line
            .strip_prefix("> ")
            .or_else(|| line.strip_prefix('>'))
            .unwrap_or(line);
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(text);
    }
    Some((id, body.trim().to_owned(), title))
}

/// Parse a lone `![alt|50%](src)` image block. Percent is the
/// width share of the text column, clamped 5..=200; no suffix
/// means 100. Returns (alt without suffix, src, percent).
pub(super) fn parse_image_block(trimmed: &str) -> Option<(String, String, u16)> {
    // Linked image [![alt](src)](href): render the image, never
    // leak the raw nested syntax (clipped pages are full of it).
    let trimmed = trimmed
        .strip_prefix("[![")
        .map(|_| &trimmed[1..])
        .unwrap_or(trimmed);
    let rest = trimmed.strip_prefix("![")?;
    let close = rest.find("](")?;
    let alt_full = &rest[..close];
    let tail = &rest[close + 2..];
    let inner = match tail.find(")](") {
        Some(at) => &tail[..at],
        None => tail.strip_suffix(')')?,
    }
    .trim();
    // `![alt](<src with space>)` and `![alt](src "title")`.
    let src = if let Some(angle) = inner.strip_prefix('<') {
        angle.split('>').next()?.trim()
    } else {
        inner.split_whitespace().next()?
    };
    if src.is_empty() {
        return None;
    }
    let (alt, percent) = match alt_full.rsplit_once('|') {
        Some((alt, suffix)) => {
            let digits = suffix.trim().strip_suffix('%').unwrap_or(suffix.trim());
            match digits.parse::<u16>() {
                Ok(value) => (alt.to_owned(), value.clamp(5, 200)),
                Err(_) => (alt_full.to_owned(), 100),
            }
        }
        None => (alt_full.to_owned(), 100),
    };
    Some((alt, src.to_owned(), percent))
}

/// Rewrite an image block at a new width percent, keeping alt
/// and src. 100% drops the suffix (plain Markdown again).
pub(super) fn set_image_percent(trimmed: &str, percent: u16) -> Option<String> {
    let (alt, src, _) = parse_image_block(trimmed)?;
    let percent = percent.clamp(5, 200);
    let src = if src.contains(char::is_whitespace) {
        format!("<{src}>")
    } else {
        src
    };
    Some(if percent == 100 {
        format!("![{alt}]({src})")
    } else {
        format!("![{alt}|{percent}%]({src})")
    })
}

/// ATX heading level of a block's first line (`#`..`######` + space),
/// or `None` for anything else.
pub(super) fn heading_level(source: &str) -> Option<u8> {
    let line = source.trim_start().lines().next()?;
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    // `# 标题` and `#标题` (no space) are both headings.
    if (1..=6).contains(&hashes) && !line[hashes..].starts_with('#') {
        Some(hashes as u8)
    } else {
        None
    }
}

/// `---` / `***` / `___` alone (spaces allowed between).
fn is_rule(trimmed: &str) -> bool {
    if trimmed.contains('\n') {
        return false;
    }
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

/// Typography for the focus paragraph, relative to the rendered
/// body text, so entering/leaving a paragraph does not jump the
/// page: headings keep TextView's size scale and semibold weight
/// (the `##` marker itself stays hidden), code/table/math display
/// text goes monospace a touch smaller like the rendered code,
/// everything else matches the body exactly. `source` is the
/// hidden Markdown source, not the display text.
pub(super) struct FocusStyle {
    pub semibold: bool,
    pub mono: bool,
}

/// Heading level for focus-paragraph typography: ATX, plus
/// setext (title underlined with `===` / `---`), which renders
/// as a heading — clicking one must not shrink it to body
/// size. A lone block only: once a blank line splits the
/// edit, focus moves to the new paragraph and this is body
/// text again. The absolute size/line table lives in
/// editor_view (headings render unscaled by the font-scale
/// setting, so a relative scale would jump on click).
pub(super) fn focus_heading_level(source: &str) -> Option<u8> {
    let trimmed = source.trim();
    if trimmed.contains("\n\n") {
        return None;
    }
    if let Some(level) = heading_level(trimmed) {
        return Some(level);
    }
    let mut lines = trimmed.lines();
    match (lines.next(), lines.next(), lines.next()) {
        (Some(title), Some(underline), None)
            if !title.trim().is_empty()
                && !underline.trim().is_empty()
                && (underline.trim().chars().all(|c| c == '=')
                    || underline.trim().chars().all(|c| c == '-')) =>
        {
            Some(if underline.trim().starts_with('=') {
                1
            } else {
                2
            })
        }
        _ => None,
    }
}

pub(super) fn focus_style(source: &str) -> FocusStyle {
    let trimmed = source.trim();
    if focus_heading_level(trimmed).is_some() {
        return FocusStyle {
            semibold: true,
            mono: false,
        };
    }
    let mono = trimmed.starts_with("```")
        || trimmed.starts_with("~~~")
        || trimmed.starts_with("$$")
        || parse_table(trimmed).is_some();
    FocusStyle {
        semibold: false,
        mono,
    }
}

/// Estimates the source byte offset a click inside a rendered
/// paragraph points at, so the caret lands where the user clicked
/// instead of at a paragraph edge. Rendered layout (wrapped lines,
/// folded markers) is not measurable from here, so this maps the
/// click's row/column fraction onto the source characters — close
/// enough to start typing at the right word, exact for plain
/// single-line paragraphs. Always a char boundary.
#[allow(clippy::too_many_arguments)]
pub(super) fn click_offset(
    source: &str,
    rel_x: f32,
    rel_y: f32,
    width: f32,
    height: f32,
    line_height: f32,
    font_size: f32,
) -> usize {
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    if chars.is_empty() || width <= 0. || height <= 0. {
        return 0;
    }
    let lines = (height / line_height.max(1.)).round().max(1.);
    let fraction = if lines <= 1. {
        // A short line only occupies part of the page width; map
        // against its estimated text width (wide glyphs ~1em,
        // narrow ~0.55em) so clicking the last word lands there.
        let est: f32 = chars
            .iter()
            .map(|(_, c)| if (*c as u32) >= 0x1100 { 1. } else { 0.55 })
            .sum::<f32>()
            * font_size;
        (rel_x / est.clamp(1., width)).clamp(0., 1.)
    } else {
        let row = (rel_y / line_height.max(1.)).floor().clamp(0., lines - 1.);
        ((row + (rel_x / width).clamp(0., 1.)) / lines).clamp(0., 1.)
    };
    let at = (fraction * chars.len() as f32).round() as usize;
    chars
        .get(at.min(chars.len() - 1))
        .map_or(source.len(), |(byte, _)| {
            if at >= chars.len() {
                source.len()
            } else {
                *byte
            }
        })
}

/// Caret offset (in display/body coordinates) for a click on a
/// rendered fenced block. The generic paragraph mapping spread
/// the click over the whole rendered height — pill bar, drawn
/// diagram/score, player, source surface — so clicking the top
/// of a diagram landed at body start and clicking its source
/// surface at the end, never on the line clicked. Plain code
/// maps by line (below the pill bar); drawn surfaces map the
/// vertical fraction onto body lines, monotonic and predictable.
pub(super) fn fenced_click_offset(
    body: &str,
    rel_x: f32,
    rel_y: f32,
    width: f32,
    height: f32,
    line_height: f32,
    drawn: bool,
) -> usize {
    if body.is_empty() {
        return 0;
    }
    let lines: Vec<&str> = body.split('\n').collect();
    let line_index = if drawn {
        let fraction = (rel_y / height.max(1.)).clamp(0., 1.);
        ((fraction * lines.len() as f32).floor() as usize).min(lines.len() - 1)
    } else {
        // Pill bar (~30px) + card padding above the first line.
        let below_bar = (rel_y - 38.).max(0.);
        ((below_bar / line_height.max(1.)).floor() as usize).min(lines.len() - 1)
    };
    let line_start: usize = lines[..line_index].iter().map(|line| line.len() + 1).sum();
    let line = lines[line_index];
    if drawn || width <= 0. {
        return line_start;
    }
    // Column by estimated glyph widths (wide ~1em, narrow
    // ~0.55em at the code font size), like click_offset.
    let est: f32 = line
        .chars()
        .map(|c| if (c as u32) >= 0x1100 { 1. } else { 0.55 })
        .sum::<f32>()
        * 13.;
    // Code text starts after card padding + line-number gutter.
    let fraction = ((rel_x - 42.).max(0.) / est.clamp(1., width)).clamp(0., 1.);
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let at = (fraction * chars.len() as f32).round() as usize;
    line_start + chars.get(at).map_or(line.len(), |(byte, _)| *byte)
}

/// Which segment of a just-split edit holds the caret, and the
/// caret offset inside that segment. `segments` is
/// `(full length, trimmed length)` per resulting block, in order;
/// lengths include the blank-line separator after each block.
/// A caret in a separator belongs to the next segment's start;
/// a caret at a segment's trimmed end stays in that segment.
pub(super) fn segment_for_cursor(segments: &[(usize, usize)], cursor: usize) -> (usize, usize) {
    let mut start = 0usize;
    for (index, &(full, trimmed)) in segments.iter().enumerate() {
        if cursor <= start + trimmed {
            return (index, cursor - start);
        }
        if cursor < start + full {
            // Inside the blank lines after this block: the caret
            // is heading into the next paragraph.
            return match segments.get(index + 1) {
                Some(_) => (index + 1, 0),
                None => (index, trimmed),
            };
        }
        start += full;
    }
    match segments.last() {
        Some(&(_, trimmed)) => (segments.len() - 1, trimmed),
        None => (0, 0),
    }
}

/// `==text==` highlight to `<mark>text</mark>` for TextView (which
/// renders mark with a highlight background). Code fences are left
/// untouched.
fn highlight_to_mark(text: &str) -> String {
    if text.starts_with("```") || !text.contains("==") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    let mut open = false;
    while let Some(at) = rest.find("==") {
        // `===` (setext / rule) is not a highlight marker.
        if rest[at..].starts_with("===") {
            out.push_str(&rest[..at + 3]);
            rest = &rest[at + 3..];
            continue;
        }
        out.push_str(&rest[..at]);
        out.push_str(if open { "</mark>" } else { "<mark>" });
        open = !open;
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    if open {
        out.push_str("</mark>");
    }
    out
}

/// The rendered content of one preview block (without the block
/// frame / click-to-edit handling, which stays in preview_pane).
#[allow(clippy::too_many_arguments)]
/// A single newline inside a plain paragraph is a line the
/// user typed with Enter; Markdown renders it as a space,
/// so clicking into the paragraph (editor shows the lines)
/// changed the layout and clicking out merged them back.
/// Render soft breaks as hard breaks so preview and editor
/// agree line for line. Structural lines (list/quote/table/
/// fence/heading) are left alone.
pub(super) fn soft_breaks_to_hard(text: &str) -> String {
    let structural = text.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with(['>', '#', '|'])
            || line.starts_with("```")
            || line.starts_with("~~~")
            || ["- ", "* ", "+ "].iter().any(|m| line.starts_with(m))
            || (line.bytes().take_while(|b| b.is_ascii_digit()).count() > 0
                && line
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .starts_with(". "))
    });
    if structural || !text.contains('\n') {
        return text.to_owned();
    }
    text.replace('\n', "  \n")
}

#[allow(clippy::too_many_arguments)]
pub(super) fn block_content(
    kind: &BlockKind,
    trimmed: &str,
    index: usize,
    weak: WeakEntity<EditorView>,
    theme: &Theme,
    resolver: ImageResolver,
    table_row_h: f32,
    table_selected: bool,
    table_cell: Option<(usize, usize)>,
    image_selected: bool,
    callouts: &[(String, String, String)],
) -> gpui::AnyElement {
    match kind {
        BlockKind::Mermaid(src) => mermaid_with_diagnostics(src, theme),
        BlockKind::MathBlock(src) => div()
            .flex()
            .justify_center()
            .py_2()
            .child(math_element(&parse_math(src), 18., theme))
            .into_any_element(),
        BlockKind::TaskList => task_list_element(trimmed, index, weak, theme),
        BlockKind::Rule => div()
            .py_2()
            .child(
                div()
                    .h(px(2.))
                    .rounded_full()
                    .bg(theme.foreground.opacity(0.45)),
            )
            .into_any_element(),
        BlockKind::Heading(level, body) => {
            let (size, line) = match level {
                1 => (25., 32.),
                2 => (19., 26.),
                3 => (16., 22.),
                4 => (14., 20.),
                5 => (13., 19.),
                _ => (12., 18.),
            };
            div()
                .text_size(px(size))
                .line_height(px(line))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(
                    TextView::markdown(("preview-heading", index), highlight_to_mark(body))
                        .image_source(move |uri| resolver(uri)),
                )
                .into_any_element()
        }

        BlockKind::Callout(id, body, explicit_title) => {
            let (title, color_hex) = callouts
                .iter()
                .find(|(held, _, _)| held == id)
                .map(|(_, title, color)| (title.clone(), color.clone()))
                .unwrap_or_else(|| (id.clone(), "#57606a".to_owned()));
            let title = if explicit_title.is_empty() {
                title
            } else {
                explicit_title.clone()
            };
            let color = gpui::rgb(
                u32::from_str_radix(color_hex.trim_start_matches('#'), 16).unwrap_or(0x57606a),
            );
            let text = eirvan_document::knowledge::wiki_links_to_markdown(&highlight_to_mark(
                &soft_breaks_to_hard(body),
            ));
            div()
                .rounded(px(design::radius::CARD))
                .border_1()
                .border_color(color.opacity(0.45))
                .bg(color.opacity(0.08))
                .px_3()
                .py_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .pb_1()
                        .child(
                            div()
                                .w(px(8.))
                                .h(px(8.))
                                .rounded_full()
                                .bg(color)
                                .flex_none(),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(color)
                                .child(title),
                        ),
                )
                .when(!body.is_empty(), |this| {
                    this.child(
                        TextView::markdown(("preview-callout", index), text)
                            .image_source(move |uri| resolver(uri)),
                    )
                })
                .into_any_element()
        }
        BlockKind::Table => table_element(
            trimmed,
            index,
            weak,
            theme,
            table_row_h,
            table_selected,
            table_cell,
        ),
        BlockKind::Image(alt, src, percent) => {
            // Remote images cannot be fetched by GPUI; show a
            // clean placeholder box with the alt text instead of
            // a collapsed broken icon + scattered alt line.
            // (Clipped pages download images locally, so this is
            // for hand-written / older remote references.)
            if src.starts_with("https://") || src.starts_with("http://") {
                return v_flex()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .h(px(120.))
                    .rounded(px(design::radius::CARD))
                    .border_1()
                    .border_color(theme.border.opacity(design::hairline::ROW))
                    .bg(theme.muted.opacity(0.45))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(
                        if alt.is_empty() {
                            t("远程图片（未下载）").to_owned()
                        } else {
                            alt.clone()
                        },
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child(t("远程图片未下载，剪藏时会自动保存到本地")),
                    )
                    .into_any_element();
            }
            let uri = gpui::SharedUri::from(src.clone());
            let source = resolver(&uri);
            v_flex()
                .items_center()
                .gap_1()
                .py_1()
                .child(
                    div()
                        // No max_w_full cap: 125%..200% must
                        // visibly grow past the column (the cap
                        // made the slider's top half a no-op).
                        .w(gpui::relative(*percent as f32 / 100.))
                        .flex_none()
                        .when(image_selected, |this| {
                            this.rounded(px(design::radius::CARD))
                                .border_1()
                                .border_color(theme.primary)
                                .p_1()
                        })
                        .child(
                            gpui::img(source)
                                .w_full()
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .when(!alt.is_empty(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(alt.clone()),
                    )
                })
                .into_any_element()
        }
        // Score blocks are drawn by score.rs in preview_pane;
        // this fallback (feature off) shows the source as code.
        BlockKind::Plain | BlockKind::Score(..) => {
            // Wiki links [[笔记名]] render as links with an
            // eirvan-wiki: scheme; clicks route back through
            // dispatch (wiki_links switch), other links open in
            // the system browser as before.
            let text = eirvan_document::knowledge::wiki_links_to_markdown(&highlight_to_mark(
                &soft_breaks_to_hard(trimmed),
            ));
            TextView::markdown(("preview-text", index), text)
                .image_source(move |uri| resolver(uri))
                .on_link_click(move |url, _, window, cx| {
                    if let Some(encoded) = url.strip_prefix("eirvan-wiki:") {
                        let target = eirvan_document::knowledge::percent_decode(encoded);
                        if let Some(view) = weak.upgrade() {
                            view.update(cx, |this, cx| {
                                this.dispatch(super::Command::WikiLinkOpen(target), window, cx);
                            });
                        }
                    } else {
                        cx.open_url(url);
                    }
                })
                .into_any_element()
        }
    }
}

/// Native preview table: themed grid (header tint, hairline
/// borders from the theme), cell row height from settings so
/// rows breathe; selected state draws the accent frame the
/// toolbar then acts on. Cell text shows display form (inline
/// markers folded), matching click-edit.
fn table_element(
    trimmed: &str,
    index: usize,
    weak: WeakEntity<EditorView>,
    theme: &Theme,
    row_h: f32,
    selected: bool,
    selected_cell: Option<(usize, usize)>,
) -> gpui::AnyElement {
    let Some(table) = parse_table(trimmed) else {
        return div().into_any_element();
    };
    let cols = table.cols().max(1);
    let mut grid = v_flex()
        .rounded(px(design::radius::CARD))
        .border_1()
        .border_color(if selected {
            theme.primary
        } else {
            theme.border.opacity(design::hairline::SHELL)
        })
        .overflow_hidden();
    for (row_at, row) in table.cells.iter().enumerate() {
        let header = row_at == 0;
        let mut line = h_flex().items_stretch();
        if header {
            line = line.bg(theme.primary.opacity(0.10));
        } else if row_at % 2 == 0 {
            line = line.bg(theme.muted.opacity(0.35));
        }
        for col in 0..cols {
            let cell = row.get(col).cloned().unwrap_or_default();
            let display = super::wysiwyg::HiddenMarkup::parse(&cell)
                .display()
                .to_owned();
            let align = table.aligns.get(col).copied().unwrap_or(ColumnAlign::None);
            let cell_selected = selected && selected_cell == Some((row_at, col));
            let weak = weak.clone();
            let mut cell_el = div()
                .id(("preview-table-cell", index * 10000 + row_at * 100 + col))
                .flex_1()
                .when(cell_selected, |this| this.bg(theme.primary.opacity(0.22)))
                .on_click(move |_, window, cx| {
                    // First click selects table+cell (toolbar
                    // target); clicking the selected cell again
                    // falls through to block edit.
                    if !cell_selected {
                        cx.stop_propagation();
                        if let Some(view) = weak.upgrade() {
                            view.update(cx, |this, cx| {
                                this.dispatch(
                                    Command::SelectTableCell(index, row_at, col),
                                    window,
                                    cx,
                                );
                            });
                        }
                    }
                })
                .min_w_0()
                .min_h(px(row_h))
                .px_3()
                .flex()
                .items_center()
                .text_sm()
                .line_height(px(row_h * 0.62))
                .when(header, |this| this.font_weight(gpui::FontWeight::SEMIBOLD))
                .when(col > 0, |this| {
                    this.border_l_1()
                        .border_color(theme.border.opacity(design::hairline::DIVIDER))
                });
            cell_el = match align {
                ColumnAlign::Center => cell_el.justify_center(),
                ColumnAlign::Right => cell_el.justify_end(),
                _ => cell_el.justify_start(),
            };
            line = line.child(cell_el.child(display));
        }
        if row_at > 0 {
            line = line
                .border_t_1()
                .border_color(theme.border.opacity(design::hairline::DIVIDER));
        }
        grid = grid.child(line);
    }
    grid.into_any_element()
}

/// Table sync toolbar under a preview table: add/delete row and
/// column, set column alignment. Every button dispatches through
/// the command layer (feature switch checked there); mouse-down
/// stops here so clicking never puts the caret in the paragraph.
pub(super) fn table_toolbar(
    index: usize,
    weak: WeakEntity<EditorView>,
    theme: &Theme,
) -> gpui::AnyElement {
    let button = |id: &'static str, label: &'static str, op: TableOpKind| {
        let weak = weak.clone();
        Button::new((id, index))
            .ghost()
            .xsmall()
            .label(label)
            .on_click(move |_, window, cx| {
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.dispatch(Command::TableOp(index, op), window, cx);
                    });
                }
            })
    };
    let mut row = h_flex()
        .id(("table-toolbar", index))
        .gap_1()
        .px_2()
        .py_1()
        .rounded(px(design::radius::CARD))
        .border_1()
        .border_color(theme.border.opacity(design::hairline::SHELL))
        .bg(theme.popover)
        .shadow_md()
        .items_center()
        // Toolbar clicks operate on the table; they must not fall
        // through to the paragraph's click-to-write.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(t("表格")),
        )
        .child(button("table-add-row", t("+行"), TableOpKind::AddRow))
        .child(button("table-add-col", t("+列"), TableOpKind::AddCol))
        .child(button("table-del-row", t("−行"), TableOpKind::DeleteRow))
        .child(button("table-del-col", t("−列"), TableOpKind::DeleteCol));
    for (align, label) in TABLE_ALIGNS {
        row = row.child(button(
            match align {
                ColumnAlign::Left => "table-align-left",
                ColumnAlign::Center => "table-align-center",
                _ => "table-align-right",
            },
            t(label),
            TableOpKind::AlignCol(align),
        ));
    }
    row.into_any_element()
}

/// Selected-image toolbar: ratio dropdown (25%..200% presets)
/// plus a 5%..200% segment slider, Word/Typora style. Clicks
/// stop propagation so they never start paragraph editing.
pub(super) fn image_toolbar(
    index: usize,
    percent: u16,
    weak: WeakEntity<EditorView>,
    theme: &Theme,
) -> gpui::AnyElement {
    let ratio_weak = weak.clone();
    let mut slider = h_flex().gap_0p5().items_center().flex_wrap();
    for step in (5..=200u16).step_by(5) {
        let weak = weak.clone();
        slider = slider.child(
            div()
                .id(("image-size-seg", index * 1000 + step as usize))
                .w(px(6.))
                .h(px(14.))
                .rounded_full()
                .cursor_pointer()
                .bg(if step <= percent {
                    theme.primary
                } else {
                    theme.muted.opacity(0.6)
                })
                .on_mouse_down(MouseButton::Left, {
                    let weak = weak.clone();
                    move |_, window, cx| {
                        cx.stop_propagation();
                        if let Some(view) = weak.upgrade() {
                            view.update(cx, |this, cx| {
                                this.dispatch(Command::ImageResize(index, step), window, cx);
                            });
                        }
                    }
                })
                .on_mouse_move(move |event: &gpui::MouseMoveEvent, window, cx| {
                    if event.pressed_button == Some(MouseButton::Left)
                        && let Some(view) = weak.upgrade()
                    {
                        view.update(cx, |this, cx| {
                            this.dispatch(Command::ImageResize(index, step), window, cx);
                        });
                    }
                }),
        );
    }
    h_flex()
        .id(("image-toolbar", index))
        .gap_2()
        .px_2()
        .py_1()
        .rounded(px(design::radius::CARD))
        .border_1()
        .border_color(theme.border.opacity(design::hairline::SHELL))
        .bg(theme.popover)
        .shadow_md()
        .items_center()
        .flex_wrap()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(t("图片大小")),
        )
        .child(
            Button::new(("image-ratio", index))
                .ghost()
                .xsmall()
                .label(format!("{percent}% \u{25be}"))
                .on_click(move |event: &gpui::ClickEvent, window, cx| {
                    cx.stop_propagation();
                    let position = event.position();
                    if let Some(view) = ratio_weak.upgrade() {
                        view.update(cx, |this, cx| {
                            this.dispatch(
                                Command::GlassMenuAt(
                                    super::GlassMenuKind::ImageRatio(index),
                                    position.x.as_f32(),
                                    position.y.as_f32() + 18.,
                                ),
                                window,
                                cx,
                            );
                        });
                    }
                }),
        )
        .child(slider)
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("5%–200%"),
        )
        .into_any_element()
}

fn task_list_element(
    trimmed: &str,
    index: usize,
    weak: WeakEntity<EditorView>,
    theme: &Theme,
) -> gpui::AnyElement {
    let mut list = v_flex().gap_0p5();
    for (line_no, line) in trimmed.lines().enumerate() {
        let stripped = line.trim_start();
        let indent = (line.len() - stripped.len()) as f32 * 7.;
        let task = stripped
            .strip_prefix("- [ ]")
            .map(|rest| (false, rest.trim()))
            .or_else(|| {
                stripped
                    .strip_prefix("- [x]")
                    .or_else(|| stripped.strip_prefix("- [X]"))
                    .map(|rest| (true, rest.trim()))
            });
        match task {
            Some((checked, text)) => {
                let weak = weak.clone();
                list = list.child(
                    h_flex()
                        .gap_2()
                        .items_start()
                        .pl(px(indent))
                        .child(
                            div()
                                .id(("task-check", index * 1000 + line_no))
                                .flex_none()
                                .w(px(16.))
                                .h(px(16.))
                                .mt(px(2.))
                                .rounded_sm()
                                .border_1()
                                .border_color(theme.primary.opacity(0.7))
                                .bg(if checked {
                                    theme.primary
                                } else {
                                    theme.background.opacity(0.)
                                })
                                .text_color(theme.primary_foreground)
                                .text_xs()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(if checked { "✓" } else { "" })
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(view) = weak.upgrade() {
                                        view.update(cx, |this, cx| {
                                            this.dispatch(
                                                Command::ToggleTask(index, line_no),
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                })
                                // Ticking the box must not also open
                                // the paragraph for writing.
                                .on_click(|_, _, cx| cx.stop_propagation()),
                        )
                        .child(
                            div()
                                .when(checked, |this| this.text_color(theme.muted_foreground))
                                .child(TextView::markdown(
                                    ("task-text", index * 1000 + line_no),
                                    highlight_to_mark(text),
                                )),
                        ),
                );
            }
            None => {
                let text = stripped
                    .strip_prefix("- ")
                    .or_else(|| stripped.strip_prefix("* "))
                    .unwrap_or(stripped);
                if !text.is_empty() {
                    list = list.child(
                        h_flex()
                            .gap_2()
                            .pl(px(indent))
                            .child(div().text_color(theme.muted_foreground).child("•"))
                            .child(TextView::markdown(
                                ("task-text", index * 1000 + line_no),
                                highlight_to_mark(text),
                            )),
                    );
                }
            }
        }
    }
    list.into_any_element()
}

// ---- Math (native token layout) ----

fn math_element(tokens: &[MathToken], size: f32, theme: &Theme) -> gpui::AnyElement {
    let mut row = h_flex().items_center().gap_0p5();
    for token in tokens {
        row = row.child(math_token(token, size, theme));
    }
    row.into_any_element()
}

fn math_text(text: String, size: f32, theme: &Theme) -> gpui::AnyElement {
    div()
        .text_size(px(size))
        .text_color(theme.foreground)
        .child(text)
        .into_any_element()
}

fn math_token(token: &MathToken, size: f32, theme: &Theme) -> gpui::AnyElement {
    match token {
        MathToken::Text(text) => math_text(text.clone(), size, theme),
        MathToken::Symbol(symbol) => math_text(symbol.to_string(), size, theme),
        MathToken::Function(name) => math_text(name.clone(), size, theme),
        MathToken::Command(name) => math_text(format!("\\{name}"), size, theme),
        MathToken::Group(inner) | MathToken::Styled { content: inner, .. } => {
            math_element(inner, size, theme)
        }
        MathToken::Superscript(inner) => div()
            .pb(px(size * 0.55))
            .child(math_element(inner, size * 0.72, theme))
            .into_any_element(),
        MathToken::Subscript(inner) => div()
            .pt(px(size * 0.55))
            .child(math_element(inner, size * 0.72, theme))
            .into_any_element(),
        MathToken::Fraction {
            numerator,
            denominator,
        } => v_flex()
            .items_center()
            .px_1()
            .child(math_element(numerator, size * 0.85, theme))
            .child(div().w_full().h(px(1.)).bg(theme.foreground.opacity(0.8)))
            .child(math_element(denominator, size * 0.85, theme))
            .into_any_element(),
        MathToken::Binomial { top, bottom } => h_flex()
            .items_center()
            .child(math_text("(".into(), size * 1.3, theme))
            .child(
                v_flex()
                    .items_center()
                    .child(math_element(top, size * 0.85, theme))
                    .child(math_element(bottom, size * 0.85, theme)),
            )
            .child(math_text(")".into(), size * 1.3, theme))
            .into_any_element(),
        MathToken::Sqrt { index, radicand } => h_flex()
            .items_start()
            .when_some(index.clone(), |this, index| {
                this.child(
                    div()
                        .pb(px(size * 0.5))
                        .child(math_element(&index, size * 0.65, theme)),
                )
            })
            .child(math_text("√".into(), size, theme))
            .child(
                div()
                    .border_t_1()
                    .border_color(theme.foreground.opacity(0.8))
                    .px_0p5()
                    .child(math_element(radicand, size, theme)),
            )
            .into_any_element(),
        MathToken::Accent { kind, content } => {
            let mark = match kind.as_str() {
                "hat" | "widehat" => "^",
                "vec" => "→",
                "bar" | "overline" => "¯",
                "dot" => "˙",
                "tilde" | "widetilde" => "~",
                _ => "",
            };
            v_flex()
                .items_center()
                .child(math_text(mark.into(), size * 0.7, theme))
                .child(math_element(content, size, theme))
                .into_any_element()
        }
        MathToken::Matrix { kind, rows } => {
            let (open, close) = match kind.as_str() {
                "pmatrix" => ("(", ")"),
                "bmatrix" => ("[", "]"),
                "Bmatrix" => ("{", "}"),
                "vmatrix" => ("|", "|"),
                "Vmatrix" => ("‖", "‖"),
                "cases" => ("{", ""),
                _ => ("", ""),
            };
            let bracket = size * (0.9 + rows.len() as f32 * 0.55);
            h_flex()
                .items_center()
                .gap_1()
                .child(math_text(open.into(), bracket, theme))
                .child(v_flex().gap_1().children(rows.iter().map(|row| {
                    h_flex().gap_3().children(
                        row.iter()
                            .map(|cell| math_element(cell, size * 0.92, theme)),
                    )
                })))
                .child(math_text(close.into(), bracket, theme))
                .into_any_element()
        }
        MathToken::Space => div().w(px(size * 0.4)).into_any_element(),
        MathToken::LineBreak => div().w_full().h(px(2.)).into_any_element(),
    }
}

// ---- Mermaid (native drawing) ----

fn stroke_line(
    window: &mut gpui::Window,
    from: Point<Pixels>,
    to: Point<Pixels>,
    width: f32,
    color: gpui::Hsla,
) {
    let mut builder = PathBuilder::stroke(px(width));
    builder.move_to(from);
    builder.line_to(to);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn arrow_head(
    window: &mut gpui::Window,
    tip: Point<Pixels>,
    from: Point<Pixels>,
    color: gpui::Hsla,
) {
    let dx = tip.x.as_f32() - from.x.as_f32();
    let dy = tip.y.as_f32() - from.y.as_f32();
    let len = (dx * dx + dy * dy).sqrt().max(1.);
    let (ux, uy) = (dx / len, dy / len);
    let (px_, py_) = (-uy, ux);
    let base_x = tip.x.as_f32() - ux * 9.;
    let base_y = tip.y.as_f32() - uy * 9.;
    let mut builder = PathBuilder::fill();
    builder.add_polygon(
        &[
            tip,
            point(px(base_x + px_ * 4.), px(base_y + py_ * 4.)),
            point(px(base_x - px_ * 4.), px(base_y - py_ * 4.)),
        ],
        true,
    );
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Diagram plus, when the source looks broken, a line-located
/// hint under it instead of silently dropping the bad line.
pub(super) fn mermaid_with_diagnostics(src: &str, theme: &Theme) -> gpui::AnyElement {
    let diagram = mermaid_element(&parse_mermaid(src), theme);
    let diagnostics = mermaid_diagnostics(src);
    if diagnostics.is_empty() {
        return diagram;
    }
    v_flex()
        .gap_1()
        .child(diagram)
        .children(diagnostics.iter().take(3).map(|d| {
            let problem = match d.kind {
                MermaidProblem::UnknownHeader => {
                    t("第一行应是 flowchart、graph 或 sequenceDiagram")
                }
                MermaidProblem::Unbalanced => t("括号或引号没配对"),
                MermaidProblem::DanglingArrow => t("箭头后面没有目标节点"),
                MermaidProblem::MissingColon => t("时序消息缺少冒号（写法：甲->>乙: 文字）"),
                MermaidProblem::Empty => t("Mermaid 图为空"),
            };
            div().text_xs().text_color(theme.danger).child(tf(
                "Mermaid 第 {line} 行：{problem}",
                &[
                    ("line", d.line.to_string()),
                    ("problem", problem.to_owned()),
                ],
            ))
        }))
        .into_any_element()
}

fn mermaid_element(diagram: &MermaidDiagram, theme: &Theme) -> gpui::AnyElement {
    match diagram.kind {
        MermaidKind::Sequence => sequence_element(diagram, theme),
        MermaidKind::Flowchart => flowchart_element(diagram, theme),
    }
}

type EdgeLine = ((f32, f32), (f32, f32), Option<String>);

/// Layered flowchart layout: BFS depth from roots gives rows
/// (TD) or columns (LR); nodes in a layer spread across. Edges are
/// canvas lines with arrowheads under glass node boxes.
fn flowchart_element(diagram: &MermaidDiagram, theme: &Theme) -> gpui::AnyElement {
    if diagram.nodes.is_empty() {
        return div()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(t("Mermaid 图为空，在代码块里写 graph TD 等图定义后会渲染"))
            .into_any_element();
    }
    let horizontal = diagram
        .direction
        .as_deref()
        .is_some_and(|d| d == "LR" || d == "RL");
    let index_of: HashMap<&str, usize> = diagram
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();
    let mut depth = vec![0usize; diagram.nodes.len()];
    for _ in 0..diagram.nodes.len() {
        let mut changed = false;
        for edge in &diagram.edges {
            if let (Some(&from), Some(&to)) = (
                index_of.get(edge.from.as_str()),
                index_of.get(edge.to.as_str()),
            ) && depth[to] < depth[from] + 1
                && depth[from] < diagram.nodes.len()
            {
                depth[to] = depth[from] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let layers = depth.iter().max().copied().unwrap_or(0) + 1;
    let mut per_layer: Vec<Vec<usize>> = vec![Vec::new(); layers];
    for (i, d) in depth.iter().enumerate() {
        per_layer[*d].push(i);
    }
    let widest = per_layer.iter().map(Vec::len).max().unwrap_or(1);
    let node_w = 150f32;
    let node_h = 44f32;
    let gap_x = 36f32;
    let gap_y = 42f32;
    let (width, height) = if horizontal {
        (
            layers as f32 * (node_w + gap_x) + gap_x,
            widest as f32 * (node_h + gap_y) + gap_y,
        )
    } else {
        (
            widest as f32 * (node_w + gap_x) + gap_x,
            layers as f32 * (node_h + gap_y) + gap_y,
        )
    };
    let mut centres: Vec<(f32, f32)> = vec![(0., 0.); diagram.nodes.len()];
    for (layer, nodes) in per_layer.iter().enumerate() {
        for (slot, &node) in nodes.iter().enumerate() {
            let spread = if horizontal { height } else { width };
            let step = spread / (nodes.len() + 1) as f32;
            let across = step * (slot + 1) as f32;
            let along = gap_y
                + layer as f32 * ((if horizontal { node_w } else { node_h }) + gap_y)
                + (if horizontal { node_w } else { node_h }) / 2.;
            centres[node] = if horizontal {
                (along, across)
            } else {
                (across, along)
            };
        }
    }
    let edges: Vec<EdgeLine> = diagram
        .edges
        .iter()
        .filter_map(|edge| {
            let from = *index_of.get(edge.from.as_str())?;
            let to = *index_of.get(edge.to.as_str())?;
            Some((centres[from], centres[to], edge.label.clone()))
        })
        .collect();
    let line_color = theme.muted_foreground.opacity(0.85);
    let canvas_edges = edges.clone();
    let mut root = div()
        .relative()
        .w(px(width))
        .h(px(height))
        .max_w_full()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let origin = bounds.origin;
                    for ((fx, fy), (tx, ty), _) in &canvas_edges {
                        let from = point(origin.x + px(*fx), origin.y + px(*fy));
                        let to = point(origin.x + px(*tx), origin.y + px(*ty));
                        stroke_line(window, from, to, 1.6, line_color);
                        arrow_head(window, to, from, line_color);
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
    for ((fx, fy), (tx, ty), label) in &edges {
        if let Some(label) = label {
            root = root.child(
                div()
                    .absolute()
                    .left(px((fx + tx) / 2. - 30.))
                    .top(px((fy + ty) / 2. - 9.))
                    .w(px(60.))
                    .text_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .bg(theme.background.opacity(0.85))
                    .child(label.clone()),
            );
        }
    }
    for (i, node) in diagram.nodes.iter().enumerate() {
        let (cx, cy) = centres[i];
        let radius = match node.shape {
            NodeShape::Circle | NodeShape::Stadium => px(node_h / 2.),
            NodeShape::Rounded | NodeShape::Database => px(14.),
            NodeShape::Diamond => px(6.),
            _ => px(10.),
        };
        root = root.child(
            div()
                .absolute()
                .left(px(cx - node_w / 2.))
                .top(px(cy - node_h / 2.))
                .w(px(node_w))
                .h(px(node_h))
                .rounded(radius)
                .border_1()
                .border_color(theme.primary.opacity(0.55))
                .bg(theme.popover)
                .shadow_sm()
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .text_sm()
                .text_color(theme.foreground)
                .child(node.label.clone()),
        );
    }
    div()
        .flex()
        .justify_center()
        .py_2()
        .child(root)
        .into_any_element()
}

/// Sequence diagram: participant boxes on top, lifelines down,
/// message arrows between columns with labels.
fn sequence_element(diagram: &MermaidDiagram, theme: &Theme) -> gpui::AnyElement {
    if diagram.participants.is_empty() {
        return div()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(t("Mermaid 图为空，在代码块里写 graph TD 等图定义后会渲染"))
            .into_any_element();
    }
    let col_w = 170f32;
    let row_h = 40f32;
    let head_h = 46f32;
    let width = diagram.participants.len() as f32 * col_w;
    let height = head_h + (diagram.messages.len() + 1) as f32 * row_h;
    let centre = |id: &str| -> f32 {
        diagram
            .participants
            .iter()
            .position(|p| p.id == id)
            .map(|i| i as f32 * col_w + col_w / 2.)
            .unwrap_or(col_w / 2.)
    };
    let lifelines: Vec<f32> = diagram.participants.iter().map(|p| centre(&p.id)).collect();
    let arrows: Vec<(f32, f32, f32)> = diagram
        .messages
        .iter()
        .enumerate()
        .map(|(i, message)| {
            (
                centre(&message.from),
                centre(&message.to),
                head_h + (i + 1) as f32 * row_h,
            )
        })
        .collect();
    let line_color = theme.muted_foreground.opacity(0.7);
    let mut root = div()
        .relative()
        .w(px(width))
        .h(px(height))
        .max_w_full()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let origin = bounds.origin;
                    for x in &lifelines {
                        stroke_line(
                            window,
                            point(origin.x + px(*x), origin.y + px(head_h - 6.)),
                            point(origin.x + px(*x), origin.y + bounds.size.height),
                            1.,
                            line_color.opacity(0.55),
                        );
                    }
                    for (fx, tx, y) in &arrows {
                        let from = point(origin.x + px(*fx), origin.y + px(*y));
                        let to = point(origin.x + px(*tx), origin.y + px(*y));
                        if (fx - tx).abs() < 1. {
                            // Self message: small loop to the right.
                            let mid = point(origin.x + px(fx + 34.), origin.y + px(*y));
                            let down = point(origin.x + px(fx + 34.), origin.y + px(y + 16.));
                            let back = point(origin.x + px(*tx), origin.y + px(y + 16.));
                            stroke_line(window, from, mid, 1.6, line_color);
                            stroke_line(window, mid, down, 1.6, line_color);
                            stroke_line(window, down, back, 1.6, line_color);
                            arrow_head(window, back, down, line_color);
                        } else {
                            stroke_line(window, from, to, 1.6, line_color);
                            arrow_head(window, to, from, line_color);
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
    for (i, participant) in diagram.participants.iter().enumerate() {
        root = root.child(
            div()
                .absolute()
                .left(px(i as f32 * col_w + 14.))
                .top(px(2.))
                .w(px(col_w - 28.))
                .h(px(head_h - 10.))
                .rounded(px(design::radius::CARD))
                .border_1()
                .border_color(theme.primary.opacity(0.55))
                .bg(theme.popover)
                .shadow_sm()
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .text_sm()
                .text_color(theme.foreground)
                .child(participant.label.clone()),
        );
    }
    for (i, message) in diagram.messages.iter().enumerate() {
        let fx = centre(&message.from);
        let tx = centre(&message.to);
        let (left, width) = if (fx - tx).abs() < 1. {
            (fx + 38., 150.)
        } else {
            (fx.min(tx), (fx - tx).abs())
        };
        root = root.child(
            div()
                .absolute()
                .left(px(left))
                .top(px(head_h + (i + 1) as f32 * row_h - 20.))
                .w(px(width))
                .text_center()
                .text_xs()
                .text_color(theme.foreground)
                .child(message.text.clone()),
        );
    }
    div()
        .flex()
        .justify_center()
        .py_2()
        .child(root)
        .into_any_element()
}

/// Context is unused here; kept for symmetry with other overlay
/// builders if interactive diagram editing lands later.
#[allow(dead_code)]
fn _unused(_: &mut Context<EditorView>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_blocks_classify_code_diagram_score() {
        // Presentation renders slide.markdown via classify +
        // the preview dispatch; each block kind must be
        // recognised, never flattened to plain text.
        let md = "# 演示\n\n```c\nint main() { return 0; }\n```\n\n```mermaid\ngraph TD; A-->B\n```\n\n```abc\nX:1\nK:C\nC D E F|\n```\n\n正文段落\n";
        let slides = eirvan_document::export::split_slides("文档", md);
        assert_eq!(slides.len(), 1);
        let kinds: Vec<&str> = eirvan_document::split(&slides[0].markdown)
            .into_iter()
            .map(|block| block.trim())
            .filter(|block| !block.is_empty())
            .map(|block| match classify(block) {
                BlockKind::Score(..) => "score",
                BlockKind::Mermaid(_) => "mermaid",
                _ if eirvan_document::code::parse_fence(block).is_some() => "code",
                _ => "plain",
            })
            .collect();
        assert_eq!(kinds, ["code", "mermaid", "score", "plain"]);
        // Nested linked image renders as image, no syntax leak.
        assert_eq!(
            parse_image_block("[![Safaris](https://x.test/a.jpg)](https://x.test/page)"),
            Some(("Safaris".to_owned(), "https://x.test/a.jpg".to_owned(), 100))
        );
    }

    #[test]
    fn soft_breaks_render_as_typed_lines() {
        // User repro: multi-line paragraph must not merge
        // when rendered, nor change when clicked into.
        let text = "我我我 w 我我\n我w w\n我\nw我";
        assert_eq!(
            soft_breaks_to_hard(text),
            "我我我 w 我我  \n我w w  \n我  \nw我"
        );
        assert_eq!(soft_breaks_to_hard("- 甲\n- 乙"), "- 甲\n- 乙");
        assert_eq!(soft_breaks_to_hard("单行"), "单行");
    }

    #[test]
    fn callout_parse() {
        assert_eq!(
            parse_callout("> [!warning]\n> 小心\n> 第二行"),
            Some((
                "warning".to_owned(),
                "小心\n第二行".to_owned(),
                String::new()
            ))
        );
        assert_eq!(parse_callout("> 普通引用"), None);
        assert_eq!(
            parse_callout("> [!note] 我的标题\n> 内容"),
            Some(("note".to_owned(), "内容".to_owned(), "我的标题".to_owned()))
        );
        assert_eq!(
            parse_callout("> [!note]"),
            Some(("note".to_owned(), String::new(), String::new()))
        );
    }

    #[test]
    fn image_percent_parse_and_rewrite() {
        assert_eq!(
            parse_image_block("![图|50%](assets/a.png)"),
            Some(("图".to_owned(), "assets/a.png".to_owned(), 50))
        );
        assert_eq!(
            parse_image_block("![图](assets/a.png)"),
            Some(("图".to_owned(), "assets/a.png".to_owned(), 100))
        );
        assert_eq!(parse_image_block("文字 ![图](a.png)"), None);
        assert_eq!(
            parse_image_block("![图](<my pic.png>)"),
            Some(("图".to_owned(), "my pic.png".to_owned(), 100))
        );
        assert_eq!(
            parse_image_block("![图|50%](a.png \"标题\")"),
            Some(("图".to_owned(), "a.png".to_owned(), 50))
        );
        assert_eq!(
            set_image_percent("![图](assets/a.png)", 25).as_deref(),
            Some("![图|25%](assets/a.png)")
        );
        assert_eq!(
            set_image_percent("![图|25%](assets/a.png)", 100).as_deref(),
            Some("![图](assets/a.png)")
        );
        assert_eq!(
            set_image_percent("![图](assets/a.png)", 999).as_deref(),
            Some("![图|200%](assets/a.png)")
        );
    }

    #[test]
    fn heading_levels_and_focus_typography() {
        assert_eq!(heading_level("# 标题"), Some(1));
        assert_eq!(heading_level("###### 标题"), Some(6));
        assert_eq!(heading_level("####### 不是标题"), None);
        assert_eq!(heading_level("#没有空格"), Some(1)); // CJK habit, still a heading
        assert_eq!(heading_level("正文 # 不是"), None);

        let h2 = focus_style("## 标题");
        assert!(h2.semibold && !h2.mono);
        // Setext headings keep heading typography on click.
        assert_eq!(focus_heading_level("标题\n==="), Some(1));
        assert_eq!(focus_heading_level("标题\n---"), Some(2));
        assert!(focus_style("标题\n===").semibold);
        assert_eq!(focus_heading_level("标题\n\n正文"), None);
        // Heading plus a following paragraph is body text again
        // (focus will have moved to the new paragraph).
        let split = focus_style("## 标题\n\n正文");
        assert!(!split.semibold);
        assert!(focus_style("```rust\nlet x = 1;\n```").mono);
        assert!(focus_style("$$x^2$$").mono);
        let body = focus_style("普通段落 **加粗**");
        assert!(!body.mono && !body.semibold);
    }

    #[test]
    fn click_offset_lands_near_the_click() {
        let source = "一二三四五六七八九十";
        // Start, middle and end of a single line.
        assert_eq!(click_offset(source, 0., 5., 800., 22., 22., 14.), 0);
        let mid = click_offset(source, 70., 5., 800., 22., 22., 14.);
        assert_eq!(&source[mid..mid + 3], "六");
        assert_eq!(
            click_offset(source, 800., 5., 800., 22., 22., 14.),
            source.len()
        );
        // Second row of a two-row paragraph points into its
        // second half, on a char boundary.
        let wrapped = "abcdefghijklmnopqrst";
        let at = click_offset(wrapped, 0., 30., 100., 44., 22., 14.);
        assert_eq!(at, 10);
        assert_eq!(click_offset("", 10., 10., 100., 22., 22., 14.), 0);
    }

    #[test]
    fn classify_score_and_mermaid_fence_variants() {
        assert!(matches!(
            classify("~~~abc\nC D E\n~~~"),
            BlockKind::Score(eirvan_score::ScoreKind::Abc, _)
        ));
        assert!(matches!(
            classify("```guitar-tab\ne|---|\n```"),
            BlockKind::Score(eirvan_score::ScoreKind::Tab, _)
        ));
        assert!(matches!(
            classify("~~~mermaid\nflowchart TD\n~~~"),
            BlockKind::Mermaid(_)
        ));
        assert!(matches!(
            classify("```mermaid \nflowchart TD\n```"),
            BlockKind::Mermaid(_)
        ));
        assert!(matches!(
            classify("```rust\nlet x = 1;\n```"),
            BlockKind::Plain
        ));
    }

    #[test]
    fn fenced_click_lands_on_the_clicked_line() {
        let body = "let a = 1;\nlet b = 2;\nlet c = 3;";
        // Below the pill bar, second code line, near its start.
        let at = fenced_click_offset(body, 4., 38. + 20., 800., 120., 20., false);
        assert_eq!(&body[at..at + 3], "let");
        assert!(body[..at].contains("let a"));
        // Clicking the pill bar area still enters at line one.
        assert_eq!(
            fenced_click_offset(body, 0., 10., 800., 120., 20., false),
            0
        );
        // Drawn surface: bottom third -> last body line start.
        let at = fenced_click_offset(body, 400., 110., 800., 120., 20., true);
        assert_eq!(&body[at..], "let c = 3;");
        assert_eq!(fenced_click_offset("", 10., 10., 800., 120., 20., false), 0);
    }

    #[test]
    fn segment_for_cursor_follows_splits() {
        // "甲\n\n乙\n\n": blocks of (full, trimmed) lengths.
        let segments = [(5, 3), (5, 3)];
        assert_eq!(segment_for_cursor(&segments, 0), (0, 0));
        assert_eq!(segment_for_cursor(&segments, 3), (0, 3));
        // Caret in the blank separator heads to the next segment.
        assert_eq!(segment_for_cursor(&segments, 4), (1, 0));
        assert_eq!(segment_for_cursor(&segments, 8), (1, 3));
        assert_eq!(segment_for_cursor(&segments, 99), (1, 3));
        assert_eq!(segment_for_cursor(&[], 0), (0, 0));
    }
}
