//! ABC notation parser (abcnotation.com standard, the common
//! subset): headers X/T/C/M/L/Q/K/V/W, notes with accidentals,
//! octaves, durations, broken rhythm, tuplets, grace notes,
//! chords, chord symbols, lyrics, barlines, repeats with
//! first/second endings, multiple voices, inline fields.
//! Constructs outside the subset are diagnosed, never silently
//! mis-played.

use std::collections::HashMap;

use super::{Event, EventKind, Pitch, Repeat, Score, ScoreKind, Support, key_alter};

struct VoiceState {
    cursor: f64,
    bar: usize,
    /// Accidentals applied earlier in the current bar:
    /// (step, octave) -> alter.
    bar_alters: HashMap<(char, i32), i8>,
}

impl VoiceState {
    fn new() -> VoiceState {
        VoiceState {
            cursor: 0.0,
            bar: 0,
            bar_alters: HashMap::new(),
        }
    }
}

struct Parser {
    score: Score,
    voices: HashMap<u8, VoiceState>,
    voice: u8,
    seen_key: bool,
    tune_count: usize,
    /// Pending broken-rhythm factor for the next note.
    next_factor: f64,
    /// Tuplet: (notes remaining, factor).
    tuplet: (usize, f64),
    pending_chord_symbol: Option<String>,
    pending_volta: Option<u8>,
    repeat_start: f64,
    in_repeat: bool,
    lyrics: Vec<String>,
    unit_explicit: bool,
}

pub fn parse_abc(source: &str) -> Score {
    // ABC blocks sometimes carry a guitar tab instead (the user
    // pasted tab into an abc fence): delegate, and say so.
    if super::tab_gongche::looks_like_tab(source) {
        let mut score = super::tab_gongche::parse_tab(source);
        score.kind = ScoreKind::Tab;
        score
            .diagnostics
            .insert(0, "abc 代码块里是六线谱，已按吉他谱渲染".to_owned());
        return score;
    }
    if super::tab_gongche::looks_like_gongche(source) {
        let mut score = super::tab_gongche::parse_gongche(source);
        score
            .diagnostics
            .insert(0, "abc 代码块里是工尺谱字符，已按工尺谱渲染".to_owned());
        return score;
    }
    let mut parser = Parser {
        score: Score::default(),
        voices: HashMap::new(),
        voice: 0,
        seen_key: false,
        tune_count: 0,
        next_factor: 1.0,
        tuplet: (0, 1.0),
        pending_chord_symbol: None,
        pending_volta: None,
        repeat_start: 0.0,
        in_repeat: false,
        lyrics: Vec::new(),
        unit_explicit: false,
    };
    parser.voices.insert(0, VoiceState::new());
    for raw_line in source.lines() {
        parser.line(raw_line);
    }
    parser.finish()
}

impl Parser {
    fn voice_state(&mut self) -> &mut VoiceState {
        self.voices
            .entry(self.voice)
            .or_insert_with(VoiceState::new)
    }

