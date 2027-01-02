//! Knowledge tools pure logic: mind-map tree from headings, wiki
//! links (`[[笔记名]]`) parsing / completion / resolution /
//! backlinks, link-graph layout, in-app clipboard history model,
//! speech text preparation. No GPUI, no files: everything here is
//! testable headlessly.

// ----------------------------------------------------------------
// Mind map
// ----------------------------------------------------------------

/// One mind-map node. Node 0 is the document root; the rest are
/// headings in document order.
#[derive(Clone, Debug, PartialEq)]
pub struct MindNode {
    pub title: String,
    /// Heading level 1..=6; 0 for the root.
    pub level: u8,
    /// Byte offset of the heading line (jump target); `None` for root.
    pub offset: Option<usize>,
    pub parent: Option<usize>,
    pub depth: usize,
    /// Laid-out centre in world coordinates (x grows right by depth,
    /// y spreads leaves evenly, parents centre on their children).
    pub x: f32,
    pub y: f32,
}

/// Headings beyond this are dropped from the map (the outline panel
/// still lists them all); a map with thousands of nodes is unreadable
/// and slow to paint.
pub const MIND_MAP_MAX_NODES: usize = 500;

/// Builds the mind-map tree from `(level, title, byte offset)`
/// headings. A heading's parent is the nearest previous heading of a
/// smaller level, or the root — skipped levels (H1 then H3) nest
/// directly, matching how the outline reads.
pub fn mind_map(root_title: &str, headings: &[(u8, String, usize)]) -> Vec<MindNode> {
    let mut nodes = vec![MindNode {
        title: root_title.to_owned(),
        level: 0,
        offset: None,
        parent: None,
        depth: 0,
        x: 0.,
        y: 0.,
    }];
    // Stack of (level, node index) for the current ancestor chain.
    let mut stack: Vec<(u8, usize)> = vec![(0, 0)];
    for (level, title, offset) in headings.iter().take(MIND_MAP_MAX_NODES - 1) {
        let level = (*level).clamp(1, 6);
        while stack.last().is_some_and(|(held, _)| *held >= level) {
            stack.pop();
        }
        let parent = stack.last().map(|(_, index)| *index).unwrap_or(0);
        let depth = nodes[parent].depth + 1;
        nodes.push(MindNode {
            title: title.clone(),
            level,
            offset: Some(*offset),
            parent: Some(parent),
            depth,
            x: 0.,
            y: 0.,
        });
        stack.push((level, nodes.len() - 1));
    }
    layout_mind_map(&mut nodes);
    nodes
}

fn layout_mind_map(nodes: &mut [MindNode]) {
    const DX: f32 = 240.;
    const DY: f32 = 56.;
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            children[parent].push(index);
        }
    }
    // Post-order: leaves take sequential rows, parents centre.
    fn place(
        index: usize,
        children: &[Vec<usize>],
        nodes: &mut [MindNode],
        next_row: &mut f32,
    ) -> f32 {
        nodes[index].x = nodes[index].depth as f32 * DX;
        if children[index].is_empty() {
            let y = *next_row * DY;
            *next_row += 1.;
            nodes[index].y = y;
            return y;
        }
        let mut first = f32::MAX;
        let mut last = f32::MIN;
        for child in children[index].clone() {
            let y = place(child, children, nodes, next_row);
            first = first.min(y);
            last = last.max(y);
        }
        let y = (first + last) / 2.;
        nodes[index].y = y;
        y
    }
    let mut row = 0f32;
    if !nodes.is_empty() {
        place(0, &children, nodes, &mut row);
    }
}

// ----------------------------------------------------------------
// Wiki links
// ----------------------------------------------------------------

/// One `[[target]]` / `[[target|alias]]` / `[[target#heading]]`
/// occurrence. `start..end` covers the whole `[[...]]` in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WikiLink {
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
    pub start: usize,
    pub end: usize,
}

impl WikiLink {
    /// What the reader sees: alias, else target (+ heading).
    pub fn display(&self) -> String {
        if let Some(alias) = &self.alias {
            return alias.clone();
        }
        match &self.heading {
            Some(heading) => format!("{}#{}", self.target, heading),
            None => self.target.clone(),
        }
    }
}

