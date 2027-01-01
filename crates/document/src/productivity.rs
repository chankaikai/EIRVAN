//! Productivity tools: pomodoro timer, web clipping (HTML ->
//! Markdown), calendar + writing heatmap statistics, and the
//! `#tag` system. Pure logic only — no files, no network, no UI —
//! so every rule is unit-testable here and the editor module is
//! presentation plus dispatch. Encrypted sharing lives in
//! `eirvan-vault-crypto::share` (same Argon2id + XChaCha20-Poly1305
//! as encrypted folders).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ----------------------------------------------------------------
// Dates (civil calendar, Howard Hinnant's algorithms; no date crate
// in the workspace). Days are counted from 1970-01-01.
// ----------------------------------------------------------------

pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

/// Weekday with Monday = 0 .. Sunday = 6 (1970-01-01 was Thursday).
pub fn weekday_mon0(days: i64) -> usize {
    (days + 3).rem_euclid(7) as usize
}

pub fn format_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn parse_date(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    // Round-trip rejects overflow dates like 2026-02-31.
    (civil_from_days(days) == (year, month, day)).then_some(days)
}

/// Local calendar day for a Unix timestamp and UTC offset (seconds).
pub fn local_day(unix_secs: i64, utc_offset_secs: i64) -> i64 {
    (unix_secs + utc_offset_secs).div_euclid(86_400)
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        days_from_civil(year + 1, 1, 1)
    } else {
        days_from_civil(year, month + 1, 1)
    };
    (next - days_from_civil(year, month, 1)) as u32
}

/// One month as week rows (Monday first); `None` pads the edges.
pub fn month_grid(year: i32, month: u32) -> Vec<[Option<i64>; 7]> {
    let first = days_from_civil(year, month, 1);
    let lead = weekday_mon0(first);
    let count = days_in_month(year, month) as usize;
    let rows = (lead + count).div_ceil(7);
    (0..rows)
        .map(|row| {
            let mut week = [None; 7];
            for (col, cell) in week.iter_mut().enumerate() {
                let index = row * 7 + col;
                if index >= lead && index < lead + count {
                    *cell = Some(first + (index - lead) as i64);
                }
            }
            week
        })
        .collect()
}

// ----------------------------------------------------------------
// Writing statistics + heatmap
// ----------------------------------------------------------------

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayStat {
    #[serde(default)]
    pub words: u64,
    #[serde(default)]
    pub pomodoros: u32,
}

/// Per-day writing volume, keyed by `YYYY-MM-DD`. Persisted by the
/// caller in the user-data folder (never inside the vault, so sync
/// and sharing a vault do not leak writing habits).
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct WritingStats {
    #[serde(default)]
    pub days: BTreeMap<String, DayStat>,
}

impl WritingStats {
    pub fn record_words(&mut self, day: i64, words: u64) {
        if words > 0 {
            self.days.entry(format_date(day)).or_default().words += words;
        }
    }

    pub fn record_pomodoro(&mut self, day: i64) {
        self.days.entry(format_date(day)).or_default().pomodoros += 1;
    }

    pub fn stat(&self, day: i64) -> DayStat {
        self.days
            .get(&format_date(day))
            .copied()
            .unwrap_or_default()
    }

    pub fn total_words(&self) -> u64 {
        self.days.values().map(|day| day.words).sum()
    }

    /// Consecutive days with any writing, ending today (or yesterday
    /// when today has none yet, so the streak does not read as broken
    /// first thing in the morning).
    pub fn streak(&self, today: i64) -> u32 {
        let mut day = if self.stat(today).words > 0 {
            today
        } else {
            today - 1
        };
        let mut streak = 0;
        while self.stat(day).words > 0 {
            streak += 1;
            day -= 1;
        }
        streak
    }

    /// Fills days that have no recorded stat with an estimate (vault
    /// file mtimes + word counts, computed by the caller) so the
    /// heatmap is not empty before tracking existed. Recorded days
    /// always win; estimates never overwrite them.
    pub fn with_estimates(&self, estimates: &BTreeMap<i64, u64>) -> WritingStats {
        let mut merged = self.clone();
        for (day, words) in estimates {
            merged.days.entry(format_date(*day)).or_insert(DayStat {
                words: *words,
                pomodoros: 0,
            });
        }
        merged
    }
}

/// GitHub-style intensity bucket 0..=4 for a day's word count,
/// scaled against the busiest day in view (quartiles of the max).
pub fn heat_level(words: u64, max_words: u64) -> u8 {
    if words == 0 || max_words == 0 {
        return 0;
    }
    let ratio = words as f64 / max_words as f64;
    if ratio <= 0.25 {
        1
    } else if ratio <= 0.5 {
        2
    } else if ratio <= 0.75 {
        3
    } else {
        4
    }
}

/// Heatmap columns: `weeks` week-columns ending with the week that
/// contains `today`, each column Monday..Sunday as day numbers.
/// Days after today are included (rendered empty by the caller).
pub fn heatmap_columns(today: i64, weeks: usize) -> Vec<[i64; 7]> {
    let this_monday = today - weekday_mon0(today) as i64;
    let first_monday = this_monday - (weeks.saturating_sub(1) as i64) * 7;
    (0..weeks)
        .map(|week| {
            let monday = first_monday + week as i64 * 7;
            std::array::from_fn(|row| monday + row as i64)
        })
        .collect()
}

// ----------------------------------------------------------------
// Word-count chart (bar series over the recorded daily stats)
// ----------------------------------------------------------------

/// One bar of the word-count chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChartDay {
    /// Day number (days since 1970-01-01), see [`civil_from_days`].
    pub day: i64,
    pub words: u64,
    pub pomodoros: u32,
}

/// Summary numbers printed above the chart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChartSummary {
    pub total: u64,
    /// Mean per calendar day in the window (zero days included).
    pub daily_average: u64,
    /// Mean per day that actually has writing.
    pub active_average: u64,
    pub best_day: Option<i64>,
    pub best_words: u64,
    pub active_days: usize,
}

