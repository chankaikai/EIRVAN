//! Hidden-markup WYSIWYG model for preview editing.
//!
//! The preview focus paragraph used to expand its Markdown source
//! in place (Typora-style): clicking a paragraph revealed `#`,
//! `**`, `[]()`, `>`, `-` and friends. The user rule now is pure
//! WYSIWYG — editing never shows syntax characters; formatting
//! comes from shortcuts and the ribbon. So the block editor holds
//! *display text* (markers folded away, structure shown as the
//! glyphs a reader sees: `•`, `☐`, `│`, table cells split by
//! tabs), and this module owns the two-way mapping:
//!
//! - [`HiddenMarkup::parse`] splits a block's Markdown source
//!   into segments — visible text, hidden markers (paired
//!   open/close), structural markers (heading hashes, fences)
//!   and fixed glyphs whose display form differs from the source
//!   (`- [ ] ` ↔ `☐ `, ` | ` ↔ tab). Segments cover the source
//!   contiguously, so an untouched block rebuilds byte-identical.
//! - [`HiddenMarkup::apply_display_edit`] diffs the edited
//!   display text against the old one and rebuilds the source
//!   segment by segment: markers around surviving text stay,
//!   markers whose text was deleted entirely are cleaned up,
//!   typing at a styled boundary continues the style, Enter in
//!   a list/quote repeats its prefix, Enter after a heading
//!   splits the paragraph, and a blank line typed inside a
//!   styled span closes and reopens the markers around the split
//!   so block split/merge downstream stays safe. The result is
//!   reparsed, so Markdown typed or pasted by hand (`**字**`,
//!   `# 标题`) folds into display form immediately.
//! - Offset mapping both ways lets clicks, format commands
//!   (which transform source ranges) and selections cross between
//!   the display surface and the source without either side
//!   knowing about the other.
//!
//! Known boundary: the block editor is a plain textarea, so the
//! paragraph being edited shows its text at the block's size and
//! weight (heading/code via `focus_style`) but inline bold /
//! italic / link colour only reappear once the caret leaves and
//! the paragraph renders again. No syntax characters are shown
//! either way.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SegKind {
    /// Visible text; display slice == source slice.
    Text,
    /// Hidden opening marker of a paired inline construct.
    Open,
    /// Hidden closing marker of a paired inline construct.
    Close,
    /// Hidden structural marker (heading hashes, code fence,
    /// math delimiters, escape backslash). Never cleaned up.
    Structural,
    /// Display glyph standing in for source syntax (`• ` for
    /// `- `, tab for ` | `). Editing into it drops the syntax.
    FixedGlyph,
    /// Display text that is literal source when edited
    /// (ordered-list number `1. `).
    FixedLiteral,
}

#[derive(Clone, Debug)]
struct Seg {
    kind: SegKind,
    source: Range<usize>,
    display: Range<usize>,
    /// Pairing id for Open/Close markers.
    pair: Option<u32>,
    /// Keep the pair even when its text is emptied (images:
    /// deleting the alt text must not delete the image).
    keep_empty: bool,
    /// Concatenated inline wrappers around a text segment, for
    /// closing/reopening around a typed blank line.
    style_open: String,
    style_close: String,
    /// Source prefix a typed Enter repeats on the next line
    /// (list bullet, task box, quote bar, next ordered number).
    line_prefix: Option<String>,
    /// Text segment is a heading body: Enter splits the block.
    heading: bool,
    /// Text segment is a table cell: Enter becomes `<br>`.
    table_cell: bool,
    /// Text segment is a fenced/math block body (may be empty):
    /// first typed text needs the framing newline before the
    /// closing fence restored.
    fence_body: bool,
    /// Empty unclosed fence: typed text needs a leading newline
    /// so it does not fuse with the language tag.
    fence_lead: bool,
}

impl Seg {
    fn plain(kind: SegKind, source: Range<usize>, display: Range<usize>) -> Self {
        Self {
            kind,
            source,
            display,
            pair: None,
            keep_empty: false,
            style_open: String::new(),
            style_close: String::new(),
            line_prefix: None,
            heading: false,
            table_cell: false,
            fence_body: false,
            fence_lead: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SpanStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: bool,
    pub underline: bool,
    pub highlight: bool,
    pub sup: bool,
    pub sub: bool,
}

/// One preview block parsed into display text + segment map.
#[derive(Clone, Debug)]
pub(super) struct HiddenMarkup {
    source: String,
    display: String,
    segs: Vec<Seg>,
}

/// Result of applying a display-text edit.
pub(super) struct DisplayEdit {
    pub source: String,
    pub display: String,
    /// Caret in the new display text.
    pub display_caret: usize,
    /// Caret in the new source (for split/merge bookkeeping).
    pub source_caret: usize,
}

struct Builder<'a> {
    source: &'a str,
    display: String,
    segs: Vec<Seg>,
    stack: Vec<(u32, String, String)>,
    next_pair: u32,
    line_prefix: Option<String>,
    heading: bool,
    table_cell: bool,
    fence_body: bool,
    fence_lead: bool,
}

impl<'a> Builder<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            display: String::new(),
            segs: Vec::new(),
            stack: Vec::new(),
            next_pair: 0,
            line_prefix: None,
            heading: false,
            table_cell: false,
            fence_body: false,
            fence_lead: false,
        }
    }

    fn at(&self) -> usize {
        self.display.len()
    }

    fn text(&mut self, range: Range<usize>) {
        if range.is_empty() && !self.fence_body {
            return;
        }
        let start = self.at();
        self.display.push_str(&self.source[range.clone()]);
        let mut seg = Seg::plain(SegKind::Text, range, start..self.at());
        seg.style_open = self
            .stack
            .iter()
            .map(|(_, open, _)| open.as_str())
            .collect();
        seg.style_close = self
            .stack
            .iter()
            .rev()
            .map(|(_, _, close)| close.as_str())
            .collect();
        seg.line_prefix = self.line_prefix.clone();
        seg.heading = self.heading;
        seg.table_cell = self.table_cell;
        seg.fence_body = self.fence_body;
        seg.fence_lead = self.fence_lead;
        self.segs.push(seg);
    }

    fn marker(&mut self, range: Range<usize>, kind: SegKind) {
        if range.is_empty() {
            return;
        }
        let at = self.at();
        self.segs.push(Seg::plain(kind, range, at..at));
    }

    fn structural(&mut self, range: Range<usize>) {
        self.marker(range, SegKind::Structural);
    }

    /// Opens a paired construct; `close_text` is remembered for
    /// blank-line style reopening.
    fn open(&mut self, range: Range<usize>, close_text: &str, keep_empty: bool) -> u32 {
        let pair = self.next_pair;
        self.next_pair += 1;
        let open_text = self.source[range.clone()].to_owned();
        let at = self.at();
        let mut seg = Seg::plain(SegKind::Open, range, at..at);
        seg.pair = Some(pair);
        seg.keep_empty = keep_empty;
        self.segs.push(seg);
        self.stack.push((pair, open_text, close_text.to_owned()));
        pair
    }

    fn close(&mut self, range: Range<usize>, pair: u32, keep_empty: bool) {
        let at = self.at();
        let mut seg = Seg::plain(SegKind::Close, range, at..at);
        seg.pair = Some(pair);
        seg.keep_empty = keep_empty;
        self.segs.push(seg);
        self.stack.retain(|(held, _, _)| *held != pair);
    }

    /// Closes an HTML tag pair opened by `open` (the stack entry
    /// whose close text is `</name>`); unmatched closers stay
    /// structural so they never show either.
    fn close_tag(&mut self, range: Range<usize>, name: &str) {
        let close_text = format!("</{name}>");
        if let Some((pair, _, _)) = self
            .stack
            .iter()
            .rev()
            .find(|(_, _, close)| *close == close_text)
            .cloned()
        {
            self.close(range, pair, false);
        } else {
            self.structural(range);
        }
    }

    fn fixed(&mut self, range: Range<usize>, glyph: &str, literal: bool) {
        if range.is_empty() {
            return;
        }
        let start = self.at();
        self.display.push_str(glyph);
        let kind = if literal {
            SegKind::FixedLiteral
        } else {
            SegKind::FixedGlyph
        };
        self.segs.push(Seg::plain(kind, range, start..self.at()));
    }
}