/// Parses wiki links, skipping fenced code blocks and inline code
/// spans. Embeds (`![[...]]`) are not links and are skipped.
pub fn parse_wiki_links(text: &str) -> Vec<WikiLink> {
    let mut out = Vec::new();
    let mut fence: Option<char> = None;
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let fence_char = if trimmed.starts_with("```") {
            Some('`')
        } else if trimmed.starts_with("~~~") {
            Some('~')
        } else {
            None
        };
        if let Some(ch) = fence_char {
            match fence {
                None => fence = Some(ch),
                Some(open) if open == ch => fence = None,
                _ => {}
            }
            offset += line.len();
            continue;
        }
        if fence.is_none() {
            parse_wiki_links_in_line(line, offset, &mut out);
        }
        offset += line.len();
    }
    out
}

fn parse_wiki_links_in_line(line: &str, base: usize, out: &mut Vec<WikiLink>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_code = false;
    while i + 1 < bytes.len() {
        if bytes[i] == b'`' {
            // Toggle inline code on a lone backtick (a run of
            // backticks is left alone; good enough for link scans).
            if bytes.get(i + 1) != Some(&b'`') {
                in_code = !in_code;
            }
            i += 1;
            continue;
        }
        if !in_code
            && bytes[i] == b'['
            && bytes[i + 1] == b'['
            && (i == 0 || (bytes[i - 1] != b'!' && bytes[i - 1] != b'\\'))
            && let Some(close) = line[i + 2..].find("]]")
        {
            let inner = &line[i + 2..i + 2 + close];
            if !inner.is_empty() && !inner.contains(['[', ']', '\n']) {
                let (before_alias, alias) = match inner.split_once('|') {
                    Some((before, alias)) => (before, Some(alias.trim().to_owned())),
                    None => (inner, None),
                };
                let (target, heading) = match before_alias.split_once('#') {
                    Some((target, heading)) => {
                        (target.trim().to_owned(), Some(heading.trim().to_owned()))
                    }
                    None => (before_alias.trim().to_owned(), None),
                };
                if !target.is_empty() {
                    out.push(WikiLink {
                        target,
                        heading: heading.filter(|h| !h.is_empty()),
                        alias: alias.filter(|a| !a.is_empty()),
                        start: base + i,
                        end: base + i + 2 + close + 2,
                    });
                    i += 2 + close + 2;
                    continue;
                }
            }
        }
        i += 1;
    }
}

/// Normalises a note name for matching: trims, drops a known
/// document extension, unifies path separators, lowercases.
pub fn normalize_note_name(name: &str) -> String {
    let mut name = name.trim().replace('\\', "/");
    for ext in [".md", ".markdown", ".van", ".txt", ".text"] {
        if name.to_lowercase().ends_with(ext) {
            name.truncate(name.len() - ext.len());
            break;
        }
    }
    name.trim_matches('/').to_lowercase()
}

/// Resolves a link target against known notes given as
/// `(display stem, relative path)` pairs. Matches a full relative
/// path first (`文件夹/笔记`), then a unique stem; ambiguous stems
/// resolve to the shortest path (then lexicographically first) so
/// the result is deterministic. Returns the index into `notes`.
pub fn resolve_wiki_target(target: &str, notes: &[(String, String)]) -> Option<usize> {
    let wanted = normalize_note_name(target);
    if wanted.is_empty() {
        return None;
    }
    // Full relative-path match wins over stem matches.
    if let Some(index) = notes
        .iter()
        .position(|(_, path)| normalize_note_name(path) == wanted)
    {
        return Some(index);
    }
    let stem = wanted.rsplit('/').next().unwrap_or(&wanted);
    let mut best: Option<usize> = None;
    for (index, (name, path)) in notes.iter().enumerate() {
        if normalize_note_name(name) == stem {
            let better = match best {
                None => true,
                Some(held) => {
                    let held_path = &notes[held].1;
                    (path.len(), path) < (held_path.len(), held_path)
                }
            };
            if better {
                best = Some(index);
            }
        }
    }
    best
}

/// The unclosed `[[query` immediately before `cursor`, if any:
/// returns `(byte offset of "[[", query)`. Used for completion
/// while typing; a closed link or a newline ends the context.
pub fn wiki_completion_context(text: &str, cursor: usize) -> Option<(usize, String)> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    let open = before.rfind("[[")?;
    if open > 0 && before.as_bytes()[open - 1] == b'!' {
        return None;
    }
    let query = &before[open + 2..];
    if query.contains(['[', ']', '\n', '|', '#']) {
        return None;
    }
    Some((open, query.to_owned()))
}