/// The last `days` days ending at `today` (inclusive), oldest first.
/// Days with no record are zero bars, never skipped, so the axis is
/// honest about gaps. `days` is clamped to 1..=366.
pub fn chart_series(stats: &WritingStats, today: i64, days: usize) -> Vec<ChartDay> {
    let days = days.clamp(1, 366);
    (0..days)
        .map(|i| {
            let day = today - (days - 1 - i) as i64;
            let stat = stats.stat(day);
            ChartDay {
                day,
                words: stat.words,
                pomodoros: stat.pomodoros,
            }
        })
        .collect()
}

pub fn chart_summary(series: &[ChartDay]) -> ChartSummary {
    let total: u64 = series.iter().map(|d| d.words).sum();
    let active: Vec<&ChartDay> = series.iter().filter(|d| d.words > 0).collect();
    let best = series.iter().max_by_key(|d| d.words);
    ChartSummary {
        total,
        daily_average: if series.is_empty() {
            0
        } else {
            total / series.len() as u64
        },
        active_average: if active.is_empty() {
            0
        } else {
            total / active.len() as u64
        },
        best_day: best.filter(|d| d.words > 0).map(|d| d.day),
        best_words: best.map(|d| d.words).unwrap_or(0),
        active_days: active.len(),
    }
}

/// Bar height as a fraction of the tallest bar (0 when all zero).
/// A non-zero day keeps a visible sliver so small days do not vanish
/// next to a huge one.
pub fn bar_fraction(words: u64, max_words: u64) -> f32 {
    if words == 0 || max_words == 0 {
        return 0.0;
    }
    ((words as f64 / max_words as f64) as f32).clamp(0.04, 1.0)
}

// ----------------------------------------------------------------
// Pomodoro
// ----------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PomodoroPhase {
    Focus,
    ShortBreak,
    LongBreak,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PomodoroConfig {
    pub focus_min: u32,
    pub short_break_min: u32,
    pub long_break_min: u32,
    /// A long break after this many focus sessions.
    pub long_every: u32,
}

impl Default for PomodoroConfig {
    fn default() -> Self {
        Self {
            focus_min: 25,
            short_break_min: 5,
            long_break_min: 15,
            long_every: 4,
        }
    }
}

impl PomodoroConfig {
    pub fn clamped(self) -> Self {
        Self {
            focus_min: self.focus_min.clamp(1, 180),
            short_break_min: self.short_break_min.clamp(1, 60),
            long_break_min: self.long_break_min.clamp(1, 120),
            long_every: self.long_every.clamp(2, 12),
        }
    }

    fn phase_secs(self, phase: PomodoroPhase) -> u32 {
        match phase {
            PomodoroPhase::Focus => self.focus_min * 60,
            PomodoroPhase::ShortBreak => self.short_break_min * 60,
            PomodoroPhase::LongBreak => self.long_break_min * 60,
        }
    }
}

/// What a tick finished, so the caller can notify / record stats.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PomodoroEvent {
    FocusDone,
    BreakDone,
}

#[derive(Clone, Debug)]
pub struct Pomodoro {
    pub config: PomodoroConfig,
    pub phase: PomodoroPhase,
    pub remaining_secs: u32,
    pub running: bool,
    /// Focus sessions completed in this sitting (drives long breaks).
    pub completed_focus: u32,
}

impl Pomodoro {
    pub fn new(config: PomodoroConfig) -> Self {
        let config = config.clamped();
        Self {
            remaining_secs: config.phase_secs(PomodoroPhase::Focus),
            config,
            phase: PomodoroPhase::Focus,
            running: false,
            completed_focus: 0,
        }
    }

    pub fn set_config(&mut self, config: PomodoroConfig) {
        self.config = config.clamped();
        if !self.running {
            self.remaining_secs = self.config.phase_secs(self.phase);
        }
    }

    pub fn start(&mut self) {
        self.running = true;
    }

    pub fn pause(&mut self) {
        self.running = false;
    }

    pub fn reset(&mut self) {
        self.phase = PomodoroPhase::Focus;
        self.remaining_secs = self.config.phase_secs(self.phase);
        self.running = false;
        self.completed_focus = 0;
    }

    /// Advances the clock; returns an event when a phase completes.
    /// The next phase is armed but not auto-started for breaks ->
    /// focus (the user decides when to start working again); a
    /// finished focus rolls straight into its break running, the
    /// way pomodoro apps behave.
    pub fn tick(&mut self, secs: u32) -> Option<PomodoroEvent> {
        if !self.running || secs == 0 {
            return None;
        }
        if secs < self.remaining_secs {
            self.remaining_secs -= secs;
            return None;
        }
        match self.phase {
            PomodoroPhase::Focus => {
                self.completed_focus += 1;
                self.phase = if self.completed_focus.is_multiple_of(self.config.long_every) {
                    PomodoroPhase::LongBreak
                } else {
                    PomodoroPhase::ShortBreak
                };
                self.remaining_secs = self.config.phase_secs(self.phase);
                // Break starts immediately.
                Some(PomodoroEvent::FocusDone)
            }
            PomodoroPhase::ShortBreak | PomodoroPhase::LongBreak => {
                self.phase = PomodoroPhase::Focus;
                self.remaining_secs = self.config.phase_secs(self.phase);
                self.running = false;
                Some(PomodoroEvent::BreakDone)
            }
        }
    }

    /// Skip the current phase (counts a skipped focus as done for
    /// the long-break rhythm, but the caller must not record it as
    /// a completed pomodoro in stats).
    pub fn skip(&mut self) -> PomodoroEvent {
        let was_running = self.running;
        self.running = true;
        let event = self
            .tick(self.remaining_secs.max(1))
            .unwrap_or(PomodoroEvent::BreakDone);
        if event == PomodoroEvent::FocusDone {
            self.running = was_running;
        }
        event
    }

    pub fn remaining_label(&self) -> String {
        format!(
            "{:02}:{:02}",
            self.remaining_secs / 60,
            self.remaining_secs % 60
        )
    }

