//! Pure logic for the desk tools: optional resource packs
//! （离线词典/离线翻译）, draft box （草稿箱）, reading mode helpers,
//! font-size / line-height quick adjust （字号行距）, document
//! properties （文档属性， YAML front matter + statistics), batch
//! operations （批量操作） and quick phrases （快捷短语）. No files,
//! no UI: the editor feeds text/bytes in and renders what comes
//! back, so every rule is unit-testable headlessly.
//!
//! Resource packs are *optional downloads*: the app ships only the
//! catalog metadata below (name/size/hash/URL), never the pack
//! data, so an undownloaded pack costs zero bytes in the install.
//! Downloaded bytes must match the catalog size and blake3 hash
//! before they are written to disk or used for lookup.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Resource packs （资源包）
// ---------------------------------------------------------------------------

pub const PACK_SCHEMA: u32 = 1;
/// Hard cap for one downloaded pack (a dictionary is a few MB;
/// anything past this is not a pack we asked for).
pub const MAX_PACK_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CATALOG_BYTES: usize = 1024 * 1024;
pub const MAX_CATALOG_PACKS: usize = 100;

/// Online catalog mirrors (same hosts as the theme/plugin stores).
/// The catalog file itself lives in the repo at
/// `release/resource-packs.json`; pack data files live under
/// `release/packs/` and are fetched only on demand.
pub const PACK_CATALOG_URLS: [&str; 2] = [
    "https://gitee.com/lu-chen-0213/eirvan/raw/main/release/resource-packs.json",
    "https://raw.githubusercontent.com/chankaikai/EIRVAN/main/release/resource-packs.json",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackKind {
    Dictionary,
    Translation,
}

impl PackKind {
    pub fn id(self) -> &'static str {
        match self {
            PackKind::Dictionary => "dictionary",
            PackKind::Translation => "translation",
        }
    }
}

/// One catalog row: everything the settings page needs to show
/// size and verify a download *before* any byte is fetched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackCatalogEntry {
    pub id: String,
    pub kind: PackKind,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub version: String,
    pub size_bytes: u64,
    /// Hex blake3 of the pack file bytes.
    pub blake3: String,
    pub download_url: String,
    #[serde(default)]
    pub entry_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackCatalog {
    pub schema: u32,
    #[serde(default)]
    pub packs: Vec<PackCatalogEntry>,
}

/// One dictionary/translation row inside a downloaded pack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackEntry {
    pub source: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// The downloaded pack file itself (pure data, never code).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourcePack {
    pub schema: u32,
    pub id: String,
    pub kind: PackKind,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub entries: Vec<PackEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackError {
    TooLarge,
    BadCatalog,
    BadPack,
    SizeMismatch,
    HashMismatch,
    IdMismatch,
}

/// Built-in catalog metadata. The hash/size/entry-count must match
/// `release/packs/*.json` in the repo (a unit test guards this);
/// the pack data itself is *not* compiled into the app.
pub fn builtin_catalog() -> Vec<PackCatalogEntry> {
    vec![
        PackCatalogEntry {
            id: "dict-en-zh".to_owned(),
            kind: PackKind::Dictionary,
            name: "英汉词典（常用词）".to_owned(),
            description: "常用英文单词的中文释义与词性，选中英文单词即可查。".to_owned(),
            version: "1.0.0".to_owned(),
            size_bytes: BUILTIN_DICT_SIZE,
            blake3: BUILTIN_DICT_BLAKE3.to_owned(),
            download_url:
                "https://raw.githubusercontent.com/chankaikai/EIRVAN/main/release/packs/dict-en-zh.json"
                    .to_owned(),
            entry_count: BUILTIN_DICT_ENTRIES,
        },
        PackCatalogEntry {
            id: "translate-zh-en".to_owned(),
            kind: PackKind::Translation,
            name: "中英离线翻译（常用词句）".to_owned(),
            description: "常用中文词句与英文互译，选中一段文字离线翻译，不联网。".to_owned(),
            version: "1.0.0".to_owned(),
            size_bytes: BUILTIN_TRANSLATE_SIZE,
            blake3: BUILTIN_TRANSLATE_BLAKE3.to_owned(),
            download_url:
                "https://raw.githubusercontent.com/chankaikai/EIRVAN/main/release/packs/translate-zh-en.json"
                    .to_owned(),
            entry_count: BUILTIN_TRANSLATE_ENTRIES,
        },
    ]
}

// Filled from the generated pack files; guarded by
// `builtin_catalog_matches_repo_pack_files`.
const BUILTIN_DICT_SIZE: u64 = 39567;
const BUILTIN_DICT_ENTRIES: usize = 510;
const BUILTIN_DICT_BLAKE3: &str =
    "01c2ad3e0eeae78b5978a6cdfb3405c8d2e690e0aecc1050d07f9c0ddf1d3c5c";
const BUILTIN_TRANSLATE_SIZE: u64 = 36624;
const BUILTIN_TRANSLATE_ENTRIES: usize = 645;
const BUILTIN_TRANSLATE_BLAKE3: &str =
    "20519322bcd235172cc60587d103e9e2e5880a14c40d5e0f293868d508835471";

fn valid_pack_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn valid_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes * 2 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn download_url_ok(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://localhost")
        || url.starts_with("http://127.0.0.1")
}