impl HiddenMarkup {
    pub(super) fn parse(source: &str) -> Self {
        let mut builder = Builder::new(source);
        parse_block(&mut builder, 0..source.len());
        // Safety net: segments must cover the source exactly, or
        // rebuilds would silently drop bytes. Any gap (a parser
        // path that forgot a slice) becomes literal text.
        let mut covered = 0usize;
        let mut segs: Vec<Seg> = Vec::with_capacity(builder.segs.len());
        let mut display = String::new();
        for seg in builder.segs {
            if seg.source.start > covered {
                let start = display.len();
                display.push_str(&source[covered..seg.source.start]);
                segs.push(Seg::plain(
                    SegKind::Text,
                    covered..seg.source.start,
                    start..display.len(),
                ));
            }
            let shift = display.len() as isize - seg.display.start as isize;
            display.push_str(&builder.display[seg.display.clone()]);
            let mut seg = seg;
            seg.display = ((seg.display.start as isize + shift) as usize)
                ..((seg.display.end as isize + shift) as usize);
            covered = covered.max(seg.source.end);
            segs.push(seg);
        }
        if covered < source.len() {
            let start = display.len();
            display.push_str(&source[covered..]);
            segs.push(Seg::plain(
                SegKind::Text,
                covered..source.len(),
                start..display.len(),
            ));
        }
        Self {
            source: source.to_owned(),
            display,
            segs,
        }
    }

    pub(super) fn source(&self) -> &str {
        &self.source
    }

    /// Inline-styled display ranges (bold/italic/code/strike/
    /// link) so the editing paragraph can paint them live —
    /// clicking a paragraph used to make bold text thin until
    /// the caret left (plain textarea).
    pub(super) fn styled_spans(&self) -> Vec<(Range<usize>, SpanStyle)> {
        self.segs
            .iter()
            .filter(|seg| seg.kind == SegKind::Text && !seg.display.is_empty())
            .filter_map(|seg| {
                let open = &seg.style_open;
                let bold = open.contains("**")
                    || open.contains("__")
                    || open.contains("<b>")
                    || open.contains("<strong>");
                let rest = open.replace("**", "").replace("__", "");
                let style = SpanStyle {
                    bold,
                    italic: rest.contains('*')
                        || rest.contains('_')
                        || open.contains("<i>")
                        || open.contains("<em>"),
                    code: open.contains('`'),
                    strike: open.contains("~~") || open.contains("<s>") || open.contains("<del>"),
                    link: open.contains('['),
                    underline: open.contains("<u>"),
                    highlight: open.contains("==") || open.contains("<mark>"),
                    sup: open.contains("<sup>"),
                    sub: open.contains("<sub>"),
                };
                (style != SpanStyle::default()).then(|| (seg.display.clone(), style))
            })
            .collect()
    }

    pub(super) fn display(&self) -> &str {
        &self.display
    }

    /// Display offset -> source offset for a caret that is about
    /// to insert text: inside the styled span at boundaries
    /// (typing continues the style), after structural markers at
    /// a line start (typing lands in the item, not before its
    /// bullet).
    pub(super) fn display_to_source_insertion(&self, at: usize) -> usize {
        let at = floor_boundary(&self.display, at.min(self.display.len()));
        match self.insertion_target(at) {
            Some(index) => {
                let seg = &self.segs[index];
                if at <= seg.display.start {
                    seg.source.start
                } else if at >= seg.display.end {
                    seg.source.end
                } else {
                    seg.source.start + (at - seg.display.start)
                }
            }
            None => self.empty_insertion_source(),
        }
    }

    /// Display selection -> source range covering the same
    /// visible text (markers outside the selection stay outside,
    /// so format toggles see them around the range).
    pub(super) fn display_range_to_source(&self, range: Range<usize>) -> Range<usize> {
        let start = floor_boundary(&self.display, range.start.min(self.display.len()));
        let end = floor_boundary(&self.display, range.end.min(self.display.len())).max(start);
        if start == end {
            let at = self.display_to_source_insertion(start);
            return at..at;
        }
        let source_start = self
            .segs
            .iter()
            .find(|seg| seg.kind == SegKind::Text && seg.display.end > start)
            .map(|seg| {
                if start <= seg.display.start {
                    seg.source.start
                } else {
                    seg.source.start + (start - seg.display.start)
                }
            })
            .unwrap_or_else(|| self.display_to_source_insertion(start));
        let source_end = self
            .segs
            .iter()
            .rev()
            .find(|seg| seg.kind == SegKind::Text && seg.display.start < end)
            .map(|seg| {
                if end >= seg.display.end {
                    seg.source.end
                } else {
                    seg.source.start + (end - seg.display.start)
                }
            })
            .unwrap_or(source_start);
        source_start..source_end.max(source_start)
    }

    /// Source offset -> display offset (click landing, format
    /// selection restore). Marker offsets land on the visible
    /// position they fold to.
    pub(super) fn source_to_display(&self, at: usize) -> usize {
        let at = floor_boundary(&self.source, at.min(self.source.len()));
        for (index, seg) in self.segs.iter().enumerate() {
            if at < seg.source.start {
                return seg.display.start;
            }
            // Boundary offsets belong to the following segment
            // (caret after a bullet glyph, inside bold markers),
            // except at the very end of the block.
            if at < seg.source.end || index + 1 == self.segs.len() {
                return match seg.kind {
                    SegKind::Text | SegKind::FixedLiteral => {
                        seg.display.start + (at - seg.source.start).min(seg.display.len())
                    }
                    _ => seg.display.start,
                };
            }
        }
        self.display.len()
    }

    /// Which text segment receives text inserted at display
    /// offset `at`, if any.
    fn insertion_target(&self, at: usize) -> Option<usize> {
        // Inside a text segment: that segment.
        for (index, seg) in self.segs.iter().enumerate() {
            if seg.kind == SegKind::Text && seg.display.start < at && at < seg.display.end {
                return Some(index);
            }
        }
        let line_start = at == 0 || self.display[..at].ends_with('\n');
        let prev = self.segs.iter().enumerate().rev().find(|(_, seg)| {
            matches!(
                seg.kind,
                SegKind::Text | SegKind::FixedGlyph | SegKind::FixedLiteral
            ) && seg.display.end <= at
                && !seg.display.is_empty()
        });
        let next = self.segs.iter().enumerate().find(|(_, seg)| {
            seg.kind == SegKind::Text && seg.display.start >= at && !seg.display.is_empty()
        });
        // At a line start, or right after a fixed glyph (bullet /
        // checkbox / quote bar / cell tab), typing belongs to the
        // following text — after its hidden markers. Everywhere
        // else it continues the preceding text and its style.
        if (line_start || prev.is_some_and(|(_, seg)| seg.kind == SegKind::FixedGlyph))
            && let Some((index, _)) = next
        {
            return Some(index);
        }
        if let Some((index, seg)) = prev
            && seg.kind == SegKind::Text
        {
            return Some(index);
        }
        if let Some((index, _)) = next {
            return Some(index);
        }
        // Empty fenced/math body: typing goes inside the fence.
        self.segs
            .iter()
            .position(|seg| seg.kind == SegKind::Text && seg.fence_body)
    }

    /// Source position for typing into a block with no visible
    /// text at all (empty heading, empty code fence): after the
    /// opening structure, before any closing markers.
    fn empty_insertion_source(&self) -> usize {
        for seg in &self.segs {
            if seg.kind == SegKind::Close {
                return seg.source.start;
            }
        }
        self.source.len()
    }