/// Completion candidates for a typed query, fuzzy: prefix
/// matches first, then substring, then subsequence / pinyin
/// initials (typing `bj` finds 笔记）; each alphabetical, capped.
pub fn wiki_candidates(query: &str, names: &[String], cap: usize) -> Vec<String> {
    let wanted = normalize_note_name(query);
    let mut prefix: Vec<&String> = Vec::new();
    let mut contains: Vec<&String> = Vec::new();
    let mut fuzzy: Vec<&String> = Vec::new();
    for name in names {
        let normalized = normalize_note_name(name);
        if wanted.is_empty() || normalized.starts_with(&wanted) {
            prefix.push(name);
        } else if normalized.contains(&wanted) {
            contains.push(name);
        } else if is_subsequence(&wanted, &normalized)
            || crate::polish::search_matches_pinyin(query, name)
        {
            fuzzy.push(name);
        }
    }
    for list in [&mut prefix, &mut contains, &mut fuzzy] {
        list.sort();
        list.dedup();
    }
    let mut seen = std::collections::HashSet::new();
    prefix
        .into_iter()
        .chain(contains)
        .chain(fuzzy)
        .filter(|name| seen.insert(normalize_note_name(name)))
        .take(cap)
        .cloned()
        .collect()
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut chars = haystack.chars();
    needle.chars().all(|want| chars.any(|held| held == want))
}

/// Backlinks: indices of documents (given as `(stem, text)`) that
/// link to `target_stem`, with the first linking line as a snippet.
/// A document linking to itself is included (Obsidian does too).
pub fn backlinks(target_stem: &str, docs: &[(String, String)]) -> Vec<(usize, String)> {
    let wanted = normalize_note_name(target_stem);
    let mut out = Vec::new();
    for (index, (_, text)) in docs.iter().enumerate() {
        for link in parse_wiki_links(text) {
            let target = normalize_note_name(&link.target);
            let stem = target.rsplit('/').next().unwrap_or(&target);
            if target == wanted || stem == wanted {
                let line_start = text[..link.start].rfind('\n').map(|at| at + 1).unwrap_or(0);
                let line_end = text[link.end..]
                    .find('\n')
                    .map(|at| link.end + at)
                    .unwrap_or(text.len());
                let snippet: String = text[line_start..line_end].trim().chars().take(80).collect();
                out.push((index, snippet));
                break;
            }
        }
    }
    out
}

/// Rewrites wiki links as Markdown links with an `eirvan-wiki:`
/// scheme so the preview renderer draws them as links and the UI
/// can intercept clicks. Fenced code is left untouched.
pub fn wiki_links_to_markdown(text: &str) -> String {
    if !text.contains("[[") {
        return text.to_owned();
    }
    let links = parse_wiki_links(text);
    if links.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    for link in &links {
        out.push_str(&text[at..link.start]);
        let mut target = link.target.clone();
        if let Some(heading) = &link.heading {
            target.push('#');
            target.push_str(heading);
        }
        let label = link.display().replace(['[', ']'], "");
        out.push_str(&format!(
            "[{label}](eirvan-wiki:{})",
            percent_encode(&target)
        ));
        at = link.end;
    }
    out.push_str(&text[at..]);
    out
}

/// Percent-encodes everything except unreserved characters.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Inverse of [`percent_encode`]; malformed escapes pass through.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(value) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ----------------------------------------------------------------
// Link graph layout
// ----------------------------------------------------------------