/// Parses and validates an online catalog; anything malformed is
/// rejected whole so a bad mirror can never half-apply.
pub fn parse_pack_catalog(text: &str) -> Result<PackCatalog, PackError> {
    if text.len() > MAX_CATALOG_BYTES {
        return Err(PackError::TooLarge);
    }
    let catalog: PackCatalog = serde_json::from_str(text).map_err(|_| PackError::BadCatalog)?;
    if catalog.schema != PACK_SCHEMA || catalog.packs.len() > MAX_CATALOG_PACKS {
        return Err(PackError::BadCatalog);
    }
    let mut ids: Vec<&str> = Vec::new();
    for entry in &catalog.packs {
        if !valid_pack_id(&entry.id)
            || entry.name.trim().is_empty()
            || entry.version.trim().is_empty()
            || entry.size_bytes == 0
            || entry.size_bytes as usize > MAX_PACK_BYTES
            || !valid_hex(&entry.blake3, 32)
            || !download_url_ok(&entry.download_url)
            || ids.contains(&entry.id.as_str())
        {
            return Err(PackError::BadCatalog);
        }
        ids.push(&entry.id);
    }
    Ok(catalog)
}

/// Merges an online catalog over the built-in one (online wins per
/// id, new ids append) so pack updates arrive without an app update.
pub fn merge_catalog(
    builtin: Vec<PackCatalogEntry>,
    online: Vec<PackCatalogEntry>,
) -> Vec<PackCatalogEntry> {
    let mut merged = builtin;
    for entry in online {
        if let Some(slot) = merged.iter_mut().find(|held| held.id == entry.id) {
            *slot = entry;
        } else {
            merged.push(entry);
        }
    }
    merged
}

/// Parses pack bytes without catalog checks (installed packs are
/// re-read from disk; the caller decides how strict to be).
pub fn parse_pack(bytes: &[u8]) -> Result<ResourcePack, PackError> {
    if bytes.len() > MAX_PACK_BYTES {
        return Err(PackError::TooLarge);
    }
    let pack: ResourcePack = serde_json::from_slice(bytes).map_err(|_| PackError::BadPack)?;
    if pack.schema != PACK_SCHEMA || !valid_pack_id(&pack.id) || pack.entries.is_empty() {
        return Err(PackError::BadPack);
    }
    Ok(pack)
}

/// Full download gate: exact size, blake3 hash, parseable pack,
/// and the pack inside must be the pack the catalog promised.
/// Nothing is written to disk unless this returns `Ok`.
pub fn verify_pack_bytes(
    entry: &PackCatalogEntry,
    bytes: &[u8],
) -> Result<ResourcePack, PackError> {
    if bytes.len() > MAX_PACK_BYTES {
        return Err(PackError::TooLarge);
    }
    if entry.size_bytes != 0 && bytes.len() as u64 != entry.size_bytes {
        return Err(PackError::SizeMismatch);
    }
    if !entry.blake3.is_empty()
        && blake3::hash(bytes).to_hex().as_str() != entry.blake3.to_ascii_lowercase()
    {
        return Err(PackError::HashMismatch);
    }
    let pack = parse_pack(bytes)?;
    if pack.id != entry.id || pack.kind != entry.kind {
        return Err(PackError::IdMismatch);
    }
    Ok(pack)
}

/// Whether installed bytes still match the catalog (settings
/// 「校验」button and the 已下载/需更新 status share this).
pub fn pack_bytes_match(entry: &PackCatalogEntry, bytes: &[u8]) -> bool {
    verify_pack_bytes(entry, bytes).is_ok()
}

/// Gitee mirror of a GitHub-raw pack URL, tried when the primary
/// download fails (same dual-source rule as updates/stores).
pub fn mirror_download_url(url: &str) -> Option<String> {
    url.strip_prefix("https://raw.githubusercontent.com/chankaikai/EIRVAN/")
        .map(|rest| format!("https://gitee.com/lu-chen-0213/eirvan/raw/{rest}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookupHit {
    pub source: String,
    pub target: String,
    pub note: String,
    pub pack_name: String,
    /// Exact source/target match (ranked first, shown bold).
    pub exact: bool,
}

fn edit_distance_at_most_one(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    if a.len() == b.len() {
        return a.iter().zip(&b).filter(|(x, y)| x != y).count() <= 1;
    }
    let (short, long) = if a.len() < b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    let mut skipped = false;
    let mut j = 0;
    for ch in short {
        if j < long.len() && long[j] == *ch {
            j += 1;
        } else if !skipped {
            skipped = true;
            j += 1;
            if j >= long.len() || long[j] != *ch {
                return false;
            }
            j += 1;
        } else {
            return false;
        }
    }
    true
}

/// Dictionary lookup over the *installed* packs only: exact word,
/// then prefix, then meaning-contains (Chinese query finds the
/// English word), then one-typo neighbours. Case-insensitive.
pub fn lookup_word(packs: &[ResourcePack], query: &str, limit: usize) -> Vec<LookupHit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut ranked: Vec<(u8, usize, LookupHit)> = Vec::new();
    let mut order = 0usize;
    for pack in packs {
        for entry in &pack.entries {
            order += 1;
            let source = entry.source.to_lowercase();
            let rank = if source == query || entry.target == query {
                0
            } else if source.starts_with(&query) {
                1
            } else if entry.target.contains(&query) || source.contains(&query) {
                2
            } else if query.chars().count() >= 4 && edit_distance_at_most_one(&source, &query) {
                3
            } else {
                continue;
            };
            ranked.push((
                rank,
                order,
                LookupHit {
                    source: entry.source.clone(),
                    target: entry.target.clone(),
                    note: entry.note.clone(),
                    pack_name: pack.name.clone(),
                    exact: rank == 0,
                },
            ));
        }
    }
    ranked.sort_by_key(|(rank, order, _)| (*rank, *order));
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, _, hit)| hit)
        .collect()
}