    fn line(&mut self, raw: &str) {
        let line = strip_comment(raw);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(directive) = trimmed.strip_prefix("%%") {
            let directive = directive.trim();
            if directive.starts_with("score") || directive.starts_with("staves") {
                self.score.diagnostics.push(format!(
                    "%%{directive} 多谱表排版未实现，按单谱表多声部渲染"
                ));
            }
            return;
        }
        // Field line: single letter + ':' (headers and body fields).
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let field = bytes[0] as char;
            let value = trimmed[2..].trim();
            if self.field(field, value) {
                return;
            }
        }
        self.music_line(trimmed);
    }

    /// Returns true when the line was a field (not music).
    fn field(&mut self, field: char, value: &str) -> bool {
        match field {
            'X' => {
                self.tune_count += 1;
                if self.tune_count > 1 {
                    self.score
                        .diagnostics
                        .push("一个代码块里有多首曲子（多个 X:），只渲染第一首".to_owned());
                }
                true
            }
            'T' => {
                if self.score.title.is_empty() {
                    self.score.title = value.to_owned();
                } else {
                    self.score.title.push(' ');
                    self.score.title.push_str(value);
                }
                true
            }
            'C' => {
                if self.score.composer.is_empty() {
                    self.score.composer = value.to_owned();
                }
                true
            }
            'M' => {
                self.set_meter(value);
                true
            }
            'L' => {
                if let Some(unit) = parse_fraction(value) {
                    self.score.unit_beats = unit * 4.0;
                    self.unit_explicit = true;
                }
                true
            }
            'Q' => {
                if let Some(bpm) = parse_tempo(value) {
                    self.score.tempo_bpm = bpm;
                }
                true
            }
            'K' => {
                self.set_key(value);
                self.seen_key = true;
                true
            }
            'V' => {
                self.set_voice(value);
                true
            }
            'W' => true, // trailing lyrics block: display only, skipped
            'w' => {
                for syllable in value.split([' ', '\t']) {
                    for part in syllable.split('-') {
                        if !part.is_empty() {
                            self.lyrics.push(part.to_owned());
                        }
                    }
                }
                true
            }
            // Known informational fields: origin, rhythm, book,
            // discography, file, group, history, notes, parts,
            // source, transcription, area, author, etc.
            'O' | 'R' | 'B' | 'D' | 'F' | 'G' | 'H' | 'N' | 'P' | 'S' | 'Z' | 'A' | 'I' | 'U'
            | 'r' => true,
            _ => false,
        }
    }

    fn set_meter(&mut self, value: &str) {
        let value = value.trim();
        let (meter, label) = match value {
            "C" => ((4, 4), "C".to_owned()),
            "C|" => ((2, 2), "C|".to_owned()),
            "none" | "None" => ((0, 0), String::new()),
            _ => {
                // (2+3)/8 style additive meters sum the numerator.
                if let Some((num, den)) = value.split_once('/') {
                    let numerator: u32 = num
                        .trim_matches(['(', ')'])
                        .split('+')
                        .filter_map(|part| part.trim().parse::<u32>().ok())
                        .sum();
                    let denominator = den.trim().parse::<u32>().unwrap_or(4);
                    if numerator > 0 && denominator > 0 {
                        (
                            (numerator.min(32) as u8, denominator.min(32) as u8),
                            value.to_owned(),
                        )
                    } else {
                        ((4, 4), value.to_owned())
                    }
                } else {
                    ((4, 4), value.to_owned())
                }
            }
        };
        self.score.meter = meter;
        self.score.meter_label = label;
        if !self.unit_explicit {
            // ABC default unit length: 1/16 for short meters,
            // otherwise 1/8.
            let meter_value = if meter.1 == 0 {
                1.0
            } else {
                f64::from(meter.0) / f64::from(meter.1)
            };
            self.score.unit_beats = if meter_value < 0.75 { 0.25 } else { 0.5 };
        }
    }

    fn set_key(&mut self, value: &str) {
        let (label, fifths) = parse_key(value);
        self.score.key_label = label;
        self.score.fifths = fifths;
        for state in self.voices.values_mut() {
            state.bar_alters.clear();
        }
    }

    fn set_voice(&mut self, value: &str) {
        // V:2 or V:2 clef=bass name="..." — only the id matters;
        // non-treble clefs are diagnosed once.
        let id = value
            .split_whitespace()
            .next()
            .and_then(|token| token.parse::<u8>().ok())
            .map(|id| id.saturating_sub(1))
            .unwrap_or_else(|| {
                // Named voice: hash the name to a small id.
                let name = value.split_whitespace().next().unwrap_or("");
                (name.bytes().fold(0u32, |acc, b| acc + u32::from(b)) % 8) as u8
            });
        if value.contains("clef=bass")
            || value.contains("clef=alto")
            || value.contains("clef=tenor")
        {
            self.score
                .diagnostics
                .push("低音/中音谱号声部按高音谱表位置绘制（音高播放正确）".to_owned());
        }
        self.voice = id;
        self.voice_state();
    }

    fn music_line(&mut self, line: &str) {
        if self.tune_count > 1 {
            return; // only the first tune (diagnosed at X:)
        }
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0usize;
        while i < chars.len() {
            let c = chars[i];
            match c {
                ' ' | '\t' | '`' | ')' => i += 1,
                '(' => {
                    // Tuplet (3, (3:2, (3:2:4 — otherwise a slur.
                    if chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
                        let mut j = i + 1;
                        let read = |chars: &[char], at: &mut usize| -> usize {
                            let mut value = 0usize;
                            while let Some(d) = chars.get(*at).and_then(|c| c.to_digit(10)) {
                                value = value * 10 + d as usize;
                                *at += 1;
                            }
                            value
                        };
                        let count = read(&chars, &mut j);
                        let mut in_time = match count {
                            2 => 3,
                            3 => 2,
                            4 => 3,
                            6 => 4,
                            7 => 4,
                            8 => 6,
                            9 => 6,
                            _ => count.saturating_sub(1).max(1),
                        };
                        let mut notes = count;
                        if chars.get(j) == Some(&':') {
                            j += 1;
                            let value = read(&chars, &mut j);
                            if value > 0 {
                                in_time = value;
                            }
                            if chars.get(j) == Some(&':') {
                                j += 1;
                                let value = read(&chars, &mut j);
                                if value > 0 {
                                    notes = value;
                                }
                            }
                        }
                        if count > 0 {
                            self.tuplet = (notes, in_time as f64 / count as f64);
                        }
                        i = j;
                    } else {
                        i += 1;
                    }
                }
                '"' => {
                    // Chord symbol "G" or annotation "^text".
                    let start = i + 1;
                    let mut end = start;
                    while end < chars.len() && chars[end] != '"' {
                        end += 1;
                    }
                    let text: String = chars[start..end].iter().collect();
                    if !text.starts_with(['^', '_', '<', '>', '@']) {
                        self.pending_chord_symbol = Some(text);
                    }
                    i = end + 1;
                }
                '!' | '+' => {
                    // Decoration !trill! / +fermata+: skip to close.
                    let mut end = i + 1;
                    while end < chars.len() && chars[end] != c {
                        end += 1;
                    }
                    i = (end + 1).min(chars.len());
                }
                '.' | '~' | 'H' | 'L' | 'M' | 'O' | 'P' | 'S' | 'T' | 'u' | 'v' => {
                    // Staccato / roll / breath / bow decorations.
                    i += 1;
                }
                '{' => {
                    // Grace notes: short, do not advance the cursor.
                    let mut end = i + 1;
                    let mut depth = 1;
                    while end < chars.len() && depth > 0 {
                        match chars[end] {
                            '{' => depth += 1,
                            '}' => depth -= 1,
                            _ => {}
                        }
                        end += 1;
                    }
                    let inner: String = chars[i + 1..end.saturating_sub(1)].iter().collect();
                    self.grace_notes(&inner);
                    i = end;
                }
                '[' => {
                    i = self.bracket(&chars, i);
                }
                '|' | ':' => {
                    i = self.barline(&chars, i);
                }
                '>' | '<' => {
                    // Broken rhythm: count repeats for >> etc.
                    let mut count = 0usize;
                    while i < chars.len() && chars[i] == c {
                        count += 1;
                        i += 1;
                    }
                    self.broken_rhythm(c == '>', count);
                }
                '-' => {
                    // Tie from the previous note (also written
                    // directly after the note; handled there too).
                    if let Some(last) = self.score.events.last_mut() {
                        last.tie_start = true;
                    }
                    i += 1;
                }
                'z' | 'x' | 'Z' | 'X' | 'y' => {
                    let (dur, next) = self.duration(&chars, i + 1);
                    let dur = if c == 'Z' || c == 'X' {
                        self.score.bar_beats()
                    } else if c == 'y' {
                        0.0
                    } else {
                        dur
                    };
                    if dur > 0.0 {
                        self.push_event(EventKind::Rest, dur, false);
                    }
                    i = next;
                }
                '^' | '_' | '=' | 'A'..='G' | 'a'..='g' => {
                    i = self.note(&chars, i);
                }
                '0'..='9' => {
                    // Stray digit (e.g. fingering): skip.
                    i += 1;
                }
                _ => i += 1,
            }
        }
    }

    /// `[` constructs: inline field [K:G], volta [1, barline [|,
    /// chord [CEG]2.
    fn bracket(&mut self, chars: &[char], start: usize) -> usize {
        let next = chars.get(start + 1).copied();
        match next {
            Some('|') => {
                self.bar_break();
                start + 2
            }
            Some(digit @ '1'..='9') => {
                self.pending_volta = Some(digit as u8 - b'0');
                start + 2
            }
            Some(letter) if letter.is_ascii_alphabetic() => {
                // Inline field [K:...] / [M:...] / [Q:...] /
                // [L:...] / [V:2] when a ':' follows the letter.
                if chars.get(start + 2) == Some(&':') {
                    let mut end = start + 3;
                    while end < chars.len() && chars[end] != ']' {
                        end += 1;
                    }
                    let value: String = chars[start + 3..end].iter().collect();
                    self.field(letter, value.trim());
                    return (end + 1).min(chars.len());
                }
                self.chord(chars, start)
            }
            _ => self.chord(chars, start),
        }
    }

    fn chord(&mut self, chars: &[char], start: usize) -> usize {
        let mut i = start + 1;
        let mut pitches = Vec::new();
        while i < chars.len() && chars[i] != ']' {
            if matches!(chars[i], '^' | '_' | '=' | 'A'..='G' | 'a'..='g') {
                let (pitch, next) = self.pitch_at(chars, i);
                if let Some(pitch) = pitch {
                    pitches.push(pitch);
                }
                i = next;
                // Per-note duration inside a chord is ignored
                // (the chord duration after ] wins).
                let (_, after) = self.duration(chars, i);
                i = after;
            } else {
                i += 1;
            }
        }
        i = (i + 1).min(chars.len()); // ]
        let (dur, next) = self.duration(chars, i);
        if !pitches.is_empty() {
            let kind = if pitches.len() == 1 {
                EventKind::Note(pitches.into_iter().next().unwrap())
            } else {
                EventKind::Chord(pitches)
            };
            self.push_event(kind, dur, false);
            self.maybe_tie(chars, next)
        } else {
            next
        }
    }

    fn note(&mut self, chars: &[char], start: usize) -> usize {
        let (pitch, after_pitch) = self.pitch_at(chars, start);
        let Some(pitch) = pitch else {
            return start + 1;
        };
        let (dur, next) = self.duration(chars, after_pitch);
        self.push_event(EventKind::Note(pitch), dur, false);
        self.maybe_tie(chars, next)
    }

    fn maybe_tie(&mut self, chars: &[char], at: usize) -> usize {
        if chars.get(at) == Some(&'-') {
            if let Some(last) = self.score.events.last_mut() {
                last.tie_start = true;
            }
            at + 1
        } else {
            at
        }
    }

    /// Parses accidental + letter + octave marks at `start`.
    fn pitch_at(&mut self, chars: &[char], start: usize) -> (Option<Pitch>, usize) {
        let mut i = start;
        let mut explicit: Option<i8> = None;
        match chars.get(i) {
            Some('^') => {
                if chars.get(i + 1) == Some(&'^') {
                    explicit = Some(2);
                    i += 2;
                } else if chars.get(i + 1) == Some(&'/') {
                    explicit = Some(1); // quarter-tone: nearest semitone
                    i += 2;
                    let _ = chars.get(i).filter(|c| c.is_ascii_digit());
                    if chars.get(i).is_some_and(|c| c.is_ascii_digit()) {
                        i += 1;
                    }
                } else {
                    explicit = Some(1);
                    i += 1;
                }
            }
            Some('_') => {
                if chars.get(i + 1) == Some(&'_') {
                    explicit = Some(-2);
                    i += 2;
                } else {
                    explicit = Some(-1);
                    i += 1;
                }
            }
            Some('=') => {
                explicit = Some(0);
                i += 1;
            }
            _ => {}
        }
        let Some(&letter) = chars.get(i) else {
            return (None, i);
        };
        if !matches!(letter, 'A'..='G' | 'a'..='g') {
            return (None, start + 1);
        }
        i += 1;
        let step = letter.to_ascii_uppercase();
        let mut octave = if letter.is_ascii_uppercase() { 4 } else { 5 };
        while let Some(&mark) = chars.get(i) {
            match mark {
                '\'' => octave += 1,
                ',' => octave -= 1,
                _ => break,
            }
            i += 1;
        }
        let alter = match explicit {
            Some(alter) => {
                self.voice_state().bar_alters.insert((step, octave), alter);
                alter
            }
            None => self
                .voices
                .get(&self.voice)
                .and_then(|state| state.bar_alters.get(&(step, octave)).copied())
                .unwrap_or_else(|| key_alter(self.score.fifths, step)),
        };
        let mut pitch = Pitch::new(step, alter, octave);
        pitch.explicit_alter = explicit;
        (Some(pitch), i)
    }

    /// Duration suffix after a note: `2`, `/2`, `/`, `3/2`, `//`,
    /// dotted `.` after a written duration. Returns beats.
    fn duration(&mut self, chars: &[char], start: usize) -> (f64, usize) {
        let mut i = start;
        let mut denominator: Option<f64> = None;
        let mut slashes = 0usize;
        let read_number = |chars: &[char], at: &mut usize| -> Option<f64> {
            let begin = *at;
            while chars.get(*at).is_some_and(|c| c.is_ascii_digit()) {
                *at += 1;
            }
            if *at > begin {
                chars[begin..*at]
                    .iter()
                    .collect::<String>()
                    .parse::<f64>()
                    .ok()
            } else {
                None
            }
        };
        let numerator = read_number(chars, &mut i);
        while chars.get(i) == Some(&'/') {
            slashes += 1;
            i += 1;
            if let Some(den) = read_number(chars, &mut i) {
                denominator = Some(den);
                break;
            }
        }
        let factor = match (numerator, denominator, slashes) {
            (Some(n), Some(d), _) if d > 0.0 => n / d,
            (Some(n), None, 0) => n,
            (Some(n), None, s) => n / 2f64.powi(s as i32),
            (None, Some(d), _) if d > 0.0 => 1.0 / d,
            (None, None, s) if s > 0 => 1.0 / 2f64.powi(s as i32),
            _ => 1.0,
        };
        let mut beats = self.score.unit_beats * factor;
        // Dotted duration written as `2.` (some ABC dialects).
        if (numerator.is_some() || slashes > 0) && chars.get(i) == Some(&'.') {
            beats *= 1.5;
            i += 1;
        }
        (beats, i)
    }

    fn grace_notes(&mut self, inner: &str) {
        let chars: Vec<char> = inner.chars().collect();
        let mut i = 0usize;
        let mut offset = 0.0;
        while i < chars.len() {
            if matches!(chars[i], '^' | '_' | '=' | 'A'..='G' | 'a'..='g') {
                let (pitch, next) = self.pitch_at(&chars, i);
                if let Some(pitch) = pitch {
                    let (start, bar) = {
                        let state = self.voice_state();
                        (state.cursor + offset, state.bar)
                    };
                    self.score.events.push(Event {
                        start,
                        dur: 0.12,
                        voice: self.voice,
                        bar,
                        kind: EventKind::Note(pitch),
                        tie_start: false,
                        tie_stop: false,
                        grace: true,
                        lyric: None,
                        chord_symbol: None,
                        volta: self.pending_volta,
                    });
                    offset += 0.12;
                }
                i = next;
                let (_, after) = self.duration(&chars, i);
                i = after;
            } else {
                i += 1;
            }
        }
    }

    fn broken_rhythm(&mut self, greater: bool, count: usize) {
        // `>` lengthens the previous note and shortens the next
        // (>> more so); `<` is the mirror. Total time is kept.
        let long = 2.0 - 1.0 / 2f64.powi(count as i32);
        let short = 1.0 / 2f64.powi(count as i32);
        let (prev_factor, next_factor) = if greater {
            (long, short)
        } else {
            (short, long)
        };
        if let Some(last) = self
            .score
            .events
            .iter_mut()
            .rev()
            .find(|event| event.voice == self.voice && !event.grace)
        {
            let delta = last.dur * (prev_factor - 1.0);
            last.dur *= prev_factor;
            self.voice_state().cursor += delta;
        }
        self.next_factor = next_factor;
    }

    /// Barlines and repeats: `|`, `||`, `|]`, `|:`, `:|`, `::`,
    /// `:|:`, `|1`, `:|2`, also bare `:` of `::` handled here.
    fn barline(&mut self, chars: &[char], start: usize) -> usize {
        let mut i = start;
        let mut text = String::new();
        while i < chars.len() && matches!(chars[i], '|' | ':' | ']' | '[') {
            text.push(chars[i]);
            i += 1;
            if text.len() >= 3 {
                break;
            }
        }
        // Volta digit directly after a barline: |1 / :|2
        if let Some(&digit) = chars.get(i)
            && digit.is_ascii_digit()
            && digit != '0'
        {
            self.pending_volta = Some(digit as u8 - b'0');
            i += 1;
        }
        let cursor = self.voice_state().cursor;
        let repeat_end = text.contains(":|") || text == "::" || text.contains(":|:");
        let repeat_start = text.contains("|:") || text == "::" || text.contains(":|:");
        if repeat_end {
            if self.in_repeat || self.repeat_start < cursor {
                self.score.repeats.push(Repeat {
                    start: self.repeat_start,
                    end: cursor,
                });
            }
            self.in_repeat = false;
            self.repeat_start = cursor;
        }
        if repeat_start {
            if self.in_repeat {
                self.score
                    .diagnostics
                    .push("嵌套反复记号只按最外层展开播放".to_owned());
            }
            self.in_repeat = true;
            self.repeat_start = cursor;
        }
        self.bar_break();
        i
    }

    fn bar_break(&mut self) {
        let (cursor, bar) = {
            let state = self.voice_state();
            state.bar += 1;
            state.bar_alters.clear();
            (state.cursor, state.bar)
        };
        if self.voice == 0 || self.score.bar_starts.len() <= bar {
            while self.score.bar_starts.len() <= bar {
                self.score.bar_starts.push(cursor);
            }
            if let Some(slot) = self.score.bar_starts.get_mut(bar) {
                *slot = cursor;
            }
        }
        // A volta applies until the next barline after its notes;
        // keep it while notes are being written, clear on the
        // following plain barline handled by caller order: the
        // digit is read after bar_break in barline(), so clearing
        // here is safe.
        if self.pending_volta.is_some()
            && self
                .score
                .events
                .iter()
                .any(|event| event.volta == self.pending_volta && event.bar + 1 == bar)
        {
            self.pending_volta = None;
        }
    }

    fn push_event(&mut self, kind: EventKind, written_dur: f64, _grace: bool) {
        let mut dur = written_dur * self.next_factor;
        self.next_factor = 1.0;
        if self.tuplet.0 > 0 {
            dur *= self.tuplet.1;
            self.tuplet.0 -= 1;
        }
        let (start, bar) = {
            let state = self.voice_state();
            let start = state.cursor;
            state.cursor += dur;
            (start, state.bar)
        };
        // Tie stop: previous event tied into this pitch.
        let tie_stop = self.score.events.last().is_some_and(|last| {
            last.tie_start
                && last.voice == self.voice
                && last
                    .kind
                    .pitches()
                    .iter()
                    .any(|p| kind.pitches().iter().any(|q| q.midi == p.midi))
        });
        self.score.events.push(Event {
            start,
            dur,
            voice: self.voice,
            bar,
            kind,
            tie_start: false,
            tie_stop,
            grace: false,
            lyric: None,
            chord_symbol: self.pending_chord_symbol.take(),
            volta: self.pending_volta,
        });
    }

    fn finish(mut self) -> Score {
        if !self.seen_key && self.score.events.is_empty() {
            // No K: and no notes: probably not ABC at all.
            self.score
                .diagnostics
                .push("没找到 K: 调号行和音符，这可能不是 ABC 记谱".to_owned());
        }
        self.score.bars = self
            .score
            .events
            .iter()
            .map(|event| event.bar + 1)
            .max()
            .unwrap_or(0);
        while self.score.bar_starts.len() < self.score.bars {
            let next =
                self.score.bar_starts.last().copied().unwrap_or(0.0) + self.score.bar_beats();
            self.score.bar_starts.push(next);
        }
        // Lyrics attach to successive pitched events of voice 0.
        if !self.lyrics.is_empty() {
            let mut syllables = self.lyrics.iter();
            for event in self.score.events.iter_mut() {
                if event.voice == 0 && !event.kind.pitches().is_empty() && !event.grace {
                    match syllables.next() {
                        Some(syllable) if syllable != "*" && syllable != "_" => {
                            event.lyric = Some(syllable.clone());
                        }
                        Some(_) => {}
                        None => break,
                    }
                }
            }
        }
        self.score
            .events
            .sort_by(|a, b| a.start.total_cmp(&b.start).then(a.voice.cmp(&b.voice)));
        self.score.support = Support {
            grade: "大体完整",
            notes: vec![
                "五线谱自研绘制：谱号/调号/拍号/音符/符干/连音梁/小节线/歌词/和弦标记".to_owned(),
                "装饰音与滑音等记号播放近似；多谱表（%%score）按单谱表多声部".to_owned(),
            ],
        };
        self.score
    }
}