/// Deterministic force layout for the link graph: nodes start on a
/// circle, then repulsion + edge springs + weak centring settle
/// them. Same input, same picture (no randomness), so the graph
/// does not jump between opens. Positions are world coordinates
/// centred on the origin.
pub fn graph_layout(node_count: usize, edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    if node_count == 0 {
        return Vec::new();
    }
    if node_count == 1 {
        return vec![(0., 0.)];
    }
    let radius = 90. + 26. * (node_count as f32).sqrt();
    let mut pos: Vec<(f32, f32)> = (0..node_count)
        .map(|i| {
            let angle = std::f32::consts::TAU * i as f32 / node_count as f32;
            (radius * angle.cos(), radius * angle.sin())
        })
        .collect();
    let ideal = 150f32;
    for step in 0..160 {
        let cooling = 1. - step as f32 / 200.;
        let mut force = vec![(0f32, 0f32); node_count];
        for i in 0..node_count {
            for j in (i + 1)..node_count {
                let dx = pos[i].0 - pos[j].0;
                let dy = pos[i].1 - pos[j].1;
                let dist_sq = (dx * dx + dy * dy).max(25.);
                let dist = dist_sq.sqrt();
                let repel = ideal * ideal / dist_sq;
                let (fx, fy) = (dx / dist * repel, dy / dist * repel);
                force[i].0 += fx;
                force[i].1 += fy;
                force[j].0 -= fx;
                force[j].1 -= fy;
            }
        }
        for &(a, b) in edges {
            if a >= node_count || b >= node_count || a == b {
                continue;
            }
            let dx = pos[b].0 - pos[a].0;
            let dy = pos[b].1 - pos[a].1;
            let dist = (dx * dx + dy * dy).sqrt().max(1.);
            let spring = (dist - ideal) / dist * 0.6;
            force[a].0 += dx * spring;
            force[a].1 += dy * spring;
            force[b].0 -= dx * spring;
            force[b].1 -= dy * spring;
        }
        for i in 0..node_count {
            // Weak gravity keeps disconnected notes in frame.
            force[i].0 -= pos[i].0 * 0.012;
            force[i].1 -= pos[i].1 * 0.012;
            let step_x = (force[i].0 * 0.08 * cooling).clamp(-24., 24.);
            let step_y = (force[i].1 * 0.08 * cooling).clamp(-24., 24.);
            pos[i].0 += step_x;
            pos[i].1 += step_y;
        }
    }
    pos
}

// ----------------------------------------------------------------
// Clipboard history (in-app, memory only)
// ----------------------------------------------------------------

/// History of text copied/cut inside the app. Memory only: nothing
/// here touches disk, and the UI says so. Newest first; copying the
/// same text again moves it to the front instead of duplicating.
#[derive(Clone, Debug, Default)]
pub struct ClipboardHistory {
    items: Vec<String>,
}

pub const CLIPBOARD_MAX_ITEMS: usize = 50;
/// Per-item cap in bytes (char-boundary truncated): history is for
/// snippets, not whole documents.
pub const CLIPBOARD_MAX_ITEM_BYTES: usize = 64 * 1024;

impl ClipboardHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let mut item = text.to_owned();
        if item.len() > CLIPBOARD_MAX_ITEM_BYTES {
            let mut cut = CLIPBOARD_MAX_ITEM_BYTES;
            while !item.is_char_boundary(cut) {
                cut -= 1;
            }
            item.truncate(cut);
        }
        self.items.retain(|held| held != &item);
        self.items.insert(0, item);
        self.items.truncate(CLIPBOARD_MAX_ITEMS);
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.items.len() {
            self.items.remove(index);
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

// ----------------------------------------------------------------
// Speech (text to read aloud)
// ----------------------------------------------------------------

/// Strips Markdown down to speakable text: fenced code and images
/// dropped, links/wiki-links keep their visible text, heading /
/// list / quote markers and emphasis removed, table pipes become
/// pauses. The result is what the system voice reads.
pub fn speech_text(markdown: &str) -> String {
    let mut out = String::new();
    let mut fence: Option<char> = None;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        let fence_char = if trimmed.starts_with("```") {
            Some('`')
        } else if trimmed.starts_with("~~~") {
            Some('~')
        } else {
            None
        };
        if let Some(ch) = fence_char {
            match fence {
                None => fence = Some(ch),
                Some(open) if open == ch => fence = None,
                _ => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let mut text = trimmed.to_owned();
        // Heading / quote / list markers.
        let hashes = text.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && text[hashes..].starts_with(' ') {
            text = text[hashes + 1..].to_owned();
        }
        while let Some(rest) = text.strip_prefix("> ") {
            text = rest.to_owned();
        }
        for marker in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ "] {
            if let Some(rest) = text.strip_prefix(marker) {
                text = rest.to_owned();
                break;
            }
        }
        if text.trim() == "---" || text.trim() == "***" {
            continue;
        }
        let text = strip_inline_markdown(&text);
        let text = text.trim();
        if !text.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text);
        }
    }
    out
}

