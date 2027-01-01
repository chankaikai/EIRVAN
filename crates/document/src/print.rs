//! Print layout preview （打印排版预览）: paginates Markdown into
//! paper pages the way a printed sheet would break — paper size,
//! orientation, margins, body font size and line height decide
//! how many lines fit, headings take extra room, and long lines
//! wrap by estimated character width (CJK counts double).
//!
//! This is a layout estimate for checking page breaks before
//! exporting/printing, not a typesetter: inline Markdown markers
//! are stripped, tables and code keep their lines, images become
//! a labelled placeholder line. The numbers are in millimetres
//! and points so the UI can draw a true-proportion sheet.

/// Paper sizes offered in the preview, (width, height) in mm,
/// portrait.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Paper {
    #[default]
    A4,
    A5,
    Letter,
}

impl Paper {
    pub const ALL: [Paper; 3] = [Paper::A4, Paper::A5, Paper::Letter];

    pub fn label(self) -> &'static str {
        match self {
            Paper::A4 => "A4",
            Paper::A5 => "A5",
            Paper::Letter => "Letter",
        }
    }

    pub fn size_mm(self, landscape: bool) -> (f32, f32) {
        let (w, h) = match self {
            Paper::A4 => (210., 297.),
            Paper::A5 => (148., 210.),
            Paper::Letter => (216., 279.),
        };
        if landscape { (h, w) } else { (w, h) }
    }
}

/// Margin presets (mm on every side).
pub const MARGIN_PRESETS_MM: [f32; 3] = [12., 20., 28.];

/// Body font sizes offered (pt).
pub const FONT_SIZES_PT: [f32; 5] = [10., 11., 12., 14., 16.];

/// One laid-out line on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintLine {
    pub text: String,
    /// 0 = body, 1..=6 = heading level, 7 = code, 8 = quote/list
    /// already carries its marker in `text`.
    pub kind: u8,
    /// Blank spacer line (paragraph gap).
    pub blank: bool,
}

impl PrintLine {
    /// Height of this line in body-line units: headings are
    /// taller, everything else is one line.
    fn units(&self, line_height: f32) -> f32 {
        match self.kind {
            1 => 2.2 * line_height,
            2 => 1.9 * line_height,
            3..=6 => 1.6 * line_height,
            _ if self.blank => 0.6,
            _ => line_height,
        }
    }
}

/// Layout inputs, all clamped by [`paginate`].
#[derive(Clone, Copy, Debug)]
pub struct PrintLayout {
    pub paper: Paper,
    pub landscape: bool,
    pub margin_mm: f32,
    pub font_pt: f32,
    /// Line height multiplier (1.1..=2.4, same range as editor).
    pub line_height: f32,
}

impl Default for PrintLayout {
    fn default() -> Self {
        Self {
            paper: Paper::A4,
            landscape: false,
            margin_mm: 20.,
            font_pt: 12.,
            line_height: 1.6,
        }
    }
}

impl PrintLayout {
    /// Printable area (width, height) in mm.
    pub fn content_mm(&self) -> (f32, f32) {
        let (w, h) = self.paper.size_mm(self.landscape);
        let margin = self.margin_mm.clamp(8., 40.);
        ((w - margin * 2.).max(40.), (h - margin * 2.).max(40.))
    }

    /// Estimated characters per body line: average glyph width is
    /// about half the font size for Latin and one em for CJK; the
    /// wrap uses per-character widths, this is the budget.
    pub fn line_budget(&self) -> f32 {
        let (width_mm, _) = self.content_mm();
        let font_mm = self.font_pt.clamp(8., 24.) * 25.4 / 72.;
        (width_mm / font_mm).max(8.)
    }

    /// Body-line units that fit one page.
    pub fn page_units(&self) -> f32 {
        let (_, height_mm) = self.content_mm();
        let font_mm = self.font_pt.clamp(8., 24.) * 25.4 / 72.;
        (height_mm / font_mm).max(4.)
    }
}

/// Display width of one character in em units: CJK and fullwidth
/// count 1, everything else about a half.
fn char_width(c: char) -> f32 {
    if ('\u{2e80}'..='\u{9fff}').contains(&c)
        || ('\u{f900}'..='\u{faff}').contains(&c)
        || ('\u{ff00}'..='\u{ffef}').contains(&c)
        || ('\u{3000}'..='\u{303f}').contains(&c)
    {
        1.
    } else {
        0.5
    }
}

