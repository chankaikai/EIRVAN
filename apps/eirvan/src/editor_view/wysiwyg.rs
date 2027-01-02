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
    /// A closing fence/math delimiter follows this (empty) body:
    /// typed text needs the framing newline before it. An
    /// unclosed fence has none — adding one there moved the
    /// caret onto a phantom second line after the first key.
    fence_trail: bool,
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
            fence_trail: false,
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
    pub math: bool,
}

/// One preview block parsed into display text + segment map.
#[derive(Clone, Debug)]
pub(super) struct HiddenMarkup {
    source: String,
    display: String,
    segs: Vec<Seg>,
    /// `(display, source)` caret just past a closing marker the
    /// user typed: the next characters stay outside the style.
    outside: Option<(usize, usize)>,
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
    fence_trail: bool,
    /// Block is a callout card: quote bars are card framing,
    /// not text — showing `│` while editing leaked structure.
    callout: bool,
    /// Text is being typed: half-written syntax stays literal.
    typing: bool,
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
            fence_trail: false,
            typing: false,
            callout: source.lines().any(|line| {
                let line = line.trim_start();
                line.strip_prefix('>')
                    .map(str::trim_start)
                    .is_some_and(|rest| rest.starts_with("[!") && rest.contains(']'))
            }),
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
        seg.fence_trail = self.fence_trail;
        self.segs.push(seg);
    }

    /// Empty text segment (empty quote/callout body line):
    /// typing at its display position must land in THIS line
    /// with its prefix, not fuse into the previous line.
    fn empty_text(&mut self, at: usize) {
        let start = self.at();
        let mut seg = Seg::plain(SegKind::Text, at..at, start..start);
        seg.line_prefix = self.line_prefix.clone();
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
        Self::parse_mode(source, false)
    }

    /// Parse for a block under the caret while typing. A marker
    /// only takes effect once it is complete (Typora): `#`, `-`,
    /// `>` wait for the space, a fence waits for Enter, `**` for
    /// its closing pair.
    pub(super) fn parse_typed(source: &str) -> Self {
        Self::parse_mode(source, true)
    }

    fn parse_mode(source: &str, typing: bool) -> Self {
        let mut builder = Builder::new(source);
        builder.typing = typing;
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
            outside: None,
        }
    }

    /// An empty pair from a ribbon command must stay folded.
    fn has_empty_pair(&self) -> bool {
        self.segs.windows(2).any(|pair| {
            pair[0].kind == SegKind::Open
                && pair[1].kind == SegKind::Close
                && pair[0].pair == pair[1].pair
        })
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
                    // Image alt (`![`) is not a link; wiki `[[` is.
                    link: open.contains('[') && !open.contains("!["),
                    math: open.contains('$'),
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
        if at >= self.source.len() {
            // End of block is end of display — mapping it to
            // the last glyph segment's start put the caret
            // before the new list bullet after Enter, so the
            // next characters landed before the marker.
            return self.display.len();
        }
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
            seg.kind == SegKind::Text
                && seg.display.start >= at
                && (!seg.display.is_empty() || seg.line_prefix.is_some())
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

    /// Records a caret that sits past a closing marker although
    /// it shows at the end of the styled text.
    fn remember_outside(&mut self, display_caret: usize, source_caret: usize) {
        let past_close = self
            .segs
            .iter()
            .any(|seg| seg.kind == SegKind::Close && seg.source.end == source_caret);
        self.outside = (past_close
            && self.display_to_source_insertion(display_caret) < source_caret)
            .then_some((display_caret, source_caret));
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
        // Just closed `**bold**`: keep typing after the marker.
        if let Some((at, source_at)) = self.outside.take()
            && new_display.len() > self.display.len()
            && caret >= at
            && new_display.get(..at) == self.display.get(..at)
            && new_display.get(caret..) == self.display.get(at..)
            && !new_display[at..caret].contains('\n')
        {
            let inserted = &new_display[at..caret];
            let mut source = self.source.clone();
            source.insert_str(source_at, inserted);
            let source_caret = source_at + inserted.len();
            *self = Self::parse_typed(&source);
            let display_caret = self.source_to_display(source_caret);
            self.remember_outside(display_caret, source_caret);
            return DisplayEdit {
                source,
                display: self.display.clone(),
                display_caret,
                source_caret,
            };
        }
        // Enter on a typed fence opener makes the code / math
        // block, closed, with the caret inside.
        if caret == new_display.len()
            && new_display.strip_suffix('\n') == Some(self.display.as_str())
            && self.display == self.source
            && let Some(fence) = bare_fence(&self.source)
        {
            let source = format!("{}\n{fence}", self.source);
            let source_caret = self.source.len() + 1;
            *self = Self::parse(&source);
            return DisplayEdit {
                source,
                display: self.display.clone(),
                display_caret: 0,
                source_caret,
            };
        }
        // Deleting every visible character deletes the block,
        // structure included — there is no marker left to
        // backspace over in WYSIWYG.
        // Inside a fence (code/diagram/mindmap/score) or $$ math,
        // whitespace is body text, not an empty paragraph: the
        // first spaces of an indented mindmap branch, a blank
        // line, Enter in an empty block all used to hit the
        // trim-empty branch below and be eaten (the block reset
        // to empty and the editor value was rewritten), so
        // indentation could never be typed into an empty block.
        // Only deleting the body to truly empty keeps the empty
        // fenced block; any other whitespace-only body goes
        // through the general edit path like any other text.
        let first_line = self.source.lines().next().unwrap_or_default();
        let first_trimmed = first_line.trim_start();
        let fenced = first_trimmed.starts_with("```")
            || first_trimmed.starts_with("~~~")
            || first_trimmed.starts_with("$$");
        // Enter in an empty paragraph: keep the blank lines as
        // the display so the caret visibly moves down (it used
        // to hit the trim-empty branch and vanish — dead key).
        if new_display.trim().is_empty()
            && new_display.contains('\n')
            && self.display.trim().is_empty()
            && !fenced
        {
            let source = new_display.to_owned();
            let caret = floor_boundary(new_display, caret.min(new_display.len()));
            *self = Self::parse(&source);
            return DisplayEdit {
                display: source.clone(),
                display_caret: caret,
                source_caret: caret,
                source,
            };
        }
        if new_display.trim().is_empty() && !(fenced && !new_display.is_empty()) {
            // A fenced block stays a (now empty) fenced block:
            // deleting all code must not delete the block itself
            // (Typora keeps the empty block; Esc/click exits).
            let first = first_line.to_owned();
            let trimmed = first_trimmed.to_owned();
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
            if trimmed.starts_with("$$") {
                let source = "$$\n\n$$".to_owned();
                *self = Self::parse(&source);
                return DisplayEdit {
                    source_caret: 3,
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
        let typed = !inserted.is_empty() && !self.has_empty_pair();
        *self = Self::parse_mode(&source, typed);
        // Caret in the reparsed display: typed Markdown folds, so
        // the raw display caret may no longer exist; the source
        // caret is the stable anchor. For ordinary typing both
        // agree.
        let display_caret = if self.display == new_display {
            caret
        } else {
            self.source_to_display(source_caret)
        };
        if typed {
            self.remember_outside(display_caret, source_caret);
        }
        DisplayEdit {
            source,
            display: self.display.clone(),
            display_caret,
            source_caret,
        }
    }
}

/// An opening fence line with nothing after it yet.
fn bare_fence(line: &str) -> Option<&'static str> {
    let line = line.trim_start();
    if line.contains('\n') {
        None
    } else if line == "$$" {
        Some("$$")
    } else if line.starts_with("```") && !line.trim_start_matches('`').contains('`') {
        Some("```")
    } else if line.starts_with("~~~") && !line.trim_start_matches('~').contains('~') {
        Some("~~~")
    } else {
        None
    }
}

/// A fence opener still being typed at the end of the block is
/// stored closed, so it cannot swallow the paragraphs below.
pub(super) fn close_typed_fence(source: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = source.trim_end();
    let (before, last) = match trimmed.rfind('\n') {
        Some(at) => (&trimmed[..at], &trimmed[at + 1..]),
        None => ("", trimmed),
    };
    let new_paragraph = before.is_empty() || before.ends_with('\n');
    let inside_fence = before
        .lines()
        .filter(|line| {
            let line = line.trim_start();
            line.starts_with("```") || line.starts_with("~~~") || line == "$$"
        })
        .count()
        % 2
        == 1;
    match bare_fence(last) {
        Some(fence) if new_paragraph && !inside_fence => format!("{trimmed}\n{fence}").into(),
        _ => source.into(),
    }
}

/// Backspace at the start of a heading, quote or list item
/// removes that block format and keeps the text (Typora). `None`
/// when there is no such prefix.
pub(super) fn strip_block_prefix(source: &str) -> Option<String> {
    let (first, rest) = match source.split_once('\n') {
        Some((first, rest)) => (first, Some(rest)),
        None => (source, None),
    };
    let line = first.trim_start();
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
    let heading = (1..=6).contains(&hashes);
    let body = if heading {
        line[hashes..].trim_start()
    } else if let Some(body) = line.strip_prefix('>') {
        body.strip_prefix(' ').unwrap_or(body)
    } else if let Some(body) = ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ "]
        .iter()
        .find_map(|marker| line.strip_prefix(marker))
    {
        body
    } else if digits > 0 {
        line[digits..]
            .strip_prefix(". ")
            .or_else(|| line[digits..].strip_prefix(") "))?
    } else {
        return None;
    };
    // Callouts are cards, not a removable quote bar.
    if body.starts_with("[!") {
        return None;
    }
    Some(match rest {
        // The remaining lines keep their own structure.
        Some(rest) => format!("{body}\n\n{rest}"),
        None => body.to_owned(),
    })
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
        // The inserted text IS the whole body, trailing newline
        // included: Enter in an empty block makes a second empty
        // line (body "\n"), it is not the framing newline. The
        // framing newline before a closing fence is always
        // added on top; an unclosed fence gets none.
        let lead = if seg.fence_lead { "\n" } else { "" };
        let trail = if seg.fence_trail { "\n" } else { "" };
        return format!("{lead}{inserted}{trail}");
    }
    let mut text = inserted.to_owned();
    if seg.heading && text.starts_with('\n') && !text.starts_with("\n\n") {
        text.insert(1, '\n');
    }
    if seg.line_prefix.is_none() && !seg.heading && !seg.fence_body {
        // Plain paragraph: Enter is a paragraph break
        // (Typora/Word), i.e. a blank line in Markdown. A
        // single newline is a soft break that renders back
        // as a space — the user's "回车后又回到一行".
        // Existing blank lines stay single paragraph breaks.
        let mut out = String::with_capacity(text.len() + 4);
        let mut chars = text.chars().peekable();
        let mut prev = None;
        while let Some(ch) = chars.next() {
            out.push(ch);
            if ch == '\n' && prev != Some('\n') && chars.peek().is_none_or(|next| *next != '\n') {
                out.push('\n');
            }
            prev = Some(ch);
        }
        text = out;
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

/// Strip trailing blank lines inside a fenced (``` / ~~~) or
/// $$ math block whose closing delimiter is the last line.
/// The framing newline before the closing fence is structural,
/// not a code line: a block must not gain an empty last line
/// the user never typed (rendered card, saved Markdown and
/// copied code all showed one). Blank lines in the middle and
/// a trailing prose line after the fence are untouched. While
/// typing, Enter still opens a fresh line in the editor; this
/// only normalises what is written back / rendered.
pub(super) fn strip_fence_trailing_blank_lines(source: &str) -> String {
    let trimmed = source.trim_end();
    let mut lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() < 2 {
        return source.to_owned();
    }
    let first = lines[0].trim_start();
    let fence = if first.starts_with("```") {
        Some("```")
    } else if first.starts_with("~~~") {
        Some("~~~")
    } else if first.starts_with("$$") {
        Some("$$")
    } else {
        None
    };
    let Some(fence) = fence else {
        return source.to_owned();
    };
    if !lines[lines.len() - 1].trim_start().starts_with(fence) {
        return source.to_owned();
    }
    let close = lines.pop().unwrap();
    while lines.len() > 1 && lines[lines.len() - 1].trim().is_empty() {
        lines.pop();
    }
    lines.push(close);
    lines.join("\n")
}

/// Whether a block carries structure Backspace-at-start must
/// not merge into the previous paragraph (fence/math/heading/
/// list/quote/table/rule/callout): merging concatenated the
/// raw source onto the previous paragraph, so Backspace at the
/// first character of a code/diagram/score block destroyed
/// both blocks.
pub(super) fn is_structural_block(source: &str) -> bool {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return false;
    }
    let first = trimmed.lines().next().unwrap_or_default().trim_start();
    if first.starts_with("```")
        || first.starts_with("~~~")
        || first.starts_with("$$")
        || first.starts_with('>')
        || first.starts_with("#")
        || ["- ", "* ", "+ "].iter().any(|m| first.starts_with(m))
        || first == "-"
        || is_horizontal_rule(first)
    {
        return true;
    }
    let digits = first.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && (first[digits..].starts_with(". ") || first[digits..].starts_with(") ")) {
        return true;
    }
    // Table: header row + separator row.
    let mut lines = trimmed.lines();
    let _ = lines.next();
    lines.next().is_some_and(is_table_separator)
}

/// An empty fenced/math block (nothing typed yet): Backspace
/// at its start deletes the block itself, Typora-style,
/// instead of merging its fence into the previous paragraph.
pub(super) fn is_empty_fenced_block(source: &str) -> bool {
    let trimmed = source.trim();
    let mut lines = trimmed.lines();
    let Some(first) = lines.next() else {
        return false;
    };
    let first = first.trim_start();
    if !(first.starts_with("```") || first.starts_with("~~~") || first.starts_with("$$")) {
        return false;
    }
    // Body lines between the delimiters must all be blank.
    let rest: Vec<&str> = lines.collect();
    let body = match rest.last() {
        Some(last)
            if last.trim().starts_with("```")
                || last.trim().starts_with("~~~")
                || last.trim() == "$$" =>
        {
            &rest[..rest.len() - 1]
        }
        _ => &rest[..],
    };
    body.iter().all(|line| line.trim().is_empty())
}

/// Empty structural block of any kind (fenced code/diagram/
/// score/math, callout with no body, rule, empty heading):
/// Backspace at its start deletes the whole block.
pub(super) fn is_empty_structural_block(source: &str) -> bool {
    if is_empty_fenced_block(source) {
        return true;
    }
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return false;
    }
    if is_horizontal_rule(trimmed) {
        return true;
    }
    // Callout / quote: every line is just the marker or `>`.
    if trimmed.starts_with('>') {
        return trimmed.lines().all(|line| {
            let body = line.trim_start().trim_start_matches('>').trim();
            body.is_empty() || (body.starts_with("[!") && body.ends_with(']'))
        });
    }
    // Empty heading (`#` / `## ` with nothing after).
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    (1..=6).contains(&hashes) && trimmed[hashes..].trim().is_empty()
}

/// What Backspace at a block start should do, given the
/// previous block. Pure so every block kind is testable.
#[derive(Debug, PartialEq)]
pub(super) enum BackspaceAtStart {
    /// Merge into the previous plain paragraph.
    Merge,
    /// Move the caret to the end of the previous structural
    /// block (code/callout/table/score/…) so further
    /// Backspaces delete inside it. Never a dead key.
    EnterPrevious,
    /// First block: nothing before it.
    Nothing,
}

pub(super) fn backspace_at_start(has_previous: bool, previous_is_plain: bool) -> BackspaceAtStart {
    if !has_previous {
        BackspaceAtStart::Nothing
    } else if previous_is_plain {
        BackspaceAtStart::Merge
    } else {
        BackspaceAtStart::EnterPrevious
    }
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
        if first_trimmed.starts_with(fence) && !(builder.typing && bare_fence(text).is_some()) {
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
                    builder.fence_trail = true;
                    if close_line.start > lines[0].end + 1 {
                        builder.text(lines[0].end + 1..close_line.start - 1);
                        builder.fence_body = false;
                        builder.fence_trail = false;
                        builder.structural(close_line.start - 1..close_line.end);
                    } else {
                        builder.text(close_line.start..close_line.start);
                        builder.fence_body = false;
                        builder.fence_trail = false;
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
            builder.fence_trail = true;
            if source[inner.clone()].ends_with('\n') && inner.end > inner.start {
                let end = inner.end;
                inner.end -= 1;
                builder.text(inner);
                builder.fence_body = false;
                builder.fence_trail = false;
                builder.structural(end - 1..range.end);
            } else {
                builder.text(inner);
                builder.fence_body = false;
                builder.fence_trail = false;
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
    if rest.starts_with('>') && !(builder.typing && text == ">") {
        let mut at = rest_at;
        let mut prefix = String::new();
        while source[at..line.end].starts_with('>') {
            let after = at + 1;
            let with_space = source[after..line.end].starts_with(' ');
            let end = if with_space { after + 1 } else { after };
            builder.fixed(at..end, if builder.callout { "" } else { "│ " }, false);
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
    if range.is_empty() {
        builder.empty_text(range.start);
        return;
    }

    // `#`, `-`, `>` are plain characters until the space.
    if builder.typing
        && range.end == source.len()
        && (matches!(text, "-" | "*" | "+" | ">")
            || (text.len() <= 6 && text.bytes().all(|b| b == b'#')))
    {
        builder.text(range);
        return;
    }

    // Callout marker `[!note]` / `[!note] 自定义标题`: shows
    // as a card title chip, never raw syntax, while editing
    // the card body. The explicit title stays editable text.
    if let Some(rest) = text.strip_prefix("[!")
        && let Some(close) = rest.find(']')
        && !rest[..close].trim().is_empty()
    {
        let marker_end = range.start + 2 + close + 1;
        // Show the card's title （总结/提示/…), never the raw
        // id (`summary` read as leaked syntax in the editor).
        let id = rest[..close].trim();
        let title = match id {
            "note" => "提示",
            "tip" => "技巧",
            "important" => "重要",
            "warning" => "警告",
            "caution" => "注意",
            "summary" => "总结",
            "preface" => "前言",
            other => other,
        };
        builder.fixed(range.start..marker_end, &format!("● {title}"), false);
        if marker_end < range.end {
            builder.text(marker_end..range.end);
        }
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
            '&' => match_entity(builder, at, range.end, &mut plain_start),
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
    if !builder.typing && source[at..end].starts_with("``") && !source[at + 2..end].starts_with('`')
    {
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
        if builder.typing {
            return None;
        }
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
    if builder.typing && !image && label_end == label_start {
        return None;
    }
    flush_plain(builder, *plain_start, at);
    let close_text = source[label_end..close_end].to_owned();
    let pair = builder.open(at..label_start, &close_text, image);
    // Obsidian width suffix `![图|50%](src)`: the `|50%` is
    // sizing syntax, not alt text — clicking the image must
    // not reveal it in the display text.
    let label_visible_end = if image {
        let label = &source[label_start..label_end];
        match label.rsplit_once('|') {
            Some((_, suffix))
                if suffix.ends_with('%')
                    && suffix[..suffix.len() - 1]
                        .chars()
                        .all(|c| c.is_ascii_digit())
                    && suffix.len() > 1 =>
            {
                label_start + label.len() - suffix.len() - 1
            }
            _ => label_end,
        }
    } else {
        label_end
    };
    parse_inline(builder, label_start..label_visible_end);
    if label_visible_end < label_end {
        builder.structural(label_visible_end..label_end);
    }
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
        if builder.typing {
            return None;
        }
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

/// HTML entities (`&amp;`, `&lt;`, `&#65;`, `&nbsp;`): rendered
/// preview shows the decoded character, so the editing display
/// must too — clicking must not reveal `&amp;` syntax. The
/// entity is a fixed glyph: untouched it rebuilds byte-identical,
/// edited it becomes the literal character.
fn match_entity(
    builder: &mut Builder,
    at: usize,
    end: usize,
    plain_start: &mut usize,
) -> Option<usize> {
    let source = builder.source;
    let semi = source[at..end].find(';')? + at;
    if semi - at > 12 {
        return None;
    }
    let entity = &source[at + 1..semi];
    let decoded = match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" | "#39" => Some('\''),
        "nbsp" => Some(' '),
        _ => entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .or_else(|| {
                entity
                    .strip_prefix('#')
                    .and_then(|dec| dec.parse::<u32>().ok())
            })
            .and_then(char::from_u32),
    }?;
    flush_plain(builder, *plain_start, at);
    builder.fixed(at..semi + 1, &decoded.to_string(), false);
    Some(semi + 1)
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
        } else if matches!(
            name.as_str(),
            "div" | "p" | "center" | "span" | "font" | "a"
        ) && inner.len() != name.len()
        {
            // Block/unknown-attribute tags stay structural (the
            // tag itself never shows either way).
            builder.structural(at..close + 1);
        } else {
            // Inline tag, with or without attributes
            // (<b class=…>): opens a styled pair.
            builder.open(at..close + 1, &format!("</{name}>"), false);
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
        if empty_pair && !builder.typing {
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
        // `**word*` is a bold pair half typed, not italic.
        if builder.typing && marker.len() == 1 && source[..at].ends_with(marker) {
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
        // Enter in the empty block makes a second empty line
        // inside it (body "\n"); it used to be eaten outright.
        let out = edit("```rust\n```", "\n");
        assert_eq!(out.source, "```rust\n\n\n```");
        assert_eq!(out.display, "\n");
        // Leading spaces are body text (mindmap indent): typing
        // them into an empty block must not reset the block.
        assert_eq!(edit("```mindmap\n```", " ").source, "```mindmap\n \n```");
        assert_eq!(
            edit("```mindmap\n```", "  分支").source,
            "```mindmap\n  分支\n```"
        );
        // Unclosed fence: first keystroke stays on line one, no
        // phantom trailing newline pushing the caret down.
        let out = edit("```rust", "x");
        assert_eq!(out.source, "```rust\nx");
        assert_eq!(out.display, "x");
        assert_eq!(out.display_caret, 1);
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

    /// Keystroke-level simulation of the preview focus editor:
    /// each key replaces the textarea value and the markup model
    /// answers with the new display/caret, exactly as
    /// `apply_block_edit` drives it (set_value only when the
    /// folded display differs). Assertions are on the document
    /// source that would be written back.
    struct Sim {
        markup: HiddenMarkup,
        display: String,
        caret: usize,
    }

    impl Sim {
        fn new(source: &str) -> Self {
            let markup = HiddenMarkup::parse(source);
            let display = markup.display().to_owned();
            let caret = display.len();
            Self {
                markup,
                display,
                caret,
            }
        }
        fn apply(&mut self, next: String, caret: usize) {
            let out = self.markup.apply_display_edit(&next, caret);
            self.display = out.display;
            self.caret = out.display_caret;
        }
        fn type_text(&mut self, text: &str) {
            for ch in text.chars() {
                let mut next = self.display.clone();
                next.insert(self.caret, ch);
                let caret = self.caret + ch.len_utf8();
                self.apply(next, caret);
            }
        }
        fn enter(&mut self) {
            self.type_text("\n");
        }
        fn backspace(&mut self) {
            if self.caret == 0 {
                return;
            }
            let prev = self.display[..self.caret]
                .char_indices()
                .next_back()
                .map(|(at, _)| at)
                .unwrap_or(0);
            let mut next = self.display.clone();
            next.replace_range(prev..self.caret, "");
            self.apply(next, prev);
        }
        fn source(&self) -> &str {
            self.markup.source()
        }
    }

    #[test]
    fn typing_basics_enter_caret_and_paste_audit() {
        // Mid-text Enter splits into two paragraphs (blank
        // line), never a soft break that renders as a space.
        let mut sim = Sim::new("甲乙丙");
        sim.caret = "甲".len();
        sim.enter();
        assert_eq!(sim.source(), "甲\n\n乙丙");
        assert_eq!(sim.display, "甲\n\n乙丙");
        assert_eq!(sim.caret, "甲\n\n".len());
        sim.type_text("丁");
        assert_eq!(sim.source(), "甲\n\n丁乙丙");

        // Continuous Enter: caret keeps moving down, each
        // Enter adds a paragraph break, typing lands below.
        let mut sim = Sim::new("第一行");
        let mut last_caret = sim.caret;
        for _ in 0..3 {
            sim.enter();
            assert!(sim.caret > last_caret, "caret stuck at {}", sim.caret);
            last_caret = sim.caret;
        }
        sim.type_text("新段");
        assert!(sim.source().ends_with("新段"), "{}", sim.source());
        assert!(sim.source().starts_with("第一行\n\n"), "{}", sim.source());

        // Enter in an empty paragraph moves the caret down,
        // repeatedly, and typing lands on the fresh line.
        let mut sim = Sim::new("");
        sim.enter();
        assert_eq!(sim.display, "\n");
        assert_eq!(sim.caret, 1);
        sim.enter();
        assert_eq!(sim.caret, 2);
        sim.type_text("下");
        assert!(sim.source().ends_with("下"), "{}", sim.source());

        // Empty document typing + Enter.
        let mut sim = Sim::new("");
        sim.type_text("你好");
        sim.enter();
        sim.type_text("世界");
        assert_eq!(sim.source(), "你好\n\n世界");

        // Heading Enter -> new paragraph; list/quote/callout
        // Enter repeats structure; table Enter -> <br>.
        let mut sim = Sim::new("## 标题");
        sim.enter();
        sim.type_text("正文");
        assert_eq!(sim.source(), "## 标题\n\n正文");
        let mut sim = Sim::new("- 苹果");
        sim.enter();
        assert_eq!(sim.display, "• 苹果\n• ");
        assert_eq!(sim.caret, sim.display.len());
        sim.type_text("香蕉");
        assert_eq!(sim.source(), "- 苹果\n- 香蕉");
        let mut sim = Sim::new("> [!summary]\n> 内容");
        sim.enter();
        sim.type_text("第二行");
        assert_eq!(sim.source(), "> [!summary]\n> 内容\n> 第二行");

        // Selection replacement: select 乙丙, type 丁.
        let mut sim = Sim::new("甲乙丙");
        let mut next = sim.display.clone();
        next.replace_range("甲".len().., "丁");
        sim.apply(next, "甲丁".len());
        assert_eq!(sim.source(), "甲丁");
        assert_eq!(sim.caret, "甲丁".len());

        // Paste multi-line into a paragraph: lines become
        // paragraphs, caret after the paste.
        let mut sim = Sim::new("前");
        let next = format!("{}粘贴一\n粘贴二\n粘贴三", sim.display);
        let caret = next.len();
        sim.apply(next, caret);
        assert_eq!(sim.source(), "前粘贴一\n\n粘贴二\n\n粘贴三");

        // Backspace/Delete around a paragraph break rejoins.
        let mut sim = Sim::new("甲\n\n乙");
        sim.caret = "甲\n\n".len();
        sim.backspace();
        sim.backspace();
        assert_eq!(sim.source(), "甲乙");
    }

    #[test]
    fn keystroke_sequence_mindmap_indent_and_chinese() {
        // Insert mindmap (empty) -> type centre -> Enter ->
        // indented branch (spaces first!) -> Enter -> sub-item.
        let mut sim = Sim::new("```mindmap\n```");
        sim.type_text("中心主题");
        sim.enter();
        sim.type_text("  分支一");
        sim.enter();
        sim.type_text("    子项");
        assert_eq!(
            sim.source(),
            "```mindmap\n中心主题\n  分支一\n    子项\n```"
        );
        assert_eq!(sim.display, "中心主题\n  分支一\n    子项");
        // Backspace the sub-item away, then the indent, then
        // the newline: structure survives every step.
        for _ in 0..6 {
            sim.backspace();
        }
        // Sub-item + indent gone; the empty last line remains.
        assert_eq!(sim.display, "中心主题\n  分支一\n");
        assert_eq!(sim.source(), "```mindmap\n中心主题\n  分支一\n\n```");
        // One more backspace eats the newline itself.
        sim.backspace();
        assert_eq!(sim.source(), "```mindmap\n中心主题\n  分支一\n```");
    }

    #[test]
    fn keystroke_sequence_code_enter_backspace_delete_all_retype() {
        let mut sim = Sim::new("```python\n```");
        sim.enter();
        assert_eq!(sim.display, "\n");
        sim.type_text("print('中文')");
        assert_eq!(sim.source(), "```python\n\nprint('中文')\n```");
        // Delete everything: empty fenced block remains, then
        // typing again lands inside it.
        while !sim.display.is_empty() {
            sim.backspace();
        }
        assert_eq!(sim.source(), "```python\n```");
        sim.type_text("x = 1");
        assert_eq!(sim.source(), "```python\nx = 1\n```");
    }

    #[test]
    fn keystroke_sequence_score_and_flowchart_bodies() {
        let mut sim = Sim::new("```abc\nX:1\nK:C\n```");
        sim.enter();
        sim.type_text("C C G G |");
        assert_eq!(sim.source(), "```abc\nX:1\nK:C\nC C G G |\n```");
        let mut sim = Sim::new("```mermaid\nflowchart TD\n```");
        sim.enter();
        sim.type_text("    A[开始] --> B[结束]");
        assert_eq!(
            sim.source(),
            "```mermaid\nflowchart TD\n    A[开始] --> B[结束]\n```"
        );
        // Math block: Enter in an empty $$ block keeps the block.
        let mut sim = Sim::new("$$\n\n$$");
        sim.enter();
        sim.type_text("x^2");
        assert!(sim.source().starts_with("$$"), "{}", sim.source());
        assert!(sim.source().contains("x^2"), "{}", sim.source());
    }

    #[test]
    fn fence_trailing_blank_lines_never_auto_left() {
        // Typing sequence: empty C block, four lines, Enter at
        // the end, then leave. Written-back source has no empty
        // last line; Enter-then-type keeps the new line.
        let mut sim = Sim::new("```c\n```");
        sim.type_text("#include <stdio.h>");
        sim.enter();
        sim.type_text("int num=1;");
        sim.enter();
        sim.type_text("int b=2;");
        sim.enter();
        sim.type_text("printf(\"num+b\");");
        assert_eq!(
            sim.display,
            "#include <stdio.h>\nint num=1;\nint b=2;\nprintf(\"num+b\");"
        );
        sim.enter();
        // The fresh line is the user's Enter: typing lands on it.
        sim.type_text("pri");
        assert!(sim.display.ends_with("\npri"), "{}", sim.display);
        assert_eq!(
            strip_fence_trailing_blank_lines(sim.source()),
            "```c\n#include <stdio.h>\nint num=1;\nint b=2;\nprintf(\"num+b\");\npri\n```"
        );
        // Enter then leave: no auto empty last line remains.
        sim.enter();
        assert_eq!(
            strip_fence_trailing_blank_lines(sim.source()),
            "```c\n#include <stdio.h>\nint num=1;\nint b=2;\nprintf(\"num+b\");\npri\n```"
        );
        // All block kinds share the rule; middle blanks stay.
        for (src, want) in [
            (
                "```mermaid\nflowchart TD\n\n\n```",
                "```mermaid\nflowchart TD\n```",
            ),
            (
                "```mindmap\n中心\n\n  分支\n\n```",
                "```mindmap\n中心\n\n  分支\n```",
            ),
            ("```abc\nX:1\nK:C\n\n```", "```abc\nX:1\nK:C\n```"),
            ("```tab\ne|---0---|\n\n```", "```tab\ne|---0---|\n```"),
            ("```gongche\n上 尺\n\n```", "```gongche\n上 尺\n```"),
            (
                "```graphviz\ndigraph { a -> b }\n\n```",
                "```graphviz\ndigraph { a -> b }\n```",
            ),
            ("$$\nx^2\n\n$$", "$$\nx^2\n$$"),
            (
                "```rust\nlet x = 1;\n```\n说明",
                "```rust\nlet x = 1;\n```\n说明",
            ),
            ("普通段落\n\n", "普通段落\n\n"),
        ] {
            assert_eq!(strip_fence_trailing_blank_lines(src), want, "{src}");
        }
    }

    #[test]
    fn structural_and_empty_fence_detection() {
        for source in [
            "```rust\nlet x = 1;\n```",
            "```mindmap\n中心\n```",
            "```abc\nC D\n```",
            "$$\nx^2\n$$",
            "## 标题",
            "- 列表",
            "> 引用",
            "1. 有序",
            "| a |\n| --- |\n| 甲 |",
            "---",
        ] {
            assert!(is_structural_block(source), "{source}");
        }
        assert!(!is_structural_block("普通段落文字"));
        assert!(!is_structural_block(""));
        assert!(is_empty_fenced_block("```rust\n```"));
        assert!(is_empty_fenced_block("```mindmap\n\n```"));
        assert!(is_empty_fenced_block("$$\n\n$$"));
        assert!(!is_empty_fenced_block("```rust\nlet x = 1;\n```"));
        assert!(!is_empty_fenced_block("普通段落"));
    }

    #[test]
    fn backspace_below_every_block_kind_reenters_or_deletes() {
        // Empty line under any structural block: Backspace
        // re-enters it (never dead); under a plain paragraph
        // it merges; first block does nothing.
        for prev in [
            "```c\nint a;\n```",
            "> [!summary]\n> 内容",
            "```mermaid\ngraph TD; A-->B\n```",
            "```mindmap\n中心\n```",
            "```abc\nC D E\n```",
            "| a |\n| --- |\n| 甲 |",
            "$$\nx^2\n$$",
            "## 标题",
            "- 列表项",
        ] {
            assert_eq!(
                backspace_at_start(true, !is_structural_block(prev)),
                BackspaceAtStart::EnterPrevious,
                "{prev}"
            );
        }
        assert_eq!(backspace_at_start(true, true), BackspaceAtStart::Merge);
        assert_eq!(backspace_at_start(false, true), BackspaceAtStart::Nothing);
        // Emptied blocks delete whole on Backspace at start.
        for empty in [
            "```rust\n```",
            "> [!summary]\n> ",
            "> [!note]",
            "$$\n$$",
            "---",
            "## ",
        ] {
            assert!(is_empty_structural_block(empty), "{empty}");
        }
        for full in ["> [!summary]\n> 有字", "```rust\nlet x;\n```", "## 标题"] {
            assert!(!is_empty_structural_block(full), "{full}");
        }
        // Callout editing display: card title, no raw id/syntax.
        let markup = HiddenMarkup::parse("> [!summary]\n> 正文");
        assert!(markup.display().contains("总结"), "{}", markup.display());
        assert!(
            !markup.display().contains("summary"),
            "{}",
            markup.display()
        );
        assert!(!markup.display().contains("[!"), "{}", markup.display());
        assert!(!markup.display().contains('│'), "{}", markup.display());
        assert_eq!(markup.display(), "● 总结\n正文");
        // Plain quote keeps its bar.
        assert_eq!(display("> 引用"), "│ 引用");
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

    #[test]
    fn click_display_hides_entities_and_image_width() {
        assert_eq!(display("鱼 &amp; 熊掌 &lt;3 &#65;"), "鱼 & 熊掌 <3 A");
        assert_eq!(display("![图|50%](a.png)"), "图");
        assert_eq!(display("<b class=\"x\">粗</b>"), "粗");
        // Untouched rebuild stays byte-identical.
        for source in ["鱼 &amp; 熊掌", "![图|50%](a.png)", "<b class=\"x\">粗</b>"] {
            let markup = HiddenMarkup::parse(source);
            assert_eq!(edit(source, markup.display()).source, source);
        }
    }

    #[test]
    fn styled_spans_cover_math_link_image_wiki() {
        let markup = HiddenMarkup::parse("$x^2$ [链](https://a.b) ![图](a.png) [[笔记]] **粗**");
        let spans = markup.styled_spans();
        assert!(spans.iter().any(|(_, s)| s.math));
        assert!(spans.iter().any(|(_, s)| s.link));
        assert!(spans.iter().any(|(_, s)| s.bold));
        // Image alt is not painted as a link.
        let display = markup.display().to_owned();
        let alt_at = display.find('图').unwrap();
        assert!(
            !spans
                .iter()
                .any(|(range, s)| s.link && range.contains(&alt_at))
        );
    }

    /// Types `keys` one at a time, as the block editor does.
    fn typed(keys: &str) -> DisplayEdit {
        let mut markup = HiddenMarkup::parse("");
        let (mut shown, mut caret) = (String::new(), 0);
        let mut last = None;
        for key in keys.chars() {
            let mut next = shown.clone();
            next.insert(caret, key);
            let out = markup.apply_display_edit(&next, caret + key.len_utf8());
            shown = out.display.clone();
            caret = out.display_caret;
            last = Some(out);
        }
        last.expect("keys")
    }

    #[test]
    fn markers_wait_until_they_are_complete() {
        for half in [
            "#", "##", "-", "*", ">", "**", "**粗", "**粗*", "``", "```", "```rust", "$$", "[]()",
        ] {
            assert_eq!(typed(half).display, half, "typed: {half}");
        }
    }

    #[test]
    fn typing_markdown_key_by_key() {
        for (keys, source, shown) in [
            ("# 标题", "# 标题", "标题"),
            ("## 二级", "## 二级", "二级"),
            ("- 项\n二", "- 项\n- 二", "• 项\n• 二"),
            ("> 引", "> 引", "│ 引"),
            ("**粗**", "**粗**", "粗"),
            ("*斜*", "*斜*", "斜"),
            ("```rust\nx", "```rust\nx\n```", "x"),
            ("$$\nx", "$$\nx\n$$", "x"),
        ] {
            let out = typed(keys);
            assert_eq!(out.source, source, "keys: {keys:?}");
            assert_eq!(out.display, shown, "keys: {keys:?}");
        }
    }

    #[test]
    fn typing_after_closing_marker_leaves_the_style() {
        assert_eq!(typed("**粗**后面").source, "**粗**后面");
        assert_eq!(typed("`码` x").source, "`码` x");
        assert_eq!(typed("a ~~删~~b").source, "a ~~删~~b");
    }

    #[test]
    fn half_typed_fence_is_stored_closed() {
        assert_eq!(close_typed_fence("```"), "```\n```");
        assert_eq!(close_typed_fence("a\n\n```rust"), "a\n\n```rust\n```");
        assert_eq!(close_typed_fence("$$"), "$$\n$$");
        assert_eq!(close_typed_fence("```\ncode\n```"), "```\ncode\n```");
        assert_eq!(close_typed_fence("```\na\n\n```"), "```\na\n\n```");
        assert_eq!(close_typed_fence("正文"), "正文");
    }

    #[test]
    fn backspace_at_start_removes_block_format() {
        for (source, plain) in [
            ("## 标题", "标题"),
            ("> 引用", "引用"),
            ("- 项", "项"),
            ("- [x] 办", "办"),
            ("1. 一", "一"),
            ("- a\n- b", "a\n\n- b"),
        ] {
            assert_eq!(strip_block_prefix(source).as_deref(), Some(plain));
        }
        assert_eq!(strip_block_prefix("正文"), None);
        assert_eq!(strip_block_prefix("```\nx\n```"), None);
        assert_eq!(strip_block_prefix("> [!note]\n> x"), None);
    }
}