    /// Applies an edited display text and rebuilds the source.
    /// `caret` is the caret in `new_display` after the edit.
    pub(super) fn apply_display_edit(&mut self, new_display: &str, caret: usize) -> DisplayEdit {
        let caret = floor_boundary(new_display, caret.min(new_display.len()));
        if new_display == self.display {
            let source_caret = self.display_to_source_insertion(caret);
            return DisplayEdit {
                source: self.source.clone(),
                display: self.display.clone(),
                display_caret: caret,
                source_caret,
            };
        }
        // Deleting every visible character deletes the block,
        // structure included — there is no marker left to
        // backspace over in WYSIWYG.
        if new_display.trim().is_empty() {
            // A fenced block stays a (now empty) fenced block:
            // deleting all code / pressing Enter in an empty
            // code block must not delete the block itself
            // (Typora keeps the empty block; Esc/click exits).
            let first = self.source.lines().next().unwrap_or_default().to_owned();
            let trimmed = first.trim_start().to_owned();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                let fence = &trimmed[..3];
                let source = format!("{first}\n{fence}");
                *self = Self::parse(&source);
                return DisplayEdit {
                    source_caret: first.len() + 1,
                    source,
                    display: String::new(),
                    display_caret: 0,
                };
            }
            *self = Self::parse("");
            return DisplayEdit {
                source: String::new(),
                display: String::new(),
                display_caret: 0,
                source_caret: 0,
            };
        }
        let old = self.display.clone();
        // Enter on an empty list/task/quote item exits the
        // structure into a fresh paragraph (Typora behaviour);
        // there is no text segment on that line to attach to.
        if new_display.len() == old.len() + 1
            && new_display.starts_with(&old)
            && new_display.ends_with('\n')
        {
            let last_line = old.rsplit('\n').next().unwrap_or_default().trim();
            if matches!(last_line, "•" | "☐" | "☑" | "│") {
                let source = match self.source.rfind('\n') {
                    Some(at) => format!("{}\n\n", &self.source[..at]),
                    None => String::new(),
                };
                let source_caret = source.len();
                *self = Self::parse(&source);
                return DisplayEdit {
                    display: self.display.clone(),
                    display_caret: self.display.len(),
                    source,
                    source_caret,
                };
            }
        }
        let (prefix, suffix) = common_affixes(&old, new_display);
        let inserted = &new_display[prefix..new_display.len() - suffix];
        // Typing at an empty pair's display position (no-selection
        // format insert: caret inside `<b></b>`/`[[]]`/`<sup></sup>`)
        // belongs INSIDE the pair, not in the preceding text —
        // the diff alone cannot tell, the pair's position can.
        let empty_pair_close = (!inserted.is_empty())
            .then(|| {
                self.segs.windows(2).position(|pair| {
                    pair[0].kind == SegKind::Open
                        && pair[1].kind == SegKind::Close
                        && pair[0].pair == pair[1].pair
                        && pair[0].display.start == prefix
                        && pair[0].display.is_empty()
                })
            })
            .flatten()
            .map(|open| open + 1);
        let target = if empty_pair_close.is_some() {
            None
        } else {
            self.insertion_target(prefix)
        };

        // Emit pieces segment by segment, then clean up marker
        // pairs whose text is gone.
        struct Piece {
            kind: SegKind,
            pair: Option<u32>,
            keep_empty: bool,
            text: String,
        }
        let mut pieces: Vec<Piece> = Vec::with_capacity(self.segs.len() + 1);
        let mut source_caret = 0usize;
        let mut emitted = 0usize;
        let mut inserted_done = false;
        for (index, seg) in self.segs.iter().enumerate() {
            let head = overlap(&old, &seg.display, &(0..prefix));
            let tail = overlap(&old, &seg.display, &(old.len() - suffix..old.len()));
            let is_target = target == Some(index);
            let text = match seg.kind {
                SegKind::Text => {
                    let mut text = String::new();
                    text.push_str(head);
                    if is_target {
                        source_caret = emitted + text.len() + transformed_insert_len(seg, inserted);
                        text.push_str(&transform_insert(seg, inserted));
                        inserted_done = true;
                    }
                    text.push_str(tail);
                    text
                }
                SegKind::Open | SegKind::Close | SegKind::Structural => {
                    self.source[seg.source.clone()].to_owned()
                }
                SegKind::FixedGlyph => {
                    let kept = format!("{head}{tail}");
                    if kept == self.display[seg.display.clone()] {
                        self.source[seg.source.clone()].to_owned()
                    } else {
                        // Glyph edited into: its syntax goes away
                        // (backspacing over ☐ un-tasks the line).
                        String::new()
                    }
                }
                SegKind::FixedLiteral => format!("{head}{tail}"),
            };
            emitted += text.len();
            pieces.push(Piece {
                kind: seg.kind,
                pair: seg.pair,
                keep_empty: seg.keep_empty,
                text,
            });
        }
        if !inserted_done && !inserted.is_empty() {
            // Empty pair at the caret, else no visible text to
            // attach to (empty heading/fence): insert before the
            // closing marker, else at the end.
            let at = empty_pair_close.unwrap_or_else(|| {
                pieces
                    .iter()
                    .position(|piece| piece.kind == SegKind::Close)
                    .unwrap_or(pieces.len())
            });
            source_caret = pieces[..at]
                .iter()
                .map(|piece| piece.text.len())
                .sum::<usize>()
                + inserted.len();
            pieces.insert(
                at,
                Piece {
                    kind: SegKind::Text,
                    pair: None,
                    keep_empty: false,
                    text: inserted.to_owned(),
                },
            );
        }
        if inserted.is_empty() {
            // Pure deletion: caret sits where the deleted text was.
            source_caret = self.display_to_source_insertion(prefix);
            // That offset is in old-source coordinates; the pieces
            // before it are unchanged, so it stays valid unless
            // cleanup removes markers before it (adjusted below).
        }
        // Clean up pairs whose enclosed text is now empty
        // (deleting the bold text removes the ** too), iterating
        // for nesting. Images keep their pair.
        loop {
            let mut remove: Vec<usize> = Vec::new();
            for (index, piece) in pieces.iter().enumerate() {
                if piece.kind != SegKind::Open || piece.keep_empty {
                    continue;
                }
                let Some(pair) = piece.pair else { continue };
                let Some(close) = pieces
                    .iter()
                    .position(|held| held.kind == SegKind::Close && held.pair == Some(pair))
                else {
                    continue;
                };
                if close <= index {
                    continue;
                }
                let inner_empty = pieces[index + 1..close]
                    .iter()
                    .all(|held| held.text.is_empty());
                if inner_empty {
                    remove.push(index);
                    remove.push(close);
                }
            }
            if remove.is_empty() {
                break;
            }
            remove.sort_unstable();
            remove.dedup();
            for &index in &remove {
                if pieces[..index]
                    .iter()
                    .map(|piece| piece.text.len())
                    .sum::<usize>()
                    < source_caret
                {
                    source_caret = source_caret.saturating_sub(pieces[index].text.len());
                }
            }
            for &index in remove.iter().rev() {
                pieces.remove(index);
            }
        }
        let source: String = pieces.iter().map(|piece| piece.text.as_str()).collect();
        let source_caret = floor_boundary(&source, source_caret.min(source.len()));
        *self = Self::parse(&source);
        // Caret in the reparsed display: typed Markdown folds, so
        // the raw display caret may no longer exist; the source
        // caret is the stable anchor. For ordinary typing both
        // agree.
        let display_caret = if self.display == new_display {
            caret
        } else {
            self.source_to_display(source_caret)
        };
        DisplayEdit {
            source,
            display: self.display.clone(),
            display_caret,
            source_caret,
        }
    }
}