/// Selection-popup translation (WPS-style card): only for a
/// short selection the installed packs actually know. A single
/// word prefers the dictionary entry (with its note, e.g. part
/// of speech); a phrase goes through offline translation.
/// `None` = do not pop (nothing installed, too long, or unknown
/// — the card must never echo the selection as a fake result).
pub fn popup_translation(packs: &[ResourcePack], selection: &str) -> Option<(String, String)> {
    let text = selection.trim();
    if packs.is_empty() || text.is_empty() || text.chars().count() > 120 {
        return None;
    }
    if !text.contains(char::is_whitespace)
        && text.chars().count() <= 32
        && let Some(hit) = lookup_word(packs, text, 1).into_iter().next()
        && hit.exact
    {
        let shown = if hit.source.eq_ignore_ascii_case(text) {
            hit.target.clone()
        } else {
            hit.source.clone()
        };
        return Some((shown, hit.note));
    }
    translate_text(packs, text).map(|translated| (translated, String::new()))
}

fn has_cjk(text: &str) -> bool {
    text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// Offline translation over installed packs: whole-phrase match
/// first; otherwise longest-match segmentation for Chinese (unknown
/// characters kept as-is) or word-by-word for English using both
/// the translation pack (reverse) and the dictionary. Returns
/// `None` when no installed pack knows any part of the text, so
/// the UI can say so instead of echoing the input as a "result".
pub fn translate_text(packs: &[ResourcePack], text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || packs.is_empty() {
        return None;
    }
    // Phrase maps both ways; first pack wins on duplicates.
    let mut zh_to_en: HashMap<&str, &str> = HashMap::new();
    let mut en_to_zh: HashMap<String, &str> = HashMap::new();
    for pack in packs {
        for entry in &pack.entries {
            match pack.kind {
                PackKind::Translation => {
                    zh_to_en.entry(&entry.source).or_insert(&entry.target);
                    en_to_zh
                        .entry(entry.target.to_lowercase())
                        .or_insert(&entry.source);
                }
                PackKind::Dictionary => {
                    en_to_zh
                        .entry(entry.source.to_lowercase())
                        .or_insert(&entry.target);
                }
            }
        }
    }
    if let Some(hit) = zh_to_en.get(text) {
        return Some((*hit).to_owned());
    }
    if let Some(hit) = en_to_zh.get(&text.to_lowercase()) {
        return Some((*hit).to_owned());
    }
    if has_cjk(text) {
        let max_len = zh_to_en.keys().map(|key| key.chars().count()).max()?;
        let chars: Vec<char> = text.chars().collect();
        let mut out: Vec<String> = Vec::new();
        let mut known = false;
        let mut index = 0;
        while index < chars.len() {
            let ch = chars[index];
            if ch.is_whitespace() || "，。！？；：、,.!?;:".contains(ch) {
                index += 1;
                continue;
            }
            let mut matched: Option<(usize, &str)> = None;
            for len in (1..=max_len.min(chars.len() - index)).rev() {
                let candidate: String = chars[index..index + len].iter().collect();
                if let Some(hit) = zh_to_en.get(candidate.as_str()) {
                    matched = Some((len, hit));
                    break;
                }
            }
            match matched {
                Some((len, hit)) => {
                    out.push((*hit).to_owned());
                    known = true;
                    index += len;
                }
                None => {
                    out.push(ch.to_string());
                    index += 1;
                }
            }
        }
        return known.then(|| out.join(" "));
    }
    // English: keep punctuation/spacing shape, swap known words.
    let mut known = false;
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String, known: &mut bool| {
        if word.is_empty() {
            return;
        }
        match en_to_zh.get(&word.to_lowercase()) {
            Some(hit) => {
                out.push_str(hit);
                *known = true;
            }
            None => out.push_str(word),
        }
        word.clear();
    };
    for ch in text.chars() {
        if ch.is_alphabetic() || ch == '\'' {
            word.push(ch);
        } else {
            flush(&mut word, &mut out, &mut known);
            out.push(ch);
        }
    }
    flush(&mut word, &mut out, &mut known);
    known.then_some(out)
}

// ---------------------------------------------------------------------------
// Draft box （草稿箱）
// ---------------------------------------------------------------------------

/// Title for a draft snapshot: first heading, else first non-empty
/// line (markers stripped), else the caller's fallback.
pub fn draft_title(text: &str, fallback: &str) -> String {
    for line in text.lines() {
        let line = line.trim().trim_start_matches('#').trim();
        let line = line
            .trim_matches(|c| c == '*' || c == '_' || c == '`')
            .trim();
        if !line.is_empty() {
            return line.chars().take(40).collect();
        }
    }
    fallback.to_owned()
}

/// File-name-safe draft name: `<title>-<stamp>.md` with Windows
/// illegal characters and path separators removed.
pub fn draft_file_name(title: &str, stamp: &str) -> String {
    let mut safe: String = title
        .chars()
        .map(|c| {
            if "<>:\"/\\|?*".contains(c) || (c as u32) < 0x20 {
                ' '
            } else {
                c
            }
        })
        .collect();
    safe = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    if safe.is_empty() {
        safe = "草稿".to_owned();
    }
    let safe: String = safe.chars().take(48).collect();
    format!("{safe}-{stamp}.md")
}

/// One-line preview of a draft for the list (markers stripped).
pub fn draft_preview(text: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('#').trim();
        if !line.is_empty() {
            parts.push(line);
        }
        if parts.len() >= 3 {
            break;
        }
    }
    parts.join(" ").chars().take(90).collect()
}