    /// 0..=1 elapsed fraction of the current phase (progress bar).
    pub fn progress(&self) -> f32 {
        let total = self.config.phase_secs(self.phase).max(1);
        1.0 - self.remaining_secs.min(total) as f32 / total as f32
    }
}

// ----------------------------------------------------------------
// #tags
// ----------------------------------------------------------------

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// Parses `#tag` tokens out of Markdown text. Rules (Obsidian-like):
/// a tag starts at `#` preceded by start/whitespace/punctuation,
/// contains letters/digits/`_`/`-`/`/` (nested `#a/b`), must
/// contain at least one non-digit, and a trailing `/` or `-` is
/// trimmed. Headings (`# Title`), fenced code, inline code, and
/// URL fragments (`http://x/#frag`, `[a](#anchor)`) never count.
pub fn parse_tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // Strip inline code spans before scanning.
        let mut cleaned = String::with_capacity(line.len());
        let mut in_code = false;
        for c in line.chars() {
            if c == '`' {
                in_code = !in_code;
                cleaned.push(' ');
            } else if in_code {
                cleaned.push(' ');
            } else {
                cleaned.push(c);
            }
        }
        let chars: Vec<char> = cleaned.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] != '#' {
                i += 1;
                continue;
            }
            // `(#tag)` counts, but a Markdown link anchor `](#frag)`
            // does not.
            let prev_ok = i == 0
                || chars[i - 1].is_whitespace()
                || (matches!(
                    chars[i - 1],
                    '(' | '[' | '{' | '"' | '\'' | '：' | ':' | '，' | ','
                ) && !(chars[i - 1] == '(' && i >= 2 && chars[i - 2] == ']'));
            if !prev_ok {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < chars.len() && is_tag_char(chars[j]) {
                j += 1;
            }
            let raw: String = chars[i + 1..j].iter().collect();
            let tag = raw.trim_end_matches(['/', '-']).to_owned();
            // Heading markers and pure numbers / empty are not tags;
            // `# ` (hash + space) yields an empty raw already.
            if !tag.is_empty()
                && tag
                    .chars()
                    .any(|c| !c.is_ascii_digit() && c != '/' && c != '-')
                && !tags.iter().any(|held| held.eq_ignore_ascii_case(&tag))
            {
                tags.push(tag);
            }
            i = j.max(i + 1);
        }
    }
    tags
}

/// Tag -> note count across documents, sorted by count desc then
/// name. A note counts once per tag however often it repeats.
pub fn tag_counts<'a>(docs: impl IntoIterator<Item = &'a str>) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for doc in docs {
        for tag in parse_tags(doc) {
            *counts.entry(tag).or_default() += 1;
        }
    }
    let mut out: Vec<(String, usize)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

/// Does a document carry `tag` (case-insensitive; a parent tag
/// matches its nested children, `#工作` matches `#工作/周报`)?
pub fn has_tag(text: &str, tag: &str) -> bool {
    let want = tag.trim().trim_start_matches('#');
    parse_tags(text).iter().any(|held| {
        held.eq_ignore_ascii_case(want)
            || held
                .get(..want.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(want))
                && held.as_bytes().get(want.len()) == Some(&b'/')
    })
}

/// Normalizes user-typed tag input: strips `#`/spaces, keeps tag
/// characters. Empty when nothing usable remains.
pub fn normalize_tag(input: &str) -> String {
    input
        .trim()
        .trim_start_matches('#')
        .chars()
        .filter(|c| is_tag_char(*c))
        .collect::<String>()
        .trim_matches(['/', '-'])
        .to_owned()
}

// ----------------------------------------------------------------
// Web clipping: HTML -> Markdown (native parser, no webview)
// ----------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClippedPage {
    pub title: String,
    pub markdown: String,
    /// Author / account name when the page states one.
    pub author: String,
    /// Site name （微信公众号 / 知乎 / … or og:site_name).
    pub site_name: String,
}

/// Only http/https URLs may be clipped (no file://, no javascript:).
pub fn validate_clip_url(url: &str) -> Option<String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if (lower.starts_with("https://") || lower.starts_with("http://"))
        && url.len() > "https://".len()
        && !url.chars().any(char::is_whitespace)
    {
        Some(url.to_owned())
    } else {
        None
    }
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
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
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Resolves a possibly-relative href/src against the page URL.
pub fn resolve_url(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') || href.to_ascii_lowercase().starts_with("data:") {
        return href.to_owned();
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return href.to_owned();
    }
    let Some(scheme_end) = base.find("://") else {
        return href.to_owned();
    };
    let scheme = &base[..scheme_end];
    if let Some(rest) = href.strip_prefix("//") {
        return format!("{scheme}://{rest}");
    }
    let after_scheme = &base[scheme_end + 3..];
    let host_end = after_scheme.find('/').unwrap_or(after_scheme.len());
    let origin = format!("{scheme}://{}", &after_scheme[..host_end]);
    if href.starts_with('/') {
        return format!("{origin}{href}");
    }
    // Relative to the page's directory, with ../ collapsing.
    let path = &after_scheme[host_end..];
    let dir = match path.rfind('/') {
        Some(at) => &path[..=at],
        None => "/",
    };
    let mut segments: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("{origin}/{}", segments.join("/"))
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut search = 0;
    while let Some(at) = lower[search..].find(name) {
        let at = search + at;
        let before_ok = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric();
        let after = &tag[at + name.len()..];
        let after = after.trim_start();
        if before_ok && let Some(value) = after.strip_prefix('=') {
            let value = value.trim_start();
            if let Some(quoted) = value.strip_prefix('"') {
                return quoted.split('"').next().map(decode_entities);
            }
            if let Some(quoted) = value.strip_prefix('\'') {
                return quoted.split('\'').next().map(decode_entities);
            }
            return value.split([' ', '>']).next().map(decode_entities);
        }
        search = at + name.len();
    }
    None
}