/// Inserted text as it lands in the source of `seg`: Enter
/// repeats list/quote prefixes, splits after a heading, becomes
/// `<br>` in a table cell, and a blank line inside a styled span
/// closes/reopens the markers around the paragraph split.
fn transform_insert(seg: &Seg, inserted: &str) -> String {
    if inserted.is_empty() {
        return String::new();
    }
    if seg.table_cell {
        return inserted.replace('\n', "<br>");
    }
    if seg.fence_body && seg.display.is_empty() {
        let lead = if seg.fence_lead { "\n" } else { "" };
        let trail = if inserted.ends_with('\n') { "" } else { "\n" };
        return format!("{lead}{inserted}{trail}");
    }
    let mut text = inserted.to_owned();
    if seg.heading && text.starts_with('\n') && !text.starts_with("\n\n") {
        text.insert(1, '\n');
    }
    if let Some(prefix) = &seg.line_prefix {
        // Single newlines start a sibling line with the same
        // structure; a blank line is a paragraph split and does
        // not repeat the prefix.
        let mut out = String::with_capacity(text.len() + prefix.len());
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            out.push(ch);
            // A trailing newline is Enter at the line end: the
            // caret lands on the new item, so it needs the
            // prefix too. Only a blank line (\n\n) splits the
            // paragraph without repeating it.
            if ch == '\n' && chars.peek().is_none_or(|next| *next != '\n') {
                out.push_str(prefix);
            }
        }
        text = out;
    }
    if !seg.style_open.is_empty() && text.contains("\n\n") {
        text = text.replace(
            "\n\n",
            &format!("{}\n\n{}", seg.style_close, seg.style_open),
        );
    }
    text
}

fn transformed_insert_len(seg: &Seg, inserted: &str) -> usize {
    transform_insert(seg, inserted).len()
}

fn overlap<'a>(text: &'a str, seg: &Range<usize>, keep: &Range<usize>) -> &'a str {
    let start = seg.start.max(keep.start);
    let end = seg.end.min(keep.end);
    if start >= end { "" } else { &text[start..end] }
}

/// Common prefix/suffix lengths (bytes, char boundaries) of two
/// display texts — the edit diff.
fn common_affixes(old: &str, new: &str) -> (usize, usize) {
    let mut prefix = 0usize;
    for (a, b) in old.chars().zip(new.chars()) {
        if a != b {
            break;
        }
        prefix += a.len_utf8();
    }
    let mut suffix = 0usize;
    for (a, b) in old[prefix..].chars().rev().zip(new[prefix..].chars().rev()) {
        if a != b {
            break;
        }
        suffix += a.len_utf8();
    }
    (prefix, suffix)
}

pub(super) fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

// ---- Block parsing ----

fn lines_of(source: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = range.start;
    for (offset, ch) in source[range.clone()].char_indices() {
        if ch == '\n' {
            lines.push(start..range.start + offset);
            start = range.start + offset + 1;
        }
    }
    lines.push(start..range.end);
    lines
}

fn parse_block(builder: &mut Builder, range: Range<usize>) {
    let source = builder.source;
    let text = &source[range.clone()];
    if text.is_empty() {
        return;
    }
    let lines = lines_of(source, range.clone());
    let first = &source[lines[0].clone()];
    let first_trimmed = first.trim_start();

    // Fenced code (```lang / ~~~): fences hidden, code is text.
    // Covers mermaid and any music/abc fence other lanes render.
    for fence in ["```", "~~~"] {
        if first_trimmed.starts_with(fence) {
            let closing = lines
                .iter()
                .skip(1)
                .position(|line| source[(*line).clone()].trim_start().starts_with(fence));
            match closing {
                Some(at) => {
                    let close_line = &lines[at + 1];
                    builder.structural(range.start..lines[0].end + 1);
                    // Code text without the newline before the
                    // closing fence (that newline is structural).
                    // An empty body still gets a (zero-length)
                    // text segment so typing lands inside.
                    builder.fence_body = true;
                    if close_line.start > lines[0].end + 1 {
                        builder.text(lines[0].end + 1..close_line.start - 1);
                        builder.fence_body = false;
                        builder.structural(close_line.start - 1..close_line.end);
                    } else {
                        builder.text(close_line.start..close_line.start);
                        builder.fence_body = false;
                        builder.structural(close_line.start..close_line.end);
                    }
                    // Text lines after the closing fence (same
                    // block, no blank line) stay visible/editable.
                    for line in lines.iter().skip(at + 2) {
                        builder.text(line.start - 1..line.start);
                        parse_line(builder, line.clone());
                    }
                }
                None => {
                    // Unclosed fence: hide the framing newline
                    // too; a lone fence line needs one typed
                    // back before the code (fence_lead).
                    let body_at = if lines[0].end < range.end {
                        lines[0].end + 1
                    } else {
                        lines[0].end
                    };
                    builder.structural(range.start..body_at);
                    builder.fence_body = true;
                    builder.fence_lead = body_at == lines[0].end;
                    builder.text(body_at..range.end);
                    builder.fence_body = false;
                    builder.fence_lead = false;
                }
            }
            return;
        }
    }

    // Block math $$…$$ (single or multi line).
    let trimmed = text.trim();
    if trimmed.starts_with("$$") && trimmed.ends_with("$$") && trimmed.len() > 4 {
        let lead = text.len() - text.trim_start().len();
        let open_end = range.start + lead + 2;
        let close_start = range.end - (text.len() - text.trim_end().len()) - 2;
        if close_start >= open_end {
            builder.structural(range.start..open_end);
            // Keep display free of the framing newlines.
            let mut inner = open_end..close_start;
            if source[inner.clone()].starts_with('\n') {
                builder.structural(inner.start..inner.start + 1);
                inner.start += 1;
            }
            builder.fence_body = true;
            if source[inner.clone()].ends_with('\n') && inner.end > inner.start {
                let end = inner.end;
                inner.end -= 1;
                builder.text(inner);
                builder.fence_body = false;
                builder.structural(end - 1..range.end);
            } else {
                builder.text(inner);
                builder.fence_body = false;
                builder.structural(close_start..range.end);
            }
            return;
        }
    }

    // Front matter: --- yaml ---; inner lines are plain text.
    if first_trimmed == "---"
        && lines.len() > 2
        && source[lines[lines.len() - 1].clone()].trim() == "---"
        && lines[1..lines.len() - 1]
            .iter()
            .any(|line| source[(*line).clone()].contains(':'))
    {
        builder.structural(range.start..lines[0].end + 1);
        let inner_start = lines[0].end + 1;
        let inner_end = lines[lines.len() - 1].start - 1;
        if inner_end > inner_start {
            builder.text(inner_start..inner_end);
        }
        builder.structural(inner_end..range.end);
        return;
    }

    // Table: header row + separator row + body rows. Cells are
    // inline text split by tab glyphs; pipes and the separator
    // row are hidden.
    if lines.len() >= 2 && is_table_separator(&source[lines[1].clone()]) {
        // Table rows run until the first line without a pipe;
        // trailing prose lines in the same block stay editable.
        let table_lines = lines
            .iter()
            .take_while(|line| source[(*line).clone()].contains('|'))
            .count()
            .max(2);
        parse_table(builder, &lines[..table_lines], lines[table_lines - 1].end);
        for line in lines.iter().skip(table_lines) {
            builder.text(line.start - 1..line.start);
            parse_line(builder, line.clone());
        }
        return;
    }

    // Setext heading: plain text line underlined with === or
    // ---. A list/quote/heading first line is not a setext
    // title — "- 苹果\n- " is a list with a fresh empty item
    // (Enter just made it), not a heading underlined by "-".
    if lines.len() == 2 {
        let underline = source[lines[1].clone()].trim();
        let first = source[lines[0].clone()].trim_start();
        let plain_first = !first.is_empty()
            && !first.starts_with(['>', '#'])
            && !["- ", "* ", "+ "].iter().any(|m| first.starts_with(m))
            && !(first.bytes().next().is_some_and(|b| b.is_ascii_digit())
                && first
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .starts_with(['.', ')']));
        if plain_first
            && !underline.is_empty()
            && (underline.chars().all(|c| c == '=') || underline.chars().all(|c| c == '-'))
        {
            builder.heading = true;
            parse_inline(builder, lines[0].clone());
            builder.heading = false;
            builder.structural(lines[0].end..range.end);
            return;
        }
    }

    // Horizontal rule alone on the block.
    if lines.len() == 1 && is_horizontal_rule(first_trimmed) {
        builder.fixed(range, "───", false);
        return;
    }

    // Ordinary lines: headings, quotes, lists, paragraphs.
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            builder.text(line.start - 1..line.start);
        }
        parse_line(builder, line.clone());
    }
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn is_table_separator(line: &str) -> bool {
    let line = line.trim();
    line.contains('-')
        && line
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
        && line.contains('|')
}