/// Strips inline Markdown markers for print: emphasis, code
/// ticks, links keep their text, images become a placeholder.
fn strip_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '`' | '~' => {}
            '!' if chars.peek() == Some(&'[') => {
                chars.next();
                let mut alt = String::new();
                for inner in chars.by_ref() {
                    if inner == ']' {
                        break;
                    }
                    alt.push(inner);
                }
                // Skip the (url) part.
                if chars.peek() == Some(&'(') {
                    for inner in chars.by_ref() {
                        if inner == ')' {
                            break;
                        }
                    }
                }
                out.push_str(if alt.is_empty() {
                    "[图片]"
                } else {
                    "[图片："
                });
                if !alt.is_empty() {
                    out.push_str(&alt);
                    out.push(']');
                }
            }
            '[' => {
                let mut label = String::new();
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == ']' {
                        closed = true;
                        break;
                    }
                    label.push(inner);
                }
                if closed && chars.peek() == Some(&'(') {
                    for inner in chars.by_ref() {
                        if inner == ')' {
                            break;
                        }
                    }
                    out.push_str(&label);
                } else {
                    out.push('[');
                    out.push_str(&label);
                    if closed {
                        out.push(']');
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Wraps one logical line to the character budget, breaking on
/// width (CJK text has no spaces to break on). Continuation
/// lines of list items keep a hanging indent.
fn wrap_line(text: &str, budget: f32) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut width = 0.;
    for c in text.chars() {
        let w = char_width(c);
        if width + w > budget && !current.trim().is_empty() {
            lines.push(current.trim_end().to_owned());
            current = String::new();
            width = 0.;
            if c == ' ' {
                continue;
            }
        }
        current.push(c);
        width += w;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

/// Turns Markdown into logical print lines (before pagination):
/// front matter is skipped, headings/list/quote/code/table keep
/// their shape, blank lines become paragraph spacers (collapsed).
pub fn print_lines(markdown: &str, budget: f32) -> Vec<PrintLine> {
    let mut out: Vec<PrintLine> = Vec::new();
    let mut lines = markdown.lines().peekable();
    // YAML front matter (document properties) never prints.
    if lines.peek().is_some_and(|line| line.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let mut in_code = false;
    let mut last_blank = true;
    let push = |out: &mut Vec<PrintLine>, text: String, kind: u8, blank: bool| {
        out.push(PrintLine { text, kind, blank });
    };
    for raw in lines {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            for wrapped in wrap_line(line, budget) {
                push(&mut out, wrapped, 7, false);
            }
            last_blank = false;
            continue;
        }
        if trimmed.is_empty() {
            if !last_blank {
                push(&mut out, String::new(), 0, true);
                last_blank = true;
            }
            continue;
        }
        last_blank = false;
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            push(&mut out, "─".repeat(24), 0, false);
            continue;
        }
        let heading = trimmed.chars().take_while(|c| *c == '#').count().min(6);
        if heading > 0 && trimmed[heading..].starts_with(' ') {
            let text = strip_inline(trimmed[heading..].trim());
            for wrapped in wrap_line(&text, budget * 0.8) {
                push(&mut out, wrapped, heading as u8, false);
            }
            continue;
        }
        // Table separator rows do not print; cells join with │.
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            let cells: Vec<&str> = trimmed
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect();
            if cells
                .iter()
                .all(|cell| cell.chars().all(|c| matches!(c, '-' | ':' | ' ')))
            {
                continue;
            }
            let text = cells
                .iter()
                .map(|cell| strip_inline(cell))
                .collect::<Vec<_>>()
                .join(" │ ");
            for wrapped in wrap_line(&text, budget) {
                push(&mut out, wrapped, 0, false);
            }
            continue;
        }
        let (prefix, body) = if let Some(rest) = trimmed.strip_prefix("> ") {
            ("│ ", rest)
        } else if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            if let Some(task) = rest.strip_prefix("[ ] ") {
                ("☐ ", task)
            } else if let Some(task) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                ("☑ ", task)
            } else {
                ("• ", rest)
            }
        } else {
            ("", trimmed)
        };
        let text = format!("{prefix}{}", strip_inline(body));
        for (index, wrapped) in wrap_line(&text, budget).into_iter().enumerate() {
            let wrapped = if index > 0 && !prefix.is_empty() {
                format!("  {wrapped}")
            } else {
                wrapped
            };
            push(&mut out, wrapped, 0, false);
        }
    }
    while out.last().is_some_and(|line| line.blank) {
        out.pop();
    }
    out
}