/// Host part of a URL, lower-cased, without port.
fn clip_host(url: &str) -> String {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('@')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Site rule for the common Chinese platforms: where the article
/// body lives in their public pages. Markers are `id=`/`class=`
/// substrings searched in order; the first that yields a real
/// body wins, otherwise the generic extractor runs. These only
/// read the public HTML the server already sent — no login, no
/// stored credentials, no paywall bypass (see the guide).
pub struct ClipSiteRule {
    pub site_name: &'static str,
    pub content_markers: &'static [&'static str],
    pub title_markers: &'static [&'static str],
    pub author_markers: &'static [&'static str],
}

pub fn clip_site_rule(url: &str) -> Option<ClipSiteRule> {
    let host = clip_host(url);
    let rule = if host == "mp.weixin.qq.com" {
        ClipSiteRule {
            site_name: "微信公众号",
            content_markers: &["id=\"js_content\"", "id='js_content'", "rich_media_content"],
            title_markers: &["id=\"activity-name\"", "rich_media_title"],
            author_markers: &["id=\"js_name\"", "rich_media_meta_nickname"],
        }
    } else if host.ends_with("zhihu.com") {
        ClipSiteRule {
            site_name: "知乎",
            content_markers: &[
                "Post-RichText",
                "RichText ztext",
                "ArticleItem-content",
                "AnswerItem",
            ],
            title_markers: &["Post-Title", "QuestionHeader-title"],
            author_markers: &["AuthorInfo-name", "UserLink-link"],
        }
    } else if host.ends_with("bilibili.com") || host == "b23.tv" {
        ClipSiteRule {
            site_name: "哔哩哔哩",
            content_markers: &[
                "opus-module-content",
                "article-content",
                "read-article-holder",
                "video-desc",
            ],
            title_markers: &["opus-module-title", "article-title", "video-title"],
            author_markers: &["opus-module-author", "up-name", "author-name"],
        }
    } else if host.ends_with("xiaohongshu.com") || host == "xhslink.com" {
        ClipSiteRule {
            site_name: "小红书",
            content_markers: &["note-content", "note-text", "desc"],
            title_markers: &["note-title", "title"],
            author_markers: &["author-name", "username"],
        }
    } else if host.ends_with("weibo.com") || host.ends_with("weibo.cn") {
        ClipSiteRule {
            site_name: "微博",
            content_markers: &["detail_wbtext", "WB_text", "weibo-text"],
            title_markers: &[],
            author_markers: &["WB_info", "author-name"],
        }
    } else if host.ends_with("csdn.net") {
        ClipSiteRule {
            site_name: "CSDN",
            content_markers: &["id=\"content_views\"", "article_content"],
            title_markers: &["title-article"],
            author_markers: &["follow-nickName", "author-name"],
        }
    } else if host.ends_with("juejin.cn") {
        ClipSiteRule {
            site_name: "掘金",
            content_markers: &["article-content", "markdown-body"],
            title_markers: &["article-title"],
            author_markers: &["author-name", "username"],
        }
    } else if host.ends_with("jianshu.com") {
        ClipSiteRule {
            site_name: "简书",
            content_markers: &["article", "_2rhmJa"],
            title_markers: &["_1RuRku", "title"],
            author_markers: &["name"],
        }
    } else {
        return None;
    };
    Some(rule)
}

/// Inner HTML of the element whose opening tag contains
/// `marker`, balancing nested tags of the same name. `None` when
/// the marker is absent or the element never closes (truncated
/// page) — callers fall back to the generic extractor.
fn element_inner_html<'a>(html: &'a str, marker: &str) -> Option<&'a str> {
    let at = html.find(marker)?;
    let tag_start = html[..at].rfind('<')?;
    let name: String = html[tag_start + 1..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    let open_end = html[at..].find('>')? + at + 1;
    if html[tag_start..open_end].ends_with("/>") {
        return Some("");
    }
    let lower = html.to_ascii_lowercase();
    let open_pat = format!("<{name}");
    let close_pat = format!("</{name}");
    let mut depth = 1usize;
    let mut pos = open_end;
    loop {
        let next_open = lower[pos..].find(&open_pat).map(|i| i + pos);
        let next_close = lower[pos..].find(&close_pat).map(|i| i + pos)?;
        // `<divx` is not a nested `<div>`: require a tag boundary.
        let boundary = |at: usize, pat: &str| {
            lower[at + pat.len()..]
                .chars()
                .next()
                .is_none_or(|c| matches!(c, '>' | ' ' | '\t' | '\n' | '/'))
        };
        if let Some(open_at) = next_open.filter(|at| *at < next_close && boundary(*at, &open_pat)) {
            depth += 1;
            pos = open_at + open_pat.len();
        } else if boundary(next_close, &close_pat) {
            depth -= 1;
            if depth == 0 {
                return Some(&html[open_end..next_close]);
            }
            pos = next_close + close_pat.len();
        } else {
            pos = next_close + close_pat.len();
        }
    }
}

/// Visible text of a small HTML fragment (title/author markers).
fn fragment_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&decode_entities(&rest[..open]));
        out.push(' ');
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        rest = &rest[open + close + 1..];
    }
    out.push_str(&decode_entities(rest));
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `<meta property/name=key content=...>` value, either order.
fn meta_content(html: &str, key: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut search = 0;
    while let Some(at) = lower[search..].find("<meta") {
        let at = search + at;
        let end = html[at..].find('>').map(|i| i + at)?;
        let tag = &html[at..end];
        let tag_lower = tag.to_ascii_lowercase();
        if (tag_lower.contains(&format!("\"{}\"", key.to_ascii_lowercase()))
            || tag_lower.contains(&format!("'{}'", key.to_ascii_lowercase())))
            && let Some(content) = attr_value(tag, "content")
        {
            let content = content.trim().to_owned();
            if !content.is_empty() {
                return Some(content);
            }
        }
        search = end + 1;
    }
    None
}