fn strip_inline_markdown(text: &str) -> String {
    // Wiki links first (keep alias/target), then images dropped,
    // links keep label, code/emphasis markers removed.
    let mut text = text.to_owned();
    for link in parse_wiki_links(&text).into_iter().rev() {
        text.replace_range(link.start..link.end, &link.display());
    }
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // Image ![alt](src) -> dropped entirely.
        if chars[i] == '!'
            && chars.get(i + 1) == Some(&'[')
            && let Some(close) = find_char(&chars, i + 2, ']')
            && chars.get(close + 1) == Some(&'(')
            && let Some(end) = find_char(&chars, close + 2, ')')
        {
            i = end + 1;
            continue;
        }
        // Link [label](url) -> label.
        if chars[i] == '['
            && let Some(close) = find_char(&chars, i + 1, ']')
            && chars.get(close + 1) == Some(&'(')
            && let Some(end) = find_char(&chars, close + 2, ')')
        {
            out.extend(&chars[i + 1..close]);
            i = end + 1;
            continue;
        }
        match chars[i] {
            '*' | '_' | '`' | '~' => {}
            '|' => out.push('，'),
            '<' => {
                // Drop simple HTML tags.
                if let Some(end) = find_char(&chars, i + 1, '>') {
                    i = end + 1;
                    continue;
                }
                out.push(chars[i]);
            }
            ch => out.push(ch),
        }
        i += 1;
    }
    out
}

fn find_char(chars: &[char], from: usize, wanted: char) -> Option<usize> {
    (from..chars.len()).find(|&i| chars[i] == wanted)
}

/// Splits speakable text into sentence-ish chunks so a very long
/// read can be stopped between chunks and progress stays sane.
pub fn speech_chunks(text: &str, max_chars: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        let sentence_end = matches!(ch, '。' | '！' | '？' | '.' | '!' | '?' | '；' | ';' | '\n');
        if (sentence_end && current.chars().count() >= 40)
            || current.chars().count() >= max_chars.max(20)
        {
            let chunk = current.trim().to_owned();
            if !chunk.is_empty() {
                chunks.push(chunk);
            }
            current = String::new();
        }
    }
    let chunk = current.trim().to_owned();
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
    chunks
}