fn parse_table(builder: &mut Builder, lines: &[Range<usize>], block_end: usize) {
    for (index, line) in lines.iter().enumerate() {
        if index == 1 {
            // Separator row folds into the header's newline.
            continue;
        }
        if index == 2 {
            // Display newline standing in for
            // "\n| --- | --- |\n" between header and first row.
            builder.fixed(lines[0].end..line.start, "\n", false);
        } else if index > 2 {
            builder.text(line.start - 1..line.start);
        }
        parse_table_row(builder, line.clone());
    }
    if lines.len() == 2 {
        // Header + separator only: keep the separator hidden
        // after the header text.
        builder.structural(lines[0].end..block_end);
    }
}

fn parse_table_row(builder: &mut Builder, line: Range<usize>) {
    let source = builder.source;
    let text = &source[line.clone()];
    // Cell content ranges split by unescaped pipes.
    let mut cells: Vec<Range<usize>> = Vec::new();
    let mut start = line.start;
    let bytes = text.as_bytes();
    for (offset, &byte) in bytes.iter().enumerate() {
        if byte == b'|' && (offset == 0 || bytes[offset - 1] != b'\\') {
            cells.push(start..line.start + offset);
            start = line.start + offset + 1;
        }
    }
    cells.push(start..line.end);
    // Drop the empty cells outside the outer pipes.
    if cells
        .first()
        .is_some_and(|cell| source[cell.clone()].trim().is_empty())
    {
        cells.remove(0);
    }
    if cells
        .last()
        .is_some_and(|cell| source[cell.clone()].trim().is_empty())
    {
        cells.pop();
    }
    if cells.is_empty() {
        builder.text(line);
        return;
    }
    // Leading pipe + padding before the first cell is hidden.
    builder.structural(line.start..trim_range(source, &cells[0]).start);
    for (index, cell) in cells.iter().enumerate() {
        let content = trim_range(source, cell);
        if index > 0 {
            // " | " between cells shows as one tab.
            let prev_end = trim_range(source, &cells[index - 1]).end;
            builder.fixed(prev_end..content.start, "\t", false);
        }
        builder.table_cell = true;
        parse_inline(builder, content);
        builder.table_cell = false;
    }
    let last_end = trim_range(source, cells.last().unwrap()).end;
    if last_end < line.end {
        builder.structural(last_end..line.end);
    }
}

fn trim_range(source: &str, range: &Range<usize>) -> Range<usize> {
    let text = &source[range.clone()];
    let lead = text.len() - text.trim_start().len();
    let trail = text.len() - text.trim_end().len();
    if lead + trail >= text.len() {
        // Whitespace-only cell: anchor at its middle so the
        // surrounding fixed/structural slices still cover it.
        let at = range.start + lead.min(text.len());
        return at..at;
    }
    range.start + lead..range.end - trail
}

/// One source line: structural prefix (quote/list/heading) plus
/// inline content.
fn parse_line(builder: &mut Builder, line: Range<usize>) {
    let source = builder.source;
    let text = &source[line.clone()];
    if text.trim().is_empty() {
        builder.text(line);
        return;
    }
    let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
    let rest_at = line.start + indent;
    let rest = &text[indent..];

    // Quote bars (possibly nested), then the quoted line itself
    // may be a heading or list.
    if rest.starts_with('>') {
        let mut at = rest_at;
        let mut prefix = String::new();
        while source[at..line.end].starts_with('>') {
            let after = at + 1;
            let with_space = source[after..line.end].starts_with(' ');
            let end = if with_space { after + 1 } else { after };
            builder.fixed(at..end, "│ ", false);
            prefix.push_str(&source[at..end]);
            at = end;
            let spaces =
                source[at..line.end].len() - source[at..line.end].trim_start_matches(' ').len();
            if spaces > 0 && !source[at + spaces..line.end].starts_with('>') {
                break;
            }
            at += spaces;
        }
        let saved = builder.line_prefix.take();
        builder.line_prefix = Some(prefix);
        parse_line_content(builder, at..line.end, indent);
        builder.line_prefix = saved;
        return;
    }
    if indent > 0 {
        // Indentation is layout, shown as-is.
        builder.text(line.start..rest_at);
    }
    parse_line_content(builder, rest_at..line.end, indent);
}

/// Line content after indent/quote: heading, list item, footnote
/// definition, or plain paragraph text.
fn parse_line_content(builder: &mut Builder, range: Range<usize>, indent: usize) {
    let source = builder.source;
    let text = &source[range.clone()];
    let quote_prefix = builder.line_prefix.clone().unwrap_or_default();

    // Callout marker `[!note]`: shows as a card title chip,
    // never raw syntax, while editing the card body.
    if let Some(inner) = text
        .strip_prefix("[!")
        .and_then(|rest| rest.strip_suffix(']'))
        && !inner.trim().is_empty()
    {
        builder.fixed(range.clone(), &format!("▸ {}", inner.trim()), false);
        return;
    }

    // ATX heading.
    let hashes = text.bytes().take_while(|b| *b == b'#').count();
    // `#标题` (no space, common CJK habit) is a heading too:
    // rendered as one and edited without the hashes showing.
    if (1..=6).contains(&hashes) && (text.len() == hashes || !text[hashes..].starts_with('#')) {
        let spaces = text[hashes..].len() - text[hashes..].trim_start_matches([' ', '\t']).len();
        let body_at = range.start + hashes + spaces;
        builder.structural(range.start..body_at);
        // Optional closing hashes.
        let body = &source[body_at..range.end];
        let closing = body
            .trim_end()
            .strip_suffix(|c: char| c == '#')
            .map(|_| {
                let trimmed = body.trim_end();
                let run = trimmed.bytes().rev().take_while(|b| *b == b'#').count();
                let before = &trimmed[..trimmed.len() - run];
                if before.ends_with([' ', '\t']) && !before.trim().is_empty() {
                    body_at + before.len()
                } else {
                    range.end
                }
            })
            .unwrap_or(range.end);
        builder.heading = true;
        parse_inline(builder, body_at..closing);
        builder.heading = false;
        if closing < range.end {
            builder.structural(closing..range.end);
        }
        return;
    }

    // Task / bullet list item.
    for marker in ["- [ ] ", "- [x] ", "- [X] ", "- [ ]", "- [x]", "- [X]"] {
        if let Some(body) = text.strip_prefix(marker) {
            let checked = marker.contains('x') || marker.contains('X');
            let glyph = if checked { "☑ " } else { "☐ " };
            builder.fixed(range.start..range.start + marker.len(), glyph, false);
            let saved = builder.line_prefix.take();
            builder.line_prefix = Some(format!("{quote_prefix}{}", " ".repeat(indent) + "- [ ] "));
            parse_inline(
                builder,
                range.start + marker.len()..range.start + marker.len() + body.len(),
            );
            builder.line_prefix = saved;
            return;
        }
    }
    for marker in ["- ", "* ", "+ "] {
        if text.starts_with(marker) || text == marker.trim_end() {
            let marker_len = marker.len().min(text.len());
            builder.fixed(range.start..range.start + marker_len, "• ", false);
            let saved = builder.line_prefix.take();
            builder.line_prefix = Some(format!("{quote_prefix}{}{marker}", " ".repeat(indent)));
            parse_inline(builder, range.start + marker_len..range.end);
            builder.line_prefix = saved;
            return;
        }
    }

    // Ordered list item: the number is shown and stays literal.
    let digits = text.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
        && digits <= 9
        && (text[digits..].starts_with(". ") || text[digits..].starts_with(") "))
    {
        let marker_len = digits + 2;
        builder.fixed(
            range.start..range.start + marker_len,
            &text[..marker_len],
            true,
        );
        let number: u64 = text[..digits].parse().unwrap_or(1);
        let saved = builder.line_prefix.take();
        builder.line_prefix = Some(format!(
            "{quote_prefix}{}{}. ",
            " ".repeat(indent),
            number + 1
        ));
        parse_inline(builder, range.start + marker_len..range.end);
        builder.line_prefix = saved;
        return;
    }

    // Footnote definition [^id]: text.
    if text.starts_with("[^")
        && let Some(close) = text.find("]:")
    {
        let id = &text[2..close];
        let spaces = text[close + 2..].len() - text[close + 2..].trim_start_matches(' ').len();
        builder.fixed(
            range.start..range.start + close + 2 + spaces,
            &format!("[{id}] "),
            false,
        );
        parse_inline(builder, range.start + close + 2 + spaces..range.end);
        return;
    }

    parse_inline(builder, range);
}