/// Why a fetched page is probably not the article (login wall,
/// paywall, captcha, app-only shell). Only reported when the
/// extracted body is also short, so an article *about* logging
/// in still clips. The UI then offers the paste fallback instead
/// of saving a login page as a note.
pub fn clip_blocked_reason(html: &str, markdown: &str) -> Option<&'static str> {
    if markdown.chars().count() >= 300 {
        return None;
    }
    const WALLS: &[(&str, &str)] = &[
        ("环境异常", "微信提示环境异常，要在微信里打开验证后才能看"),
        (
            "请在微信客户端打开",
            "这篇要在微信客户端里打开，网页版拿不到正文",
        ),
        ("登录后查看", "这个页面要登录后才能看全文"),
        ("请先登录", "这个页面要登录后才能看全文"),
        ("登录后继续", "这个页面要登录后才能看全文"),
        ("付费内容", "这是付费内容，剪藏不会绕过付费墙"),
        ("开通会员", "全文要会员才能看，剪藏不会绕过付费墙"),
        ("购买后阅读", "这是付费内容，剪藏不会绕过付费墙"),
        ("安全验证", "网站弹了安全验证（验证码），自动抓取过不去"),
        (
            "完成验证后继续",
            "网站弹了安全验证（验证码），自动抓取过不去",
        ),
        ("打开小红书", "小红书网页版常常只给壳，正文要在 App 里看"),
        ("打开微博", "微博网页版常常只给壳，正文要在 App 里看"),
        ("打开知乎", "知乎网页版常常只给壳，正文要在 App 里看"),
    ];
    WALLS
        .iter()
        .find(|(marker, _)| html.contains(marker))
        .map(|(_, reason)| *reason)
}