fn strip_comment(line: &str) -> &str {
    // '%' starts a comment, except the %% directive prefix.
    if line.trim_start().starts_with("%%") {
        return line;
    }
    match line.find('%') {
        Some(at) => &line[..at],
        None => line,
    }
}

/// `1/8` -> 0.125, `1` -> 1.0.
pub fn parse_fraction(value: &str) -> Option<f64> {
    let value = value.trim();
    if let Some((num, den)) = value.split_once('/') {
        let num: f64 = num.trim().parse().ok()?;
        let den: f64 = den.trim().parse().ok()?;
        if den == 0.0 {
            return None;
        }
        Some(num / den)
    } else {
        value.parse().ok()
    }
}

/// Q: values: `120`, `1/4=120`, `"Allegro" 1/4=120`, `3/8=60`.
/// Returns quarter-notes per minute.
pub fn parse_tempo(value: &str) -> Option<f64> {
    let value = value.trim();
    // Drop a quoted tempo word.
    let value = if let Some(rest) = value.strip_prefix('"') {
        rest.split_once('"').map_or(rest, |(_, after)| after.trim())
    } else {
        value
    };
    if let Some((unit, bpm)) = value.split_once('=') {
        let unit = parse_fraction(unit.trim())?;
        let bpm: f64 = bpm.trim().parse().ok()?;
        // unit is a fraction of a whole note; a quarter is 1/4.
        Some(bpm * unit * 4.0)
    } else {
        value.parse().ok()
    }
}