// ---------------------------------------------------------------------------
// Typography quick adjust （字号/行距） + reading helpers
// ---------------------------------------------------------------------------

pub const FONT_SCALE_MIN: f32 = 0.7;
pub const FONT_SCALE_MAX: f32 = 2.0;
pub const LINE_HEIGHT_MIN: f32 = 1.1;
pub const LINE_HEIGHT_MAX: f32 = 2.4;
pub const LINE_HEIGHT_DEFAULT: f32 = 1.6;

pub fn clamp_font_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(FONT_SCALE_MIN, FONT_SCALE_MAX)
    } else {
        1.0
    }
}

pub fn clamp_line_height(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(LINE_HEIGHT_MIN, LINE_HEIGHT_MAX)
    } else {
        LINE_HEIGHT_DEFAULT
    }
}

/// One quick-adjust step = 10% font size (A− / A+ buttons).
pub fn step_font_scale(current: f32, steps: i32) -> f32 {
    let stepped = clamp_font_scale(current) + steps as f32 * 0.1;
    clamp_font_scale((stepped * 10.).round() / 10.)
}

/// One quick-adjust step = 0.1 line height.
pub fn step_line_height(current: f32, steps: i32) -> f32 {
    let stepped = clamp_line_height(current) + steps as f32 * 0.1;
    clamp_line_height((stepped * 10.).round() / 10.)
}

/// Named presets: （紧凑 / 标准 / 宽松） as (font scale, line height).
pub const TYPOGRAPHY_PRESETS: [(f32, f32); 3] = [(0.9, 1.35), (1.0, 1.6), (1.15, 1.9)];

/// Rough reading time at 400 CJK chars / 200 Latin words a minute.
pub fn reading_minutes(cjk_chars: usize, latin_words: usize) -> usize {
    let minutes = cjk_chars as f32 / 400. + latin_words as f32 / 200.;
    if minutes <= 0. {
        0
    } else {
        minutes.ceil().max(1.) as usize
    }
}

// ---------------------------------------------------------------------------
// Document properties （文档属性）: front matter + statistics
// ---------------------------------------------------------------------------

/// Splits a leading YAML front-matter block (`---` … `---`) into
/// simple `key: value` pairs and the byte offset where the body
/// starts. No block → empty pairs, offset 0. Only flat scalar
/// pairs are read; nested YAML lines are preserved on write by
/// [`set_front_matter_fields`] but not surfaced here.
pub fn parse_front_matter(text: &str) -> (Vec<(String, String)>, usize) {
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return (Vec::new(), 0);
    };
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return (Vec::new(), 0);
    }
    let mut offset = first.len();
    let mut pairs = Vec::new();
    for line in lines {
        offset += line.len();
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            return (pairs, offset);
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim();
            if !key.is_empty()
                && !key.starts_with(char::is_whitespace)
                && key
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || has_cjk(&c.to_string()))
            {
                let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
                pairs.push((key.to_owned(), value.to_owned()));
            }
        }
    }
    // Unterminated block: not front matter at all.
    (Vec::new(), 0)
}

pub fn front_matter_field<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(held, _)| held.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

fn yaml_scalar(value: &str) -> String {
    let needs_quote = value.is_empty()
        || value.contains([
            ':', '#', '[', ']', '{', '}', ',', '&', '*', '!', '|', '>', '\'', '"',
        ])
        || value.starts_with(['-', '?', '@', '`']);
    if needs_quote {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_owned()
    }
}