/// Paste fallback: the user copied the article in their own
/// browser (where they are already logged in) and pastes it
/// here. HTML pastes go through the same extractor; plain text
/// becomes paragraphs, first short line as the title. Nothing
/// is fetched and no credentials are involved.
pub fn clip_from_pasted(pasted: &str, source_url: &str) -> ClippedPage {
    let trimmed = pasted.trim();
    let lower = trimmed.to_ascii_lowercase();
    let looks_html = [
        "<html", "<article", "<div", "<p>", "<p ", "<section", "<main",
    ]
    .iter()
    .any(|marker| lower.contains(marker));
    if looks_html {
        let mut page = html_to_markdown(trimmed, source_url);
        if page.site_name.is_empty() {
            page.site_name = clip_site_rule(source_url)
                .map(|rule| rule.site_name.to_owned())
                .unwrap_or_default();
        }
        return page;
    }
    let mut lines = trimmed.lines();
    let first = lines.next().unwrap_or_default().trim();
    let (title, body) = if first.chars().count() <= 80 && trimmed.contains('\n') {
        (
            first.trim_start_matches('#').trim().to_owned(),
            lines.collect::<Vec<_>>().join("\n"),
        )
    } else {
        (String::new(), trimmed.to_owned())
    };
    let markdown = body
        .split("\n\n")
        .map(|para| para.trim().replace('\n', "  \n"))
        .filter(|para| !para.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    ClippedPage {
        title,
        markdown,
        author: String::new(),
        site_name: clip_site_rule(source_url)
            .map(|rule| rule.site_name.to_owned())
            .unwrap_or_default(),
    }
}

/// Converts fetched HTML to Markdown: drops script/style/nav/
/// header/footer/aside/form noise, keeps headings, paragraphs,
/// lists, quotes, code, links (resolved absolute), images, tables
/// (as pipe rows) and emphasis. Deliberately a readable-article
/// extractor, not a full DOM: pages that render only via JS clip
/// to whatever static HTML they ship, and the guide says so.
pub fn html_to_markdown(html: &str, base_url: &str) -> ClippedPage {
    const SKIP: &[&str] = &[
        "script", "style", "noscript", "nav", "header", "footer", "aside", "form", "svg", "iframe",
        "button", "select", "textarea", "input",
    ];
    // Narrow to the article body first: a known site's content
    // element, else <article>/<main> when it carries real text.
    // Title/author/meta still read from the full page below.
    let rule = clip_site_rule(base_url);
    let mut body_html: &str = html;
    if let Some(rule) = &rule {
        for marker in rule.content_markers {
            if let Some(inner) = element_inner_html(html, marker)
                && fragment_text(inner).chars().count() >= 20
            {
                body_html = inner;
                break;
            }
        }
    }
    if std::ptr::eq(body_html, html) {
        for marker in ["<article", "<main"] {
            if let Some(inner) = element_inner_html(html, marker)
                && fragment_text(inner).chars().count() >= 200
            {
                body_html = inner;
                break;
            }
        }
    }
    let mut title = String::new();
    let mut out = String::new();
    let mut skip_depth = 0usize;
    let mut skip_tag = String::new();
    let mut in_title = false;
    let mut in_pre = false;
    let mut list_stack: Vec<bool> = Vec::new(); // true = ordered
    let mut ordered_counters: Vec<usize> = Vec::new();
    let mut link_href: Option<String> = None;
    let mut rest = body_html;
    let push_block = |out: &mut String| {
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push_str("\n\n");
        }
    };
    while let Some(open) = rest.find('<') {
        let text = &rest[..open];
        if in_title {
            title.push_str(&decode_entities(text));
        } else if skip_depth == 0 && !text.trim().is_empty() {
            if in_pre {
                out.push_str(&decode_entities(text));
            } else {
                let decoded = decode_entities(text);
                let collapsed: String = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
                if !collapsed.is_empty() {
                    if !out.is_empty() && !out.ends_with(['\n', ' ', '(', '[', '*', '`', '>']) {
                        out.push(' ');
                    }
                    out.push_str(&collapsed);
                }
            }
        }
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let raw_tag = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let closing = raw_tag.starts_with('/');
        let name: String = raw_tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if name.is_empty() || raw_tag.starts_with('!') {
            continue;
        }
        if name == "title" {
            in_title = !closing;
            continue;
        }
        // Noise subtrees: skip tags, plus div/section blocks
        // whose class/id says navigation, ads, recommendations,
        // comments, share bars or login prompts. Depth counts
        // nested tags of the same name as the skip root.
        const NOISE: &[&str] = &[
            "nav",
            "sidebar",
            "side-bar",
            "recommend",
            "related",
            "comment",
            "advert",
            "ad-",
            "-ad",
            "banner",
            "share",
            "toolbar",
            "breadcrumb",
            "pagination",
            "login",
            "signup",
            "popup",
            "modal",
            "cookie",
            "footer",
            "header",
            "menu",
            "hot-list",
            "rank",
            "follow",
            "download-app",
            "app-guide",
        ];
        let noise_block = !closing && matches!(name.as_str(), "div" | "section" | "ul" | "ol") && {
            let ident = format!(
                "{} {}",
                attr_value(raw_tag, "class").unwrap_or_default(),
                attr_value(raw_tag, "id").unwrap_or_default()
            )
            .to_ascii_lowercase();
            NOISE.iter().any(|word| ident.contains(word))
        };
        if skip_depth > 0 {
            if name == skip_tag {
                if closing {
                    skip_depth -= 1;
                } else if !raw_tag.ends_with('/') {
                    skip_depth += 1;
                }
            }
            continue;
        }
        if (SKIP.contains(&name.as_str()) || noise_block) && !closing {
            if !raw_tag.ends_with('/') && name != "input" {
                skip_depth = 1;
                skip_tag = name.clone();
            }
            continue;
        }
        if SKIP.contains(&name.as_str()) {
            continue;
        }
        match (name.as_str(), closing) {
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                push_block(&mut out);
                let level = name[1..].parse::<usize>().unwrap_or(2);
                out.push_str(&"#".repeat(level));
                out.push(' ');
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => push_block(&mut out),
            ("p" | "div" | "section" | "article" | "main" | "figure" | "figcaption", _) => {
                push_block(&mut out)
            }
            ("br", false) => out.push_str("  \n"),
            ("hr", false) => {
                push_block(&mut out);
                out.push_str("---");
                push_block(&mut out);
            }
            ("ul", false) => {
                push_block(&mut out);
                list_stack.push(false);
                ordered_counters.push(0);
            }
            ("ol", false) => {
                push_block(&mut out);
                list_stack.push(true);
                ordered_counters.push(0);
            }
            ("ul" | "ol", true) => {
                list_stack.pop();
                ordered_counters.pop();
                push_block(&mut out);
            }
            ("li", false) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                let indent = "  ".repeat(list_stack.len().saturating_sub(1));
                if list_stack.last() == Some(&true) {
                    if let Some(counter) = ordered_counters.last_mut() {
                        *counter += 1;
                        out.push_str(&format!("{indent}{}. ", *counter));
                    }
                } else {
                    out.push_str(&format!("{indent}- "));
                }
            }
            ("blockquote", false) => {
                push_block(&mut out);
                out.push_str("> ");
            }
            ("blockquote", true) => push_block(&mut out),
            ("pre", false) => {
                push_block(&mut out);
                out.push_str("```\n");
                in_pre = true;
            }
            ("pre", true) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("```");
                in_pre = false;
                push_block(&mut out);
            }
            ("code", false) if !in_pre => out.push('`'),
            ("code", true) if !in_pre => out.push('`'),
            ("strong" | "b", _) => out.push_str("**"),
            ("em" | "i", _) => out.push('*'),
            ("a", false) => {
                link_href = attr_value(raw_tag, "href")
                    .filter(|href| {
                        let lower = href.to_ascii_lowercase();
                        !lower.starts_with("javascript:") && !href.starts_with('#')
                    })
                    .map(|href| resolve_url(base_url, &href));
                if link_href.is_some() {
                    out.push('[');
                }
            }
            ("a", true) => {
                if let Some(href) = link_href.take() {
                    out.push_str(&format!("]({href})"));
                }
            }
            ("img", false) => {
                // Lazy-loaded images keep the real URL in
                // data-src & friends (WeChat, Zhihu, Bilibili).
                let src = [
                    "src",
                    "data-src",
                    "data-original",
                    "data-lazy-src",
                    "data-url",
                ]
                .iter()
                .find_map(|attr| attr_value(raw_tag, attr))
                .filter(|src| !src.is_empty() && !src.to_ascii_lowercase().starts_with("data:"))
                .or_else(|| {
                    attr_value(raw_tag, "srcset").and_then(|set| {
                        set.split(',')
                            .next()
                            .and_then(|first| first.split_whitespace().next())
                            .map(str::to_owned)
                    })
                });
                if let Some(src) = src {
                    let alt = attr_value(raw_tag, "alt").unwrap_or_default();
                    push_block(&mut out);
                    out.push_str(&format!("![{alt}]({})", resolve_url(base_url, &src)));
                    push_block(&mut out);
                }
            }
            ("tr", false) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("| ");
            }
            ("tr", true) => out.push_str(" |"),
            ("td" | "th", true) => out.push_str(" | "),
            _ => {}
        }
    }
    let mut title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty()
        && let Some(rule) = &rule
    {
        for marker in rule.title_markers {
            if let Some(inner) = element_inner_html(html, marker) {
                title = fragment_text(inner);
                if !title.is_empty() {
                    break;
                }
            }
        }
    }
    if title.is_empty() {
        title = meta_content(html, "og:title")
            .or_else(|| meta_content(html, "twitter:title"))
            .unwrap_or_default();
    }
    let mut author = String::new();
    if let Some(rule) = &rule {
        for marker in rule.author_markers {
            if let Some(inner) = element_inner_html(html, marker) {
                author = fragment_text(inner);
                if !author.is_empty() && author.chars().count() <= 60 {
                    break;
                }
                author.clear();
            }
        }
    }
    if author.is_empty() {
        author = meta_content(html, "author").unwrap_or_default();
    }
    let site_name = rule
        .as_ref()
        .map(|rule| rule.site_name.to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| meta_content(html, "og:site_name"))
        .unwrap_or_default();
    // Collapse 3+ blank lines and trim trailing spaces per line.
    let mut markdown = String::new();
    let mut blank_run = 0;
    for line in out.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !markdown.is_empty() {
                markdown.push('\n');
            }
        } else {
            blank_run = 0;
            markdown.push_str(line);
            markdown.push('\n');
        }
    }
    let markdown = markdown.trim().to_owned();
    ClippedPage {
        title: if title.is_empty() {
            markdown
                .lines()
                .find_map(|line| line.strip_prefix("# "))
                .unwrap_or_default()
                .to_owned()
        } else {
            title
        },
        markdown,
        author,
        site_name,
    }
}