/// Maps a UI rate percent (50..=200, 100 = normal) to the Windows
/// SAPI `Rate` scale (-10..=10).
pub fn sapi_rate(percent: i32) -> i32 {
    ((percent.clamp(50, 200) - 100) as f32 / 10.).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mind_map_nests_and_centres() {
        let headings = vec![
            (1u8, "一".to_owned(), 0usize),
            (2, "一甲".to_owned(), 10),
            (2, "一乙".to_owned(), 20),
            (1, "二".to_owned(), 30),
            (3, "二深".to_owned(), 40),
        ];
        let nodes = mind_map("文档", &headings);
        assert_eq!(nodes.len(), 6);
        assert_eq!(nodes[1].parent, Some(0));
        assert_eq!(nodes[2].parent, Some(1));
        assert_eq!(nodes[4].parent, Some(0));
        // Skipped level H1 -> H3 nests directly under the H1.
        assert_eq!(nodes[5].parent, Some(4));
        assert_eq!(nodes[5].depth, 2);
        // Parent centres on children; x grows with depth.
        assert!((nodes[1].y - (nodes[2].y + nodes[3].y) / 2.).abs() < 0.01);
        assert!(nodes[2].x > nodes[1].x && nodes[1].x > nodes[0].x);
        // No headings: root alone.
        assert_eq!(mind_map("空", &[]).len(), 1);
    }

    #[test]
    fn wiki_links_parse_skip_code_and_embeds() {
        let text = "见 [[笔记甲]] 与 [[文件夹/笔记乙|乙的别名]]、[[笔记甲#小节]]。\n\
                    `[[代码里]]` 不算，![[图片.png]] 是嵌入不算。\n\
                    ```\n[[围栏里]]\n```\n尾 [[笔记丙]]";
        let links = parse_wiki_links(text);
        let targets: Vec<&str> = links.iter().map(|l| l.target.as_str()).collect();
        assert_eq!(targets, ["笔记甲", "文件夹/笔记乙", "笔记甲", "笔记丙"]);
        assert_eq!(links[1].alias.as_deref(), Some("乙的别名"));
        assert_eq!(links[2].heading.as_deref(), Some("小节"));
        assert_eq!(&text[links[0].start..links[0].end], "[[笔记甲]]");
    }

    #[test]
    fn wiki_resolve_and_candidates() {
        let notes = vec![
            ("笔记甲".to_owned(), "笔记甲.md".to_owned()),
            ("同名".to_owned(), "深/更深/同名.md".to_owned()),
            ("同名".to_owned(), "浅/同名.md".to_owned()),
        ];
        assert_eq!(resolve_wiki_target("笔记甲.md", &notes), Some(0));
        assert_eq!(resolve_wiki_target("浅/同名", &notes), Some(2));
        // Ambiguous stem: shortest path wins deterministically.
        assert_eq!(resolve_wiki_target("同名", &notes), Some(2));
        assert_eq!(resolve_wiki_target("不存在", &notes), None);
        let names: Vec<String> = notes.iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(wiki_candidates("笔", &names, 8), ["笔记甲"]);
        // Fuzzy: subsequence and pinyin initials.
        let names = vec!["写作笔记".to_owned(), "读书摘抄".to_owned()];
        assert_eq!(wiki_candidates("写记", &names, 8), ["写作笔记"]);
        assert_eq!(wiki_candidates("xzbj", &names, 8), ["写作笔记"]);
        assert_eq!(wiki_candidates("", &names, 8).len(), 2); // deduped
    }

    #[test]
    fn wiki_completion_context_and_backlinks() {
        let text = "写到 [[笔记";
        let (open, query) = wiki_completion_context(text, text.len()).unwrap();
        assert_eq!(&text[open..open + 2], "[[");
        assert_eq!(query, "笔记");
        assert!(wiki_completion_context("[[笔记甲]] 后", 12).is_none());
        assert!(wiki_completion_context("普通文字", 6).is_none());

        let docs = vec![
            ("甲".to_owned(), "链到 [[乙]] 一下".to_owned()),
            ("乙".to_owned(), "没有链接".to_owned()),
            ("丙".to_owned(), "也链 [[文件夹/乙|别名]]".to_owned()),
        ];
        let found = backlinks("乙", &docs);
        assert_eq!(
            found.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            [0, 2]
        );
        assert!(found[0].1.contains("[[乙]]"));
    }

    #[test]
    fn wiki_markdown_rewrite_round_trips_target() {
        let out = wiki_links_to_markdown("见 [[文件夹/笔记乙|别名]] 与 [[甲#节]]");
        assert!(out.contains("[别名](eirvan-wiki:"));
        let encoded = out
            .split("eirvan-wiki:")
            .nth(1)
            .unwrap()
            .split(')')
            .next()
            .unwrap();
        assert_eq!(percent_decode(encoded), "文件夹/笔记乙");
        assert!(wiki_links_to_markdown("没有链接").contains("没有链接"));
    }

    #[test]
    fn graph_layout_is_deterministic_and_spread() {
        let edges = [(0, 1), (1, 2), (2, 0), (2, 3)];
        let first = graph_layout(6, &edges);
        let second = graph_layout(6, &edges);
        assert_eq!(first, second);
        for (x, y) in &first {
            assert!(x.is_finite() && y.is_finite());
        }
        // No two nodes sit on top of each other.
        for i in 0..first.len() {
            for j in (i + 1)..first.len() {
                let dx = first[i].0 - first[j].0;
                let dy = first[i].1 - first[j].1;
                assert!(dx * dx + dy * dy > 100., "{i} vs {j}");
            }
        }
        assert_eq!(graph_layout(0, &[]).len(), 0);
        assert_eq!(graph_layout(1, &[]), [(0., 0.)]);
    }

    #[test]
    fn clipboard_history_dedupes_caps_and_clears() {
        let mut history = ClipboardHistory::new();
        history.push("甲");
        history.push("乙");
        history.push("甲");
        assert_eq!(history.items(), ["甲", "乙"]);
        history.push("  ");
        assert_eq!(history.items().len(), 2);
        for i in 0..60 {
            history.push(&format!("条目{i}"));
        }
        assert_eq!(history.items().len(), CLIPBOARD_MAX_ITEMS);
        history.remove(0);
        assert_eq!(history.items().len(), CLIPBOARD_MAX_ITEMS - 1);
        history.clear();
        assert!(history.is_empty());
    }

    #[test]
    fn speech_text_strips_markdown() {
        let md = "# 标题\n正文 **加粗** 与 [链接](https://example.com) 和 [[笔记甲|别名]]。\n\
                  - 列表项\n```rust\nlet x = 1;\n```\n![图](a.png)\n| 甲 | 乙 |";
        let spoken = speech_text(md);
        assert!(spoken.contains("标题"));
        assert!(spoken.contains("加粗"));
        assert!(spoken.contains("链接"));
        assert!(spoken.contains("别名"));
        assert!(!spoken.contains("let x"));
        assert!(!spoken.contains("example.com"));
        assert!(!spoken.contains('#'));
        let chunks = speech_chunks(&"一句话。".repeat(60), 100);
        assert!(chunks.len() > 1);
        assert_eq!(sapi_rate(100), 0);
        assert_eq!(sapi_rate(200), 10);
        assert_eq!(sapi_rate(50), -5);
    }
}