/// Writes fields into the front-matter block, creating it when
/// absent. `None` removes a field; unknown lines (nested YAML,
/// comments) keep their place; an emptied block is removed whole.
pub fn set_front_matter_fields(text: &str, fields: &[(&str, Option<&str>)]) -> String {
    let (_, body_at) = parse_front_matter(text);
    let (head, body) = if body_at > 0 {
        let block = &text[..body_at];
        // Inner lines between the two fences.
        let inner_start = block.find('\n').map(|at| at + 1).unwrap_or(block.len());
        let inner_end = block[..block.len().saturating_sub(1)]
            .rfind('\n')
            .map(|at| at + 1)
            .unwrap_or(inner_start);
        (
            block[inner_start..inner_end.max(inner_start)].to_owned(),
            &text[body_at..],
        )
    } else {
        (String::new(), text)
    };
    let mut lines: Vec<String> = head.lines().map(str::to_owned).collect();
    for (key, value) in fields {
        let existing = lines.iter().position(|line| {
            line.split_once(':').is_some_and(|(held, _)| {
                held.trim().eq_ignore_ascii_case(key) && !held.starts_with(char::is_whitespace)
            })
        });
        match (existing, value) {
            (Some(at), Some(value)) => lines[at] = format!("{key}: {}", yaml_scalar(value)),
            (Some(at), None) => {
                lines.remove(at);
            }
            (None, Some(value)) => lines.push(format!("{key}: {}", yaml_scalar(value))),
            (None, None) => {}
        }
    }
    lines.retain(|line| !line.trim().is_empty());
    if lines.iter().all(|line| line.trim().is_empty()) {
        return body.to_owned();
    }
    let mut out = String::from("---\n");
    for line in &lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("---\n");
    out.push_str(body);
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocStats {
    pub chars: usize,
    pub chars_no_space: usize,
    pub cjk_chars: usize,
    pub latin_words: usize,
    pub lines: usize,
    pub paragraphs: usize,
    pub headings: usize,
    pub links: usize,
    pub images: usize,
    pub tasks_done: usize,
    pub tasks_total: usize,
    pub code_blocks: usize,
}

/// Statistics over the body (front matter excluded): counts a
/// writer actually asks about in 文档属性.
pub fn document_stats(text: &str) -> DocStats {
    let (_, body_at) = parse_front_matter(text);
    let body = &text[body_at..];
    let mut stats = DocStats {
        chars: body.chars().count(),
        chars_no_space: body.chars().filter(|c| !c.is_whitespace()).count(),
        cjk_chars: body
            .chars()
            .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
            .count(),
        lines: if body.is_empty() {
            0
        } else {
            body.lines().count()
        },
        ..DocStats::default()
    };
    let mut in_code = false;
    let mut in_paragraph = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            if !in_code {
                stats.code_blocks += 1;
            }
            in_code = !in_code;
            in_paragraph = false;
            continue;
        }
        if in_code {
            continue;
        }
        if trimmed.is_empty() {
            in_paragraph = false;
            continue;
        }
        if !in_paragraph {
            stats.paragraphs += 1;
            in_paragraph = true;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(char::is_whitespace) {
            stats.headings += 1;
        }
        if trimmed.starts_with("- [ ]") || trimmed.starts_with("* [ ]") {
            stats.tasks_total += 1;
        } else if trimmed.starts_with("- [x]")
            || trimmed.starts_with("- [X]")
            || trimmed.starts_with("* [x]")
            || trimmed.starts_with("* [X]")
        {
            stats.tasks_total += 1;
            stats.tasks_done += 1;
        }
        // Images first (![..](..)), then plain links [..](..).
        let images = trimmed.matches("![").count();
        stats.images += images;
        stats.links += trimmed.matches("](").count().saturating_sub(images);
        stats.latin_words += trimmed
            .split(|c: char| !c.is_alphanumeric() && c != '\'')
            .filter(|word| word.chars().any(|c| c.is_ascii_alphabetic()))
            .count();
    }
    stats
}

// ---------------------------------------------------------------------------
// Batch operations （批量操作）
// ---------------------------------------------------------------------------

/// Plans a batch rename. Pattern tokens: `{name}` original stem,
/// `{n}` / `{nn}` / `{nnn}` sequence from `start`, `{ext}`
/// extension without dot. A pattern without `{ext}` keeps each
/// file's own extension. Returns the new file names in input
/// order, or `None` when the pattern is empty or two results
/// collide (the UI then refuses the whole batch, renaming none).
pub fn plan_batch_rename(
    file_names: &[String],
    pattern: &str,
    start: usize,
) -> Option<Vec<String>> {
    let pattern = pattern.trim();
    if pattern.is_empty() || file_names.is_empty() {
        return None;
    }
    let mut planned: Vec<String> = Vec::with_capacity(file_names.len());
    for (index, name) in file_names.iter().enumerate() {
        let (stem, ext) = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, ext),
            _ => (name.as_str(), ""),
        };
        let number = start + index;
        let mut out = pattern
            .replace("{nnn}", &format!("{number:03}"))
            .replace("{nn}", &format!("{number:02}"))
            .replace("{n}", &number.to_string())
            .replace("{name}", stem);
        if out.contains("{ext}") {
            out = out.replace("{ext}", ext);
            // "{name}.{ext}" on an extension-less file leaves a dot.
            if ext.is_empty() {
                out = out.trim_end_matches('.').to_owned();
            }
        } else if !ext.is_empty() {
            out = format!("{out}.{ext}");
        }
        let out = out.trim().to_owned();
        if out.is_empty()
            || out.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
            || planned.iter().any(|held| held.eq_ignore_ascii_case(&out))
        {
            return None;
        }
        planned.push(out);
    }
    Some(planned)
}

/// Normalises a batch tag: strips a leading `#`, rejects blanks
/// and whitespace inside (the tag parser reads `#工作/周报`).
pub fn normalize_tag(raw: &str) -> Option<String> {
    let tag = raw.trim().trim_start_matches('#').trim();
    if tag.is_empty() || tag.chars().any(char::is_whitespace) {
        None
    } else {
        Some(tag.to_owned())
    }
}