/// Key label + fifths. Handles major, minor (`m`/`min`), modes
/// (`dor`/`mix`/`lyd`/`phr`/`loc`/`ion`/`aeo`), `none`, `HP`.
pub fn parse_key(value: &str) -> (String, i8) {
    let value = value.trim();
    let first = value.split_whitespace().next().unwrap_or("C");
    if first.eq_ignore_ascii_case("none") || first.is_empty() {
        return (String::new(), 0);
    }
    if first == "HP" || first == "Hp" {
        // Highland pipes: two sharps by convention.
        return ("HP".to_owned(), 2);
    }
    let mut chars = first.chars();
    let Some(tonic) = chars.next().map(|c| c.to_ascii_uppercase()) else {
        return ("C".to_owned(), 0);
    };
    if !matches!(tonic, 'A'..='G') {
        return (first.to_owned(), 0);
    }
    let rest: String = chars.collect();
    let (accidental, mode) = if let Some(mode) = rest.strip_prefix('#') {
        (1i8, mode)
    } else if let Some(mode) = rest.strip_prefix('b') {
        (-1i8, mode)
    } else {
        (0i8, rest.as_str())
    };
    // Fifths of the major key on this tonic spelling.
    let major_fifths = match (tonic, accidental) {
        ('C', 0) => 0,
        ('G', 0) => 1,
        ('D', 0) => 2,
        ('A', 0) => 3,
        ('E', 0) => 4,
        ('B', 0) => 5,
        ('F', 1) => 6,
        ('C', 1) => 7,
        ('F', 0) => -1,
        ('B', -1) => -2,
        ('E', -1) => -3,
        ('A', -1) => -4,
        ('D', -1) => -5,
        ('G', -1) => -6,
        ('C', -1) => -7,
        // Enharmonic spellings outside the usual table.
        ('G', 1) => -4,
        ('D', 1) => -3,
        ('A', 1) => -2,
        ('E', 1) => -1,
        ('B', 1) => 0,
        ('F', -1) => 4,
        _ => 0,
    };
    let mode_lower = mode.to_ascii_lowercase();
    let offset = match mode_lower.as_str() {
        "" | "maj" | "major" | "ion" | "ionian" => 0,
        "m" | "min" | "minor" | "aeo" | "aeolian" => -3,
        "dor" | "dorian" => -2,
        "mix" | "mixolydian" => -1,
        "lyd" | "lydian" => 1,
        "phr" | "phrygian" => -4,
        "loc" | "locrian" => -5,
        _ => 0,
    };
    (first.to_owned(), (major_fifths + offset).clamp(-7, 7))
}