/// Paginates Markdown under `layout`: pages of lines, each page
/// holding at most the layout's line-unit budget. A heading is
/// kept with the line after it when it would land at a page
/// bottom alone. Always at least one page.
pub fn paginate(markdown: &str, layout: &PrintLayout) -> Vec<Vec<PrintLine>> {
    let line_height = if layout.line_height.is_finite() {
        layout.line_height.clamp(1.1, 2.4)
    } else {
        1.6
    };
    let lines = print_lines(markdown, layout.line_budget());
    let budget = layout.page_units();
    let mut pages: Vec<Vec<PrintLine>> = Vec::new();
    let mut page: Vec<PrintLine> = Vec::new();
    let mut used = 0.;
    for (index, line) in lines.iter().enumerate() {
        let units = line.units(line_height);
        let heading_alone = (1..=6).contains(&line.kind)
            && lines.get(index + 1).is_some_and(|next| !next.blank)
            && used + units + lines[index + 1].units(line_height) > budget
            && !page.is_empty();
        if (!page.is_empty() && used + units > budget) || heading_alone {
            pages.push(std::mem::take(&mut page));
            used = 0.;
            if line.blank {
                continue;
            }
        }
        used += units;
        page.push(line.clone());
    }
    if !page.is_empty() || pages.is_empty() {
        pages.push(page);
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_sizes_and_orientation() {
        assert_eq!(Paper::A4.size_mm(false), (210., 297.));
        assert_eq!(Paper::A4.size_mm(true), (297., 210.));
        assert_eq!(Paper::Letter.label(), "Letter");
        let layout = PrintLayout::default();
        assert_eq!(layout.content_mm(), (170., 257.));
        assert!(layout.line_budget() > 30.);
        assert!(layout.page_units() > 30.);
    }

    #[test]
    fn markdown_becomes_print_lines() {
        let md = "---\ntitle: x\n---\n# 标题\n\n正文 **加粗** 和 [链接](https://a.b) 与 ![图](x.png)。\n\n- [ ] 待办\n- 列表项\n\n> 引用\n\n```\ncode line\n```\n\n| 甲 | 乙 |\n| --- | --- |\n| 1 | 2 |\n";
        let lines = print_lines(md, 60.);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(lines[0].kind, 1);
        assert_eq!(texts[0], "标题");
        assert!(texts.iter().any(|text| text.contains("正文 加粗 和 链接")));
        assert!(texts.iter().any(|text| text.contains("[图片：图]")));
        assert!(texts.iter().any(|text| text.starts_with("☐ 待办")));
        assert!(texts.iter().any(|text| text.starts_with("• 列表项")));
        assert!(texts.iter().any(|text| text.starts_with("│ 引用")));
        assert!(
            lines
                .iter()
                .any(|line| line.kind == 7 && line.text == "code line")
        );
        assert!(texts.iter().any(|text| text.contains("甲 │ 乙")));
        assert!(!texts.iter().any(|text| text.contains("title")));
    }

    #[test]
    fn long_lines_wrap_by_width() {
        let lines = print_lines(&"字".repeat(50), 20.);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text.chars().count(), 20);
        // Latin glyphs are half width: 40 fit the same budget.
        let lines = print_lines(&"a".repeat(50), 20.);
        assert_eq!(lines[0].text.chars().count(), 40);
    }

    #[test]
    fn pagination_respects_paper_and_font() {
        let md = (0..200)
            .map(|index| format!("第 {index} 段文字。\n"))
            .collect::<Vec<_>>()
            .join("\n");
        let a4 = paginate(&md, &PrintLayout::default());
        assert!(a4.len() > 1);
        // Bigger font or smaller paper means more pages.
        let big = paginate(
            &md,
            &PrintLayout {
                font_pt: 16.,
                ..Default::default()
            },
        );
        assert!(big.len() > a4.len());
        let a5 = paginate(
            &md,
            &PrintLayout {
                paper: Paper::A5,
                ..Default::default()
            },
        );
        assert!(a5.len() > a4.len());
        // Landscape A4 is shorter: more pages than portrait.
        let wide = paginate(
            &md,
            &PrintLayout {
                landscape: true,
                ..Default::default()
            },
        );
        assert!(wide.len() > a4.len());
        // Empty document is one blank page, never zero.
        assert_eq!(paginate("", &PrintLayout::default()).len(), 1);
    }
}