/// Appends `#tag` on its own line at the end; `None` when the
/// document already carries it (batch then skips that file).
pub fn append_tag(text: &str, tag: &str) -> Option<String> {
    let needle = format!("#{tag}");
    let present = text
        .split_whitespace()
        .any(|word| word.trim_matches(|c: char| ",.;:，。；：、)）]】".contains(c)) == needle);
    if present {
        return None;
    }
    let mut out = text.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(&needle);
    out.push('\n');
    Some(out)
}

// ---------------------------------------------------------------------------
// Quick phrases （快捷短语）
// ---------------------------------------------------------------------------

/// Built-in phrases; `{date}` / `{time}` / `{title}` expand on
/// insert. User phrases with the same name override these.
pub const BUILTIN_PHRASES: &[(&str, &str)] = &[
    ("日期标题", "## {date}\n\n"),
    ("待办", "- [ ] "),
    (
        "会议记录",
        "## 会议记录 {date} {time}\n\n- 参会：\n- 议题：\n- 结论：\n- 待办：\n",
    ),
    (
        "读书笔记",
        "## 《》读书笔记\n\n- 作者：\n- 一句话总结：\n- 摘录：\n- 我的想法：\n",
    ),
    (
        "周报",
        "## 周报 {date}\n\n### 本周完成\n\n- \n\n### 下周计划\n\n- \n\n### 问题与风险\n\n- 无\n",
    ),
    ("引用块", "> "),
    ("分割线", "\n---\n\n"),
    ("落款", "\n{date} {time} 于此\n"),
];

/// Expands `{date}` / `{time}` / `{title}` placeholders; unknown
/// placeholders stay literal so a typo is visible, not swallowed.
pub fn expand_phrase(text: &str, date: &str, time: &str, title: &str) -> String {
    text.replace("{date}", date)
        .replace("{time}", time)
        .replace("{title}", title)
}

/// Built-ins merged with user phrases (user wins on same name,
/// user order kept after the built-ins they did not replace).
pub fn merged_phrases(user: &[(String, String)]) -> Vec<(String, String, bool)> {
    let mut out: Vec<(String, String, bool)> = Vec::new();
    for (name, text) in BUILTIN_PHRASES {
        if let Some((_, user_text)) = user.iter().find(|(held, _)| held == name) {
            out.push(((*name).to_owned(), user_text.clone(), true));
        } else {
            out.push(((*name).to_owned(), (*text).to_owned(), false));
        }
    }
    for (name, text) in user {
        if !BUILTIN_PHRASES.iter().any(|(held, _)| held == name)
            && !out.iter().any(|(held, _, _)| held == name)
        {
            out.push((name.clone(), text.clone(), true));
        }
    }
    out
}