/// File name for a clip: sanitized title (or host) + date.
pub fn clip_file_name(title: &str, url: &str, day: i64) -> String {
    let mut name: String = title
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        name = url
            .split("://")
            .nth(1)
            .and_then(|rest| rest.split('/').next())
            .unwrap_or("clip")
            .to_owned();
    }
    let name: String = name.chars().take(60).collect();
    format!("{}-{}.md", name.trim(), format_date(day))
}

/// Full note body for a clip, with source front matter.
pub fn clip_note(page: &ClippedPage, url: &str, day: i64) -> String {
    let title = if page.title.is_empty() {
        t_title_fallback(url)
    } else {
        page.title.clone()
    };
    let mut front = format!("---\nsource: {url}\nclipped: {}\n", format_date(day));
    if !page.author.is_empty() {
        front.push_str(&format!("author: {}\n", page.author.replace('\n', " ")));
    }
    if !page.site_name.is_empty() {
        front.push_str(&format!("site: {}\n", page.site_name.replace('\n', " ")));
    }
    format!("{front}---\n\n# {title}\n\n{}\n", page.markdown)
}

fn t_title_fallback(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or("clip")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_round_trip_and_weekday() {
        for (y, m, d) in [(1970, 1, 1), (2026, 12, 31), (2024, 2, 29), (2000, 3, 1)] {
            assert_eq!(civil_from_days(days_from_civil(y, m, d)), (y, m, d));
        }
        assert_eq!(weekday_mon0(days_from_civil(2026, 12, 31)), 3); // Thursday
        assert_eq!(parse_date("2026-02-31"), None);
        assert_eq!(
            parse_date("2026-12-31"),
            Some(days_from_civil(2026, 12, 31))
        );
        assert_eq!(format_date(days_from_civil(2027, 1, 5)), "2027-01-05");
        // UTC+8: 2026-12-31 20:00 UTC is already Jan 1 locally.
        let secs = days_from_civil(2026, 12, 31) * 86_400 + 20 * 3600;
        assert_eq!(local_day(secs, 8 * 3600), days_from_civil(2027, 1, 1));
    }

    #[test]
    fn month_grid_shape() {
        let grid = month_grid(2026, 12);
        let days: Vec<i64> = grid.iter().flatten().flatten().copied().collect();
        assert_eq!(days.len(), 31);
        assert_eq!(days[0], days_from_civil(2026, 12, 1));
        assert_eq!(*days.last().unwrap(), days_from_civil(2026, 12, 31));
    }

    #[test]
    fn stats_streak_and_estimates() {
        let today = days_from_civil(2026, 12, 31);
        let mut stats = WritingStats::default();
        stats.record_words(today - 2, 100);
        stats.record_words(today - 1, 50);
        stats.record_pomodoro(today - 1);
        assert_eq!(stats.streak(today), 2);
        stats.record_words(today, 10);
        assert_eq!(stats.streak(today), 3);
        assert_eq!(stats.total_words(), 160);
        let estimates = BTreeMap::from([(today, 9999), (today - 5, 300)]);
        let merged = stats.with_estimates(&estimates);
        assert_eq!(merged.stat(today).words, 10); // recorded wins
        assert_eq!(merged.stat(today - 5).words, 300);
    }

    #[test]
    fn heat_levels_and_columns() {
        assert_eq!(heat_level(0, 100), 0);
        assert_eq!(heat_level(10, 100), 1);
        assert_eq!(heat_level(40, 100), 2);
        assert_eq!(heat_level(70, 100), 3);
        assert_eq!(heat_level(100, 100), 4);
        let today = days_from_civil(2026, 12, 31); // Thursday
        let columns = heatmap_columns(today, 53);
        assert_eq!(columns.len(), 53);
        assert_eq!(columns[52][3], today);
        assert_eq!(weekday_mon0(columns[0][0]), 0);
    }

    #[test]
    fn word_chart_series_and_summary() {
        let today = days_from_civil(2026, 12, 31);
        let mut stats = WritingStats::default();
        stats.record_words(today, 300);
        stats.record_words(today - 2, 100);
        stats.record_words(today - 40, 9999); // outside the window
        let series = chart_series(&stats, today, 7);
        assert_eq!(series.len(), 7);
        assert_eq!(series[6].day, today);
        assert_eq!(series[6].words, 300);
        assert_eq!(series[5].words, 0); // gap day kept as a zero bar
        assert_eq!(series[4].words, 100);
        let summary = chart_summary(&series);
        assert_eq!(summary.total, 400);
        assert_eq!(summary.daily_average, 57);
        assert_eq!(summary.active_average, 200);
        assert_eq!(summary.active_days, 2);
        assert_eq!(summary.best_day, Some(today));
        assert_eq!(summary.best_words, 300);
        assert_eq!(chart_series(&stats, today, 0).len(), 1);
        assert_eq!(chart_series(&stats, today, 9999).len(), 366);
        assert_eq!(bar_fraction(0, 300), 0.0);
        assert_eq!(bar_fraction(300, 300), 1.0);
        assert!(bar_fraction(1, 100_000) >= 0.04);
        assert_eq!(chart_summary(&[]), ChartSummary::default());
    }

    #[test]
    fn pomodoro_cycle() {
        let mut pomo = Pomodoro::new(PomodoroConfig {
            focus_min: 1,
            short_break_min: 1,
            long_break_min: 2,
            long_every: 2,
        });
        assert_eq!(pomo.remaining_label(), "01:00");
        assert_eq!(pomo.tick(10), None); // not running
        pomo.start();
        assert_eq!(pomo.tick(59), None);
        assert_eq!(pomo.tick(1), Some(PomodoroEvent::FocusDone));
        assert_eq!(pomo.phase, PomodoroPhase::ShortBreak);
        assert!(pomo.running); // break auto-runs
        assert_eq!(pomo.tick(60), Some(PomodoroEvent::BreakDone));
        assert!(!pomo.running); // focus waits for the user
        pomo.start();
        assert_eq!(pomo.tick(60), Some(PomodoroEvent::FocusDone));
        assert_eq!(pomo.phase, PomodoroPhase::LongBreak); // 2nd focus
        pomo.reset();
        assert_eq!(pomo.completed_focus, 0);
        assert_eq!(pomo.phase, PomodoroPhase::Focus);
    }

    #[test]
    fn tags_parse_rules() {
        let text = "# 标题不是标签\n正文 #工作 #工作/周报 #2026 #a1，#中文标签。\n`#代码里` [x](#锚点) http://a.b/#frag\n```\n#围栏里\n```\n尾 #end-";
        assert_eq!(
            parse_tags(text),
            vec!["工作", "工作/周报", "a1", "中文标签", "end"]
        );
        assert!(has_tag(text, "工作"));
        assert!(has_tag("#工作/周报", "工作"));
        assert!(!has_tag("#工作狂", "工作"));
        assert_eq!(normalize_tag(" #工作/周报 "), "工作/周报");
        let counts = tag_counts(["#a #b", "#a", "#b #b #c"]);
        assert_eq!(
            counts,
            vec![("a".into(), 2), ("b".into(), 2), ("c".into(), 1)]
        );
    }

    #[test]
    fn clip_html_to_markdown() {
        let html = r#"<html><head><title>示例 &amp; 文章</title><style>x{}</style></head>
        <body><nav>导航噪音</nav><article><h1>标题</h1><p>第一段 <strong>粗</strong> 与 <a href="/a/b">链接</a>。</p>
        <ul><li>一</li><li>二</li></ul><img src="pic.png" alt="图">
        <script>alert(1)</script><pre>code &lt;x&gt;</pre></article><footer>页脚</footer></body></html>"#;
        let page = html_to_markdown(html, "https://example.com/post/1");
        assert_eq!(page.title, "示例 & 文章");
        assert!(page.markdown.contains("# 标题"));
        assert!(page.markdown.contains("**粗**"));
        assert!(page.markdown.contains("[链接](https://example.com/a/b)"));
        assert!(page.markdown.contains("- 一"));
        assert!(
            page.markdown
                .contains("![图](https://example.com/post/pic.png)")
        );
        assert!(page.markdown.contains("code <x>"));
        assert!(!page.markdown.contains("导航噪音"));
        assert!(!page.markdown.contains("alert"));
        assert!(!page.markdown.contains("页脚"));
    }

    #[test]
    fn clip_site_rules_and_paste_fallback() {
        let wechat = r#"<html><head><title></title></head><body>
        <div class="rich_media"><h1 id="activity-name">公众号文章</h1>
        <span id="js_name">某公众号</span>
        <div id="js_content"><p>正文第一段，内容足够长足够长足够长足够长。</p>
        <p><img data-src="https://mmbiz.qpic.cn/x.jpg" alt="配图"></p>
        <div class="recommend">推荐阅读噪音</div><p>正文第二段。</p></div>
        <div class="rich_media_tool">点赞在看噪音</div></div></body></html>"#;
        let page = html_to_markdown(wechat, "https://mp.weixin.qq.com/s/abc");
        assert_eq!(page.title, "公众号文章");
        assert_eq!(page.author, "某公众号");
        assert_eq!(page.site_name, "微信公众号");
        assert!(page.markdown.contains("正文第一段"));
        assert!(
            page.markdown
                .contains("![配图](https://mmbiz.qpic.cn/x.jpg)")
        );
        assert!(!page.markdown.contains("推荐阅读噪音"));
        assert!(!page.markdown.contains("点赞在看噪音"));
        let zhihu = r#"<body><div class="AppHeader">顶栏噪音</div>
        <h1 class="Post-Title">知乎标题</h1>
        <div class="RichText ztext"><p>知乎正文段落，写得足够长足够长足够长。</p></div>
        <div class="Comments">评论噪音</div></body>"#;
        let page = html_to_markdown(zhihu, "https://zhuanlan.zhihu.com/p/1");
        assert_eq!(page.site_name, "知乎");
        assert!(page.markdown.contains("知乎正文段落"));
        assert!(!page.markdown.contains("评论噪音"));
        assert!(clip_site_rule("https://www.bilibili.com/read/cv1").is_some());
        assert!(clip_site_rule("https://www.xiaohongshu.com/explore/1").is_some());
        assert!(clip_site_rule("https://weibo.com/1/abc").is_some());
        assert!(clip_site_rule("https://example.com/a").is_none());
        // Login wall + short body -> reason; long body -> none.
        assert!(clip_blocked_reason("<p>登录后查看全文</p>", "短").is_some());
        assert!(clip_blocked_reason("<p>登录后查看</p>", &"长".repeat(400)).is_none());
        // Paste fallback: plain text and HTML.
        let page = clip_from_pasted("我的标题\n\n第一段。\n\n第二段。", "https://x.y/a");
        assert_eq!(page.title, "我的标题");
        assert!(page.markdown.contains("第一段。"));
        let page = clip_from_pasted(
            "<article><h1>粘贴标题</h1><p>粘贴正文段落。</p></article>",
            "https://mp.weixin.qq.com/s/abc",
        );
        assert!(page.markdown.contains("粘贴正文段落"));
        assert_eq!(page.site_name, "微信公众号");
        let note = clip_note(
            &page,
            "https://mp.weixin.qq.com/s/abc",
            days_from_civil(2026, 12, 31),
        );
        assert!(note.contains("site: 微信公众号"));
    }

    #[test]
    fn clip_url_and_names() {
        assert!(validate_clip_url("https://example.com/a").is_some());
        assert!(validate_clip_url("file:///etc/passwd").is_none());
        assert!(validate_clip_url("javascript:alert(1)").is_none());
        assert_eq!(
            resolve_url("https://a.b/x/y.html", "../z.png"),
            "https://a.b/z.png"
        );
        assert_eq!(
            clip_file_name("a/b:c", "https://x.y/", days_from_civil(2026, 12, 31)),
            "a b c-2026-12-31.md"
        );
    }
}