// ---- Inline parsing ----

const HTML_TAGS: &[&str] = &[
    "u", "b", "i", "em", "strong", "s", "del", "mark", "sub", "sup", "span", "div", "p", "small",
    "big", "kbd", "code", "a", "font", "center",
];

fn parse_inline(builder: &mut Builder, range: Range<usize>) {
    let source = builder.source;
    let mut at = range.start;
    let mut plain_start = range.start;
    while at < range.end {
        let rest = &source[at..range.end];
        let ch = rest.chars().next().unwrap();
        let matched = match ch {
            '\\' => match_escape(builder, at, range.end, &mut plain_start),
            '`' => match_code_span(builder, at, range.end, &mut plain_start),
            '!' if rest.starts_with("![") => {
                match_link(builder, at, range.end, &mut plain_start, true)
            }
            '[' => match_link(builder, at, range.end, &mut plain_start, false)
                .or_else(|| match_wiki(builder, at, range.end, &mut plain_start))
                .or_else(|| match_footnote_ref(builder, at, range.end, &mut plain_start)),
            '<' => match_angle(builder, at, range.end, &mut plain_start),
            '*' | '_' | '~' | '=' | '$' => match_emphasis(builder, at, range.end, &mut plain_start),
            _ => None,
        };
        match matched {
            Some(next) => {
                at = next;
                plain_start = next;
            }
            None => at += ch.len_utf8(),
        }
    }
    if plain_start < range.end {
        builder.text(plain_start..range.end);
    }
}

fn flush_plain(builder: &mut Builder, plain_start: usize, at: usize) {
    if plain_start < at {
        builder.text(plain_start..at);
    }
}

fn match_escape(
    builder: &mut Builder,
    at: usize,
    end: usize,
    plain_start: &mut usize,
) -> Option<usize> {
    let source = builder.source;
    let next = source[at + 1..end].chars().next()?;
    if !next.is_ascii_punctuation() {
        return None;
    }
    flush_plain(builder, *plain_start, at);
    builder.structural(at..at + 1);
    builder.text(at + 1..at + 1 + next.len_utf8());
    Some(at + 1 + next.len_utf8())
}

fn match_code_span(
    builder: &mut Builder,
    at: usize,
    end: usize,
    plain_start: &mut usize,
) -> Option<usize> {
    let source = builder.source;
    // Empty pair `` from the no-selection inline-code command.
    if source[at..end].starts_with("``") && !source[at + 2..end].starts_with('`') {
        flush_plain(builder, *plain_start, at);
        let pair = builder.open(at..at + 1, "`", false);
        builder.close(at + 1..at + 2, pair, false);
        return Some(at + 2);
    }
    let ticks = source[at..end].bytes().take_while(|b| *b == b'`').count();
    let fence = "`".repeat(ticks);
    let inner_start = at + ticks;
    let close = source[inner_start..end].find(&fence)? + inner_start;
    // The closing run must be exactly `ticks` long.
    let after = close + ticks;
    if source[after..end].starts_with('`') {
        return None;
    }
    let inner = &source[inner_start..close];
    if inner.is_empty() {
        // Empty pair `` `` from the no-selection format command:
        // folds away, caret/typing lands inside.
        flush_plain(builder, *plain_start, at);
        let pair = builder.open(at..inner_start, &fence, false);
        builder.close(close..after, pair, false);
        return Some(after);
    }
    flush_plain(builder, *plain_start, at);
    // Markdown trims one framing space pair inside code spans.
    let (lead, trail) = if inner.len() > 2
        && inner.starts_with(' ')
        && inner.ends_with(' ')
        && !inner.trim().is_empty()
    {
        (1, 1)
    } else {
        (0, 0)
    };
    let pair = builder.open(at..inner_start + lead, &fence, false);
    builder.text(inner_start + lead..close - trail);
    builder.close(close - trail..after, pair, false);
    Some(after)
}

/// `[text](url)` / `![alt](src)` / `[text][ref]`.
fn match_link(
    builder: &mut Builder,
    at: usize,
    end: usize,
    plain_start: &mut usize,
    image: bool,
) -> Option<usize> {
    let source = builder.source;
    let bracket = if image { at + 1 } else { at };
    let label_start = bracket + 1;
    let label_end = find_label_end(source, label_start, end)?;
    let after_label = label_end + 1;
    // Inline destination (url "title").
    let (dest_end, close_end) = if source[after_label..end].starts_with('(') {
        let close = find_destination_end(source, after_label + 1, end)?;
        (close, close + 1)
    } else if source[after_label..end].starts_with('[') {
        let close = source[after_label..end].find(']')? + after_label;
        (close, close + 1)
    } else {
        return None;
    };
    let _ = dest_end;
    flush_plain(builder, *plain_start, at);
    let close_text = source[label_end..close_end].to_owned();
    let pair = builder.open(at..label_start, &close_text, image);
    parse_inline(builder, label_start..label_end);
    builder.close(label_end..close_end, pair, image);
    Some(close_end)
}

fn find_label_end(source: &str, start: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = start;
    while at < end {
        match source.as_bytes()[at] {
            b'\\' => at += 1,
            b'[' => depth += 1,
            b']' => {
                if depth == 0 {
                    return Some(at);
                }
                depth -= 1;
            }
            b'\n' => return None,
            _ => {}
        }
        at += 1;
    }
    None
}

fn find_destination_end(source: &str, start: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = start;
    while at < end {
        match source.as_bytes()[at] {
            b'\\' => at += 1,
            b'(' => depth += 1,
            b')' => {
                if depth == 0 {
                    return Some(at);
                }
                depth -= 1;
            }
            b'\n' => return None,
            _ => {}
        }
        at += 1;
    }
    None
}

/// `[[笔记]]` / `[[笔记|别名]]` wiki links.
fn match_wiki(
    builder: &mut Builder,
    at: usize,
    end: usize,
    plain_start: &mut usize,
) -> Option<usize> {
    let source = builder.source;
    if !source[at..end].starts_with("[[") {
        return None;
    }
    let close = source[at + 2..end].find("]]")? + at + 2;
    let inner = &source[at + 2..close];
    if inner.contains('\n') {
        return None;
    }
    if inner.is_empty() {
        // `[[]]` just inserted: folds away, typing the note
        // name (with candidate menu) fills it.
        flush_plain(builder, *plain_start, at);
        let pair = builder.open(at..at + 2, "]]", false);
        builder.close(close..close + 2, pair, false);
        return Some(close + 2);
    }
    flush_plain(builder, *plain_start, at);
    if let Some(pipe) = inner.find('|') {
        let alias_at = at + 2 + pipe + 1;
        let pair = builder.open(at..alias_at, "]]", false);
        builder.text(alias_at..close);
        builder.close(close..close + 2, pair, false);
    } else {
        let pair = builder.open(at..at + 2, "]]", false);
        builder.text(at + 2..close);
        builder.close(close..close + 2, pair, false);
    }
    Some(close + 2)
}

fn match_footnote_ref(
    builder: &mut Builder,
    at: usize,
    end: usize,
    plain_start: &mut usize,
) -> Option<usize> {
    let source = builder.source;
    if !source[at..end].starts_with("[^") {
        return None;
    }
    let close = source[at + 2..end].find(']')? + at + 2;
    let id = &source[at + 2..close];
    if id.is_empty() || id.contains(char::is_whitespace) {
        return None;
    }
    flush_plain(builder, *plain_start, at);
    builder.fixed(at..close + 1, &format!("[{id}]"), false);
    Some(close + 1)
}