/// Adds/replaces a user phrase; `None` when name or text is blank.
pub fn upsert_phrase(
    user: &[(String, String)],
    name: &str,
    text: &str,
) -> Option<Vec<(String, String)>> {
    let name = name.trim();
    if name.is_empty() || text.trim().is_empty() {
        return None;
    }
    let mut out: Vec<(String, String)> = user
        .iter()
        .filter(|(held, _)| held != name)
        .cloned()
        .collect();
    out.push((name.to_owned(), text.to_owned()));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_packs() -> Vec<ResourcePack> {
        vec![
            ResourcePack {
                schema: 1,
                id: "dict-en-zh".to_owned(),
                kind: PackKind::Dictionary,
                name: "英汉词典".to_owned(),
                version: "1.0.0".to_owned(),
                entries: vec![
                    PackEntry {
                        source: "apple".to_owned(),
                        target: "苹果".to_owned(),
                        note: "n.".to_owned(),
                    },
                    PackEntry {
                        source: "apply".to_owned(),
                        target: "申请；应用".to_owned(),
                        note: "v.".to_owned(),
                    },
                    PackEntry {
                        source: "book".to_owned(),
                        target: "书；预订".to_owned(),
                        note: "n./v.".to_owned(),
                    },
                ],
            },
            ResourcePack {
                schema: 1,
                id: "translate-zh-en".to_owned(),
                kind: PackKind::Translation,
                name: "中英翻译".to_owned(),
                version: "1.0.0".to_owned(),
                entries: vec![
                    PackEntry {
                        source: "谢谢".to_owned(),
                        target: "thank you".to_owned(),
                        note: String::new(),
                    },
                    PackEntry {
                        source: "你好".to_owned(),
                        target: "hello".to_owned(),
                        note: String::new(),
                    },
                    PackEntry {
                        source: "世界".to_owned(),
                        target: "world".to_owned(),
                        note: String::new(),
                    },
                ],
            },
        ]
    }

    #[test]
    fn catalog_parse_merge_and_reject() {
        let text = r#"{"schema":1,"packs":[{"id":"dict-en-zh","kind":"dictionary","name":"词典","version":"2.0.0","size_bytes":10,"blake3":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","download_url":"https://example.com/d.json","entry_count":3}]}"#;
        let catalog = parse_pack_catalog(text).unwrap();
        assert_eq!(catalog.packs.len(), 1);
        let merged = merge_catalog(builtin_catalog(), catalog.packs);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].version, "2.0.0");
        // Plain-http download, bad hash, dup ids, bad schema.
        assert!(parse_pack_catalog(&text.replace("https://", "http://")).is_err());
        assert!(parse_pack_catalog(&text.replace(&"a".repeat(64), "zz")).is_err());
        assert!(parse_pack_catalog(r#"{"schema":2,"packs":[]}"#).is_err());
        assert!(parse_pack_catalog("not json").is_err());
    }

    #[test]
    fn pack_bytes_need_size_hash_and_matching_id() {
        let pack = &sample_packs()[0];
        let bytes = serde_json::to_vec(pack).unwrap();
        let mut entry = builtin_catalog().remove(0);
        entry.size_bytes = bytes.len() as u64;
        entry.blake3 = blake3::hash(&bytes).to_hex().to_string();
        assert!(verify_pack_bytes(&entry, &bytes).is_ok());
        assert!(pack_bytes_match(&entry, &bytes));
        let mut wrong_size = entry.clone();
        wrong_size.size_bytes += 1;
        assert_eq!(
            verify_pack_bytes(&wrong_size, &bytes),
            Err(PackError::SizeMismatch)
        );
        let mut wrong_hash = entry.clone();
        wrong_hash.blake3 = "00".repeat(32);
        assert_eq!(
            verify_pack_bytes(&wrong_hash, &bytes),
            Err(PackError::HashMismatch)
        );
        let mut wrong_id = entry;
        wrong_id.id = "other-pack".to_owned();
        assert_eq!(
            verify_pack_bytes(&wrong_id, &bytes),
            Err(PackError::IdMismatch)
        );
        assert_eq!(
            mirror_download_url(
                "https://raw.githubusercontent.com/chankaikai/EIRVAN/main/release/packs/dict-en-zh.json"
            )
            .as_deref(),
            Some("https://gitee.com/lu-chen-0213/eirvan/raw/main/release/packs/dict-en-zh.json")
        );
    }

    #[test]
    fn builtin_catalog_matches_repo_pack_files() {
        // The catalog compiled into the app must describe the pack
        // files in the repo exactly, or every download would fail
        // its own hash check. Skips when the files are absent
        // (packaged crate), fails loudly when they drift.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for entry in builtin_catalog() {
            let file = root.join(format!("release/packs/{}.json", entry.id));
            let Ok(bytes) = std::fs::read(&file) else {
                continue;
            };
            let pack = verify_pack_bytes(&entry, &bytes)
                .unwrap_or_else(|error| panic!("{}: {error:?}", file.display()));
            assert_eq!(pack.entries.len(), entry.entry_count, "{}", entry.id);
            assert_eq!(pack.version, entry.version, "{}", entry.id);
        }
    }

    #[test]
    fn lookup_ranks_exact_prefix_meaning_and_typo() {
        let packs = sample_packs();
        let hits = lookup_word(&packs, "Apple", 10);
        assert_eq!(hits[0].source, "apple");
        assert!(hits[0].exact);
        let hits = lookup_word(&packs, "app", 10);
        assert_eq!(
            hits.iter().map(|h| h.source.as_str()).collect::<Vec<_>>(),
            ["apple", "apply"]
        );
        // Chinese query finds the English word by meaning.
        let hits = lookup_word(&packs, "苹果", 10);
        assert_eq!(hits[0].source, "apple");
        // One typo still finds it.
        let hits = lookup_word(&packs, "applf", 10);
        assert!(hits.iter().any(|h| h.source == "apple"));
        assert!(lookup_word(&packs, "  ", 10).is_empty());
        assert!(lookup_word(&[], "apple", 10).is_empty());
    }

    #[test]
    fn translate_phrase_segment_and_word_by_word() {
        let packs = sample_packs();
        assert_eq!(translate_text(&packs, "谢谢").as_deref(), Some("thank you"));
        assert_eq!(
            translate_text(&packs, "你好世界").as_deref(),
            Some("hello world")
        );
        assert_eq!(
            translate_text(&packs, "hello world").as_deref(),
            Some("你好 世界")
        );
        assert_eq!(
            translate_text(&packs, "I like apple.").as_deref(),
            Some("I like 苹果.")
        );
        // Nothing known / no packs: no fake result.
        assert_eq!(translate_text(&packs, "量子纠缠"), None);
        assert_eq!(translate_text(&[], "谢谢"), None);
        // Selection popup: known word/phrase pops, unknown and
        // no-pack selections stay quiet.
        assert!(popup_translation(&packs, "hello").is_some());
        assert!(popup_translation(&packs, "谢谢").is_some());
        assert!(popup_translation(&packs, "量子纠缠").is_none());
        assert!(popup_translation(&[], "hello").is_none());
        assert!(popup_translation(&packs, &"hello ".repeat(30)).is_none());
    }

    #[test]
    fn draft_title_name_and_preview() {
        assert_eq!(draft_title("# 我的标题\n\n正文", "草稿"), "我的标题");
        assert_eq!(draft_title("\n\n第一行\n第二行", "草稿"), "第一行");
        assert_eq!(draft_title("   \n", "未命名草稿"), "未命名草稿");
        assert_eq!(
            draft_file_name("a/b:c*?", "20261231-120000"),
            "a b c-20261231-120000.md"
        );
        assert_eq!(
            draft_preview("# 标题\n\n正文一\n正文二"),
            "标题 正文一 正文二"
        );
    }

    #[test]
    fn typography_steps_clamp_and_presets() {
        assert_eq!(step_font_scale(1.0, 1), 1.1);
        assert_eq!(step_font_scale(2.0, 5), 2.0);
        assert_eq!(step_font_scale(f32::NAN, 0), 1.0);
        assert_eq!(step_line_height(1.6, -1), 1.5);
        assert_eq!(step_line_height(1.1, -3), 1.1);
        assert_eq!(TYPOGRAPHY_PRESETS[1], (1.0, LINE_HEIGHT_DEFAULT));
        assert_eq!(reading_minutes(0, 0), 0);
        assert_eq!(reading_minutes(400, 0), 1);
        assert_eq!(reading_minutes(800, 200), 3);
    }

    #[test]
    fn front_matter_round_trip_preserves_unknown() {
        let text = "---\ntitle: 旧标题\nauthor: 张三\ncustom:\n  nested: keep\n---\n# 正文\n";
        let (pairs, body_at) = parse_front_matter(text);
        assert_eq!(front_matter_field(&pairs, "title"), Some("旧标题"));
        assert_eq!(&text[body_at..], "# 正文\n");
        let updated = set_front_matter_fields(
            text,
            &[
                ("title", Some("新: 标题")),
                ("tags", Some("工作, 周报")),
                ("author", None),
            ],
        );
        assert!(updated.contains("title: \"新: 标题\""), "{updated}");
        assert!(updated.contains("tags: \"工作, 周报\""), "{updated}");
        assert!(!updated.contains("author:"), "{updated}");
        assert!(updated.contains("nested: keep"), "{updated}");
        assert!(updated.ends_with("# 正文\n"), "{updated}");
        // No block: one is created; removing everything removes it.
        let created = set_front_matter_fields("# 正文\n", &[("title", Some("题"))]);
        assert_eq!(created, "---\ntitle: 题\n---\n# 正文\n");
        let removed = set_front_matter_fields(&created, &[("title", None)]);
        assert_eq!(removed, "# 正文\n");
        // Unterminated fence is body, not front matter.
        assert_eq!(parse_front_matter("---\ntitle: x\n"), (Vec::new(), 0));
    }

    #[test]
    fn document_stats_counts_body_only() {
        let text = "---\ntitle: 题\n---\n# 标题 Title\n\n正文 [链接](https://x) 与 ![图](a.png)。\n\n- [x] 完成\n- [ ] 待办\n\n```\ncode [x](y)\n```\n";
        let stats = document_stats(text);
        assert_eq!(stats.headings, 1);
        assert_eq!(stats.links, 1);
        assert_eq!(stats.images, 1);
        assert_eq!(stats.tasks_done, 1);
        assert_eq!(stats.tasks_total, 2);
        assert_eq!(stats.code_blocks, 1);
        assert!(stats.cjk_chars > 0 && stats.latin_words >= 2);
        assert_eq!(document_stats("").lines, 0);
    }

    #[test]
    fn batch_rename_plan_and_collisions() {
        let names = vec!["a.md".to_owned(), "b.txt".to_owned(), "c".to_owned()];
        assert_eq!(
            plan_batch_rename(&names, "笔记-{nn}", 1).unwrap(),
            ["笔记-01.md", "笔记-02.txt", "笔记-03"]
        );
        assert_eq!(
            plan_batch_rename(&names, "{name}-副本", 1).unwrap(),
            ["a-副本.md", "b-副本.txt", "c-副本"]
        );
        assert_eq!(
            plan_batch_rename(&names, "{n}.{ext}", 5).unwrap(),
            ["5.md", "6.txt", "7"]
        );
        // Same result twice / illegal chars / empty pattern refuse.
        let same_ext = vec!["a.md".to_owned(), "b.md".to_owned()];
        assert!(plan_batch_rename(&same_ext, "同名", 1).is_none());
        assert!(plan_batch_rename(&names, "a/b-{n}", 1).is_none());
        assert!(plan_batch_rename(&names, "  ", 1).is_none());
    }

    #[test]
    fn batch_tag_append_once() {
        assert_eq!(normalize_tag("#工作/周报").as_deref(), Some("工作/周报"));
        assert_eq!(normalize_tag("  "), None);
        assert_eq!(normalize_tag("两 个"), None);
        let tagged = append_tag("# 标题\n\n正文", "工作").unwrap();
        assert_eq!(tagged, "# 标题\n\n正文\n\n#工作\n");
        assert_eq!(append_tag(&tagged, "工作"), None);
        assert_eq!(append_tag("", "工作").as_deref(), Some("#工作\n"));
    }

    #[test]
    fn phrases_merge_expand_and_upsert() {
        let user = vec![
            ("待办".to_owned(), "- [ ] 我的待办 ".to_owned()),
            ("签名".to_owned(), "—— {title} {date}".to_owned()),
        ];
        let merged = merged_phrases(&user);
        assert_eq!(
            merged.iter().find(|(n, _, _)| n == "待办").unwrap().1,
            "- [ ] 我的待办 "
        );
        assert!(merged.iter().any(|(n, _, mine)| n == "签名" && *mine));
        assert_eq!(
            expand_phrase("—— {title} {date} {unknown}", "2026-12-31", "12:00", "题"),
            "—— 题 2026-12-31 {unknown}"
        );
        assert!(upsert_phrase(&user, " ", "x").is_none());
        let updated = upsert_phrase(&user, "签名", "新签名").unwrap();
        assert_eq!(updated.len(), 2);
        assert_eq!(updated[1].1, "新签名");
    }
}