#[cfg(test)]
mod tests {
    use super::super::{EventKind, ScoreKind, parse_score};

    fn pitches(source: &str) -> Vec<i32> {
        parse_score(ScoreKind::Abc, source)
            .events
            .iter()
            .flat_map(|e| e.kind.pitches().iter().map(|p| p.midi))
            .collect()
    }

    #[test]
    fn headers_notes_octaves_and_durations() {
        let score = parse_score(
            ScoreKind::Abc,
            "X:1\nT:小星星\nM:4/4\nL:1/4\nQ:1/4=100\nK:C\nC C G G | A A G2 | F F E E | D D C2 |\n",
        );
        assert_eq!(score.title, "小星星");
        assert_eq!(score.tempo_bpm, 100.0);
        assert_eq!(score.bars, 4);
        assert_eq!(
            pitches("K:C\nL:1/4\nC c C, c' ^F _B =A\n"),
            vec![60, 72, 48, 84, 66, 70, 69]
        );
        let durations: Vec<f64> = score.events.iter().map(|e| e.dur).collect();
        assert_eq!(durations[6], 2.0); // G2 at L:1/4
        assert!((score.duration_beats() - 16.0).abs() < 0.001);
    }

    #[test]
    fn key_signature_and_bar_accidentals_apply() {
        // K:G has F#; an explicit natural lasts the bar only.
        assert_eq!(pitches("K:G\nL:1/4\nF =F F | F\n"), vec![66, 65, 65, 66]);
        // K:D minor: one flat (Bb).
        let score = parse_score(ScoreKind::Abc, "K:Dmin\nB\n");
        assert_eq!(score.fifths, -1);
        assert_eq!(score.events[0].kind.pitches()[0].midi, 70);
    }