/// `<https://…>` autolinks and known HTML tags (`<u>`, `</div>`,
/// `<br>`). Unknown angle brackets stay literal text.
fn match_angle(
    builder: &mut Builder,
    at: usize,
    end: usize,
    plain_start: &mut usize,
) -> Option<usize> {
    let source = builder.source;
    let close = source[at..end].find('>')? + at;
    let inner = &source[at + 1..close];
    if inner.contains('\n') || inner.contains('<') {
        return None;
    }
    // Autolink: scheme or email inside angle brackets.
    let is_autolink = (inner.contains("://")
        || inner.starts_with("mailto:")
        || (inner.contains('@') && !inner.contains(char::is_whitespace)))
        && !inner.contains(char::is_whitespace);
    if is_autolink {
        flush_plain(builder, *plain_start, at);
        let pair = builder.open(at..at + 1, ">", false);
        builder.text(at + 1..close);
        builder.close(close..close + 1, pair, false);
        return Some(close + 1);
    }
    let name: String = inner
        .trim_start_matches('/')
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    if name == "br" && !inner.starts_with('/') {
        flush_plain(builder, *plain_start, at);
        builder.fixed(at..close + 1, "\n", false);
        return Some(close + 1);
    }
    if HTML_TAGS.contains(&name.as_str())
        && (inner.len() == name.len()
            || inner.starts_with('/')
            || inner[name.len()..].starts_with([' ', '\t']))
    {
        flush_plain(builder, *plain_start, at);
        // Paired tags (<sup>…</sup>, <u>…</u>) open/close like
        // emphasis markers: an empty pair folds away and typing
        // lands inside; the style stack also feeds the live
        // styled-span overlay. Block tags with attributes
        // (<div align=…>) stay structural.
        if inner.starts_with('/') {
            builder.close_tag(at..close + 1, &name);
        } else if inner.len() == name.len() {
            builder.open(at..close + 1, &format!("</{name}>"), false);
        } else {
            builder.structural(at..close + 1);
        }
        return Some(close + 1);
    }
    None
}

/// `**bold**`, `*italic*`, `~~strike~~`, `==highlight==`,
/// `$math$` and friends. Unmatched or space-padded markers stay
/// literal, so `2 * 3` and `a_b_c` are untouched.
fn match_emphasis(
    builder: &mut Builder,
    at: usize,
    end: usize,
    plain_start: &mut usize,
) -> Option<usize> {
    let source = builder.source;
    let rest = &source[at..end];
    let markers: &[&str] = match rest.chars().next().unwrap() {
        '*' => &["***", "**", "*"],
        '_' => &["___", "__", "_"],
        '~' => &["~~"],
        '=' => &["=="],
        '$' => &["$"],
        _ => return None,
    };
    // Empty pair from the no-selection format command
    // (`****`, `~~~~`, `====`, `$$`, `**` for italic): folds
    // away entirely, typing lands inside the markers.
    for marker in markers {
        // Single-char markers: `**` is also a bold opener, so it
        // is an empty italic pair only when no later `**` closes
        // a bold span on this line.
        let empty_pair = rest.starts_with(&format!("{marker}{marker}"))
            && (marker.len() > 1
                || !rest[marker.len() * 2..].contains(&format!("{marker}{marker}")));
        if empty_pair {
            flush_plain(builder, *plain_start, at);
            let pair = builder.open(at..at + marker.len(), marker, false);
            builder.close(at + marker.len()..at + marker.len() * 2, pair, false);
            return Some(at + marker.len() * 2);
        }
    }
    for marker in markers {
        if !rest.starts_with(marker) {
            continue;
        }
        // Underscore emphasis does not trigger inside a word.
        if marker.starts_with('_')
            && source[..at]
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric())
        {
            continue;
        }
        let inner_start = at + marker.len();
        if inner_start >= end {
            continue;
        }
        let first = source[inner_start..end].chars().next().unwrap();
        if first.is_whitespace() || first == marker.chars().next().unwrap() {
            continue;
        }
        // Find the closing marker; for single * / _ it must not
        // be part of a longer run.
        let mut search = inner_start;
        let close = loop {
            let Some(found) = source[search..end].find(marker) else {
                break None;
            };
            let found = search + found;
            let inner = &source[inner_start..found];
            let prev_ok = !inner.is_empty()
                && !inner.ends_with(char::is_whitespace)
                && !inner.contains("\n\n");
            let run_ok = marker.len() > 1
                || (!source[found + marker.len()..end].starts_with(marker)
                    && !source[..found].ends_with(marker));
            let underscore_ok = !marker.starts_with('_')
                || !source[found + marker.len()..end]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric());
            if prev_ok && run_ok && underscore_ok {
                break Some(found);
            }
            search = found + marker.len();
            if search >= end {
                break None;
            }
        };
        let Some(close) = close else { continue };
        flush_plain(builder, *plain_start, at);
        let pair = builder.open(at..inner_start, marker, false);
        parse_inline(builder, inner_start..close);
        builder.close(close..close + marker.len(), pair, false);
        return Some(close + marker.len());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(source: &str) -> String {
        HiddenMarkup::parse(source).display().to_owned()
    }

    /// Editing the display text the way the textarea would:
    /// replace the whole value, caret at the end.
    fn edit(source: &str, new_display: &str) -> DisplayEdit {
        let mut markup = HiddenMarkup::parse(source);
        markup.apply_display_edit(new_display, new_display.len())
    }

    #[test]
    fn markers_fold_away_in_display() {
        assert_eq!(display("## 标题"), "标题");
        assert_eq!(
            display("普通 **加粗** 和 *斜体* 与 `代码`"),
            "普通 加粗 和 斜体 与 代码"
        );
        assert_eq!(display("[链接文字](https://example.com)"), "链接文字");
        assert_eq!(display("![图片说明](a.png)"), "图片说明");
        assert_eq!(display("> 引用一行"), "│ 引用一行");
        assert_eq!(display("- 第一项\n- 第二项"), "• 第一项\n• 第二项");
        assert_eq!(display("- [ ] 待办\n- [x] 已办"), "☐ 待办\n☑ 已办");
        assert_eq!(display("1. 一\n2. 二"), "1. 一\n2. 二");
        assert_eq!(display("~~删除~~ ==高亮== $x^2$"), "删除 高亮 x^2");
        assert_eq!(display("[[笔记名|别名]]"), "别名");
        assert_eq!(display("[[笔记名]]"), "笔记名");
        assert_eq!(display("<u>下划线</u>"), "下划线");
        assert_eq!(display("```rust\nlet x = 1;\n```"), "let x = 1;");
        assert_eq!(display("```mermaid\ngraph TD\n```"), "graph TD");
        assert_eq!(display("$$\nx^2\n$$"), "x^2");
        assert_eq!(display("---"), "───");
        assert_eq!(
            display("| 列一 | 列二 |\n| --- | --- |\n| 甲 | 乙 |"),
            "列一\t列二\n甲\t乙"
        );
        // Empty pairs (no-selection format insert) fold away.
        assert_eq!(display("前****后"), "前后");
        assert_eq!(display("<sup></sup>"), "");
        assert_eq!(display("x<sub>2</sub>"), "x2");
        assert_eq!(display("[[]]"), "");
        assert_eq!(display("``"), "");
        assert_eq!(display("[](url)"), "");
        // Heading without a space after the hashes.
        assert_eq!(display("#标题一"), "标题一");
        assert_eq!(display("##标题二 **粗**"), "标题二 粗");
        // Literal markers that are not markup stay visible.
        assert_eq!(display("2 * 3 = 6"), "2 * 3 = 6");
        assert_eq!(display("a_b_c"), "a_b_c");
        assert_eq!(display("价格 $5 和 $10"), "价格 $5 和 $10");
    }

    #[test]
    fn untouched_block_rebuilds_byte_identical() {
        for source in [
            "## 标题 **加粗**",
            "- [ ] 待办 [链接](https://x.y \"题\")",
            "| a | b |\n| :--- | ---: |\n| **1** | 2 |",
            "```python\nprint('**not bold**')\n```",
            "> 引用\n> - 列表",
            "普通 *斜 **粗斜** 体* 尾",
        ] {
            let markup = HiddenMarkup::parse(source);
            let rebuilt = edit(source, markup.display());
            assert_eq!(rebuilt.source, source, "source: {source}");
        }
    }

    #[test]
    fn typing_inside_styled_span_keeps_markers() {
        // Append inside bold (caret at its end continues style).
        assert_eq!(edit("**加粗**", "加粗字").source, "**加粗字**");
        // Insert in the middle.
        assert_eq!(
            edit("前 **加粗** 后", "前 加新粗 后").source,
            "前 **加新粗** 后"
        );
        // Heading text edit keeps the hashes.
        assert_eq!(edit("## 标题", "新标题").source, "## 新标题");
        // Link text edit keeps the destination.
        assert_eq!(
            edit("[旧文字](https://example.com)", "新文字").source,
            "[新文字](https://example.com)"
        );
        // List item edit keeps the bullet.
        assert_eq!(
            edit("- 苹果\n- 香蕉", "• 苹果\n• 香蕉梨").source,
            "- 苹果\n- 香蕉梨"
        );
        // Code edit keeps the fence and language.
        assert_eq!(
            edit("```rust\nlet x = 1;\n```", "let x = 2;").source,
            "```rust\nlet x = 2;\n```"
        );
        // Table cell edit keeps pipes and separator.
        assert_eq!(
            edit(
                "| 列一 | 列二 |\n| --- | --- |\n| 甲 | 乙 |",
                "列一\t列二\n甲\t丙"
            )
            .source,
            "| 列一 | 列二 |\n| --- | --- |\n| 甲 | 丙 |"
        );
    }

    #[test]
    fn deleting_styled_text_cleans_markers() {
        // Whole bold span deleted: markers go too.
        assert_eq!(edit("前 **加粗** 后", "前  后").source, "前  后");
        // Partial deletion keeps the span around the rest.
        assert_eq!(edit("**加粗**普通", "加普通").source, "**加**普通");
        // Deleting across a boundary keeps both sides sane.
        assert_eq!(edit("**加粗**普通", "加通").source, "**加**通");
        // Deleting link text removes the whole link.
        assert_eq!(edit("看 [链接](https://x.y) 尾", "看  尾").source, "看  尾");
        // Deleting image alt keeps the image.
        assert_eq!(edit("![说明](a.png)", "").source, "");
        assert_eq!(
            edit("图 ![说明](a.png) 尾", "图  尾").source,
            "图 ![](a.png) 尾"
        );
        // Deleting everything deletes the block structure too.
        assert_eq!(edit("## 标题", "").source, "");
        assert_eq!(edit("- 唯一一项", "").source, "");
        // Backspacing over the checkbox un-tasks the line.
        assert_eq!(edit("- [ ] 待办", "待办").source, "待办");
        assert_eq!(edit("- [ ] 待办", "☐待办").source, "待办");
    }

    #[test]
    fn enter_repeats_structure_and_splits_safely() {
        // Enter at the end of a list item starts a sibling item.
        let out = edit("- 苹果", "• 苹果\n");
        assert_eq!(out.source, "- 苹果\n- ");
        assert_eq!(out.display, "• 苹果\n• ");
        // Enter mid-item splits the item.
        assert_eq!(edit("- 苹果香蕉", "• 苹果\n香蕉").source, "- 苹果\n- 香蕉");
        // Ordered list increments.
        assert_eq!(edit("1. 一", "1. 一\n").source, "1. 一\n2. ");
        // Quote Enter repeats the bar.
        assert_eq!(edit("> 引用", "│ 引用\n").source, "> 引用\n> ");
        // Task Enter makes a fresh unchecked task.
        assert_eq!(edit("- [x] 已办", "☑ 已办\n").source, "- [x] 已办\n- [ ] ");
        // Enter after a heading is a new paragraph (blank line).
        assert_eq!(edit("## 标题", "标题\n").source, "## 标题\n\n");
        // Blank line inside bold closes/reopens around the split.
        assert_eq!(edit("**加粗**", "加\n\n粗").source, "**加**\n\n**粗**");
        // Enter on an empty item exits the list to a paragraph.
        assert_eq!(edit("- 苹果\n- ", "• 苹果\n• \n").source, "- 苹果\n\n");
        assert_eq!(edit("- ", "• \n").source, "");
        // Enter in a table cell becomes <br>, table stays intact.
        assert_eq!(
            edit("| a |\n| --- |\n| 甲 |", "a\n甲\n乙").source,
            "| a |\n| --- |\n| 甲<br>乙 |"
        );
    }

    #[test]
    fn typed_markdown_folds_into_display() {
        let out = edit("普通段落", "普通 **加粗** 段落");
        assert_eq!(out.source, "普通 **加粗** 段落");
        assert_eq!(out.display, "普通 加粗 段落");
        let out = edit("标题", "# 标题");
        assert_eq!(out.source, "# 标题");
        assert_eq!(out.display, "标题");
        let out = edit("事项", "- 事项");
        assert_eq!(out.source, "- 事项");
        assert_eq!(out.display, "• 事项");
    }

    #[test]
    fn mixed_blocks_keep_trailing_prose_visible() {
        assert_eq!(
            display("```rust\nlet x = 1;\n```\n说明文字"),
            "let x = 1;\n说明文字"
        );
        assert_eq!(
            edit("```rust\nlet x = 1;\n```\n说明", "let x = 2;\n说明").source,
            "```rust\nlet x = 2;\n```\n说明"
        );
        assert_eq!(
            display("| a |\n| --- |\n| 甲 |\n表后说明"),
            "a\n甲\n表后说明"
        );
    }

    #[test]
    fn empty_code_block_typing_enter_and_delete_all() {
        // Regression (user, real machine): inserting a code
        // block gave placeholder body text and typing fought
        // it. Empty block: display empty, typing lands inside.
        let markup = HiddenMarkup::parse("```rust\n```");
        assert_eq!(markup.display(), "");
        assert_eq!(
            edit("```rust\n```", "let x = 1;").source,
            "```rust\nlet x = 1;\n```"
        );
        // Enter in the empty block keeps the block.
        assert_eq!(edit("```rust\n```", "\n").source, "```rust\n```");
        // Deleting all code keeps an empty block, not deletion.
        assert_eq!(edit("```rust\nlet x = 1;\n```", "").source, "```rust\n```");
        // Multi-line code with a blank line stays in the fence.
        assert_eq!(
            edit("```python\na = 1\n```", "a = 1\n\nb = 2").source,
            "```python\na = 1\n\nb = 2\n```"
        );
    }

    #[test]
    fn typing_into_empty_pair_lands_inside() {
        assert_eq!(edit("<b></b>", "粗").source, "<b>粗</b>");
        assert_eq!(edit("<sup></sup>", "2").source, "<sup>2</sup>");
        assert_eq!(edit("[[]]", "笔记").source, "[[笔记]]");
        assert_eq!(edit("前****后", "前粗后").source, "前**粗**后");
        // Styled spans carry sup/sub/underline/highlight live.
        let markup = HiddenMarkup::parse("x<sup>2</sup> <u>线</u> ==光==");
        let spans = markup.styled_spans();
        assert!(spans.iter().any(|(_, s)| s.sup));
        assert!(spans.iter().any(|(_, s)| s.underline));
        assert!(spans.iter().any(|(_, s)| s.highlight));
    }

    #[test]
    fn offset_mapping_crosses_both_ways() {
        let markup = HiddenMarkup::parse("## 标题 **加粗** 尾");
        assert_eq!(markup.display(), "标题 加粗 尾");
        // Display selection of 加粗 maps inside the markers.
        let range = markup.display_range_to_source(7..13);
        assert_eq!(&markup.source()[range], "加粗");
        // Source offset inside bold maps back to display.
        assert_eq!(markup.source_to_display(13), 7);
        // Caret at display start inserts after the hashes.
        assert_eq!(markup.display_to_source_insertion(0), 3);
        // Caret at the end of the bold span inserts before **.
        let bold_end = "标题 加粗".len();
        assert_eq!(
            &markup.source()[markup.display_to_source_insertion(bold_end)..],
            "** 尾"
        );
    }
}