    #[test]
    fn chords_rests_broken_rhythm_and_ties() {
        let score = parse_score(ScoreKind::Abc, "K:C\nL:1/8\n[CEG]2 z A>B c- c\n");
        assert!(matches!(score.events[0].kind, EventKind::Chord(ref p) if p.len() == 3));
        assert!(matches!(score.events[1].kind, EventKind::Rest));
        // A>B: A dotted, B short, total one beat.
        assert!((score.events[2].dur - 0.75).abs() < 0.001);
        assert!((score.events[3].dur - 0.25).abs() < 0.001);
        assert!(score.events[4].tie_start);
        assert!(score.events[5].tie_stop);
    }

    #[test]
    fn repeats_and_voltas_expand_for_playback() {
        let score = parse_score(ScoreKind::Abc, "K:C\nL:1/4\n|: C D |1 E F :|2 G A |\n");
        let played: Vec<i32> = score
            .playback_events()
            .iter()
            .flat_map(|e| e.kind.pitches().iter().map(|p| p.midi))
            .collect();
        assert_eq!(played, vec![60, 62, 64, 65, 60, 62, 67, 69]);
    }

    #[test]
    fn voices_lyrics_and_chord_symbols() {
        let score = parse_score(
            ScoreKind::Abc,
            "K:C\nL:1/4\nV:1\n\"C\" C D E F |\nw: do re mi fa\nV:2\nC,2 G,2 |\n",
        );
        let lyrics: Vec<&str> = score
            .events
            .iter()
            .filter_map(|e| e.lyric.as_deref())
            .collect();
        assert_eq!(lyrics, vec!["do", "re", "mi", "fa"]);
        assert_eq!(score.events[0].chord_symbol.as_deref(), Some("C"));
        assert!(score.events.iter().any(|e| e.voice == 1 && e.start == 0.0));
    }
}
