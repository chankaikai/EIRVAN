//! Guitar tablature and gongche （工尺谱） parsing.
//!
//! Tab: ASCII six-line (also 4/5/7-string) systems, standard or
//! labelled tuning, fret numbers, muted `x`, techniques
//! h/p/slide/bend/vibrato, barlines, multiple systems, and
//! chord-shape lines (`320003`). ASCII tab rarely encodes
//! rhythm, so each attack column is an eighth note — graded
//! "近似" and said so in the UI and the manual.
//!
//! Gongche: 合四一上尺工凡六五乙 plus high-register 仕伬…,
//! key header (`调: D` / `K:D` / `1=D`), `-` prolongs a beat,
//! `.`/`_` halves, `|` bars, `0`/`休` rests. Converts to the
//! same timeline (and to ABC via `to_abc`), rendered
//! jianpu-style with the original character kept.

use super::{Event, EventKind, Pitch, Score, ScoreKind, Support, midi_of, spell_midi};

/// Standard tuning, top line (high e) first.
pub const STANDARD_TUNING: [i32; 6] = [64, 59, 55, 50, 45, 40];

fn is_tab_line(line: &str) -> bool {
    let line = line.trim();
    if line.len() < 8 {
        return false;
    }
    // Labelled: e|---0---| B|---1---| Eb|---...
    let dashes = line.chars().filter(|c| *c == '-').count();
    let digits = line.chars().filter(|c| c.is_ascii_digit()).count();
    let _ = digits;
    line.contains('|')
        && dashes >= 3
        && line
            .split('|')
            .next()
            .is_some_and(|label| label.trim().len() <= 2)
        && line
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-|/\\hpbs~xX<>^*.() ".contains(c))
}

/// Whether a block body is really guitar tab (used when tab is
/// pasted into an abc fence).
pub fn looks_like_tab(source: &str) -> bool {
    source.lines().filter(|line| is_tab_line(line)).count() >= 3
}

const GONGCHE_CHARS: &str = "合四一上尺工凡六五乙仕伬";

pub fn looks_like_gongche(source: &str) -> bool {
    let count = source
        .chars()
        .filter(|c| GONGCHE_CHARS.contains(*c))
        .count();
    count >= 4
}

/// Open-string MIDI for a tab line label at a given string index.
/// Labels are note names (`e`, `B`, `Eb`, `F#`); octave follows
/// standard tuning position, adjusted to stay below the string
/// above for custom tunings.
fn tuning_for_label(label: &str, index: usize, previous: Option<i32>) -> i32 {
    let mut chars = label.chars();
    let Some(step) = chars.next().map(|c| c.to_ascii_uppercase()) else {
        return STANDARD_TUNING.get(index).copied().unwrap_or(40);
    };
    if !matches!(step, 'A'..='G') {
        return STANDARD_TUNING.get(index).copied().unwrap_or(40);
    }
    let alter = match chars.next() {
        Some('#') => 1,
        Some('b') => -1,
        _ => 0,
    };
    // Start from the standard octave for this line, then move by
    // octaves to sit just below the previous (higher) string.
    let standard = STANDARD_TUNING.get(index).copied().unwrap_or(40);
    let mut midi = midi_of(step, alter, 4);
    while midi > standard + 6 {
        midi -= 12;
    }
    while midi < standard - 6 {
        midi += 12;
    }
    if let Some(previous) = previous {
        while midi >= previous {
            midi -= 12;
        }
    }
    midi
}

struct TabSystem {
    lines: Vec<(String, String)>, // (label, content after first |)
}

pub fn parse_tab(source: &str) -> Score {
    let mut score = Score {
        kind: ScoreKind::Tab,
        meter_label: String::new(),
        unit_beats: 0.5,
        ..Score::default()
    };
    let mut systems: Vec<TabSystem> = Vec::new();
    let mut current: Vec<(String, String)> = Vec::new();
    let mut chord_shapes: Vec<String> = Vec::new();
    for raw in source.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if current.len() >= 3 {
                systems.push(TabSystem {
                    lines: std::mem::take(&mut current),
                });
            } else {
                current.clear();
            }
            continue;
        }
        if let Some(title) = trimmed
            .strip_prefix("T:")
            .or_else(|| trimmed.strip_prefix("标题:"))
        {
            score.title = title.trim().to_owned();
            continue;
        }
        if let Some(tempo) = trimmed.strip_prefix("Q:") {
            if let Some(bpm) = super::abc::parse_tempo(tempo) {
                score.tempo_bpm = bpm;
            }
            continue;
        }
        if is_tab_line(trimmed) {
            let (label, content) = match trimmed.split_once('|') {
                Some((label, content)) => (label.trim().to_owned(), content.to_owned()),
                None => (String::new(), trimmed.to_owned()),
            };
            current.push((label, content));
            continue;
        }
        // Chord-shape line: six fret chars like 320003 / xx0232,
        // optionally preceded by a chord name (G 320003).
        let shape = trimmed
            .split_whitespace()
            .last()
            .unwrap_or("")
            .trim_matches(['[', ']']);
        if shape.len() == 6
            && shape
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, 'x' | 'X'))
            && shape.chars().any(|c| c.is_ascii_digit())
        {
            chord_shapes.push(shape.to_owned());
            continue;
        }
        if score.title.is_empty() && systems.is_empty() && current.is_empty() {
            score.title = trimmed.to_owned();
        }
    }
    if current.len() >= 3 {
        systems.push(TabSystem { lines: current });
    }

    let mut cursor = 0.0f64;
    let mut bar = 0usize;
    for system in &systems {
        let string_count = system.lines.len();
        let mut tuning = Vec::new();
        let mut previous = None;
        for (index, (label, content)) in system.lines.iter().enumerate() {
            let open = if label.is_empty() {
                STANDARD_TUNING.get(index).copied().unwrap_or(40)
            } else {
                tuning_for_label(label, index, previous)
            };
            previous = Some(open);
            tuning.push(open);
            score.tab_lines.push(super::TabLine {
                label: if label.is_empty() {
                    default_string_label(index, string_count)
                } else {
                    label.clone()
                },
                text: content.clone(),
                open_midi: open,
            });
        }
        if score.tuning.is_empty() {
            score.tuning = tuning.clone();
        }
        cursor = parse_tab_system(&mut score, system, &tuning, cursor, &mut bar);
    }

    // Chord shapes become strummed chords, one bar each, when no
    // tab systems were found.
    if systems.is_empty() && !chord_shapes.is_empty() {
        score.tuning = STANDARD_TUNING.to_vec();
        for (index, shape) in chord_shapes.iter().enumerate() {
            // Shape strings are written low string first.
            let mut pitches = Vec::new();
            for (position, ch) in shape.chars().enumerate() {
                if let Some(fret) = ch.to_digit(10) {
                    let string = 5 - position;
                    let midi = STANDARD_TUNING[string] + fret as i32;
                    let mut pitch = spell_midi(midi, false);
                    pitch.string = Some(string as u8);
                    pitch.fret = Some(fret as u8);
                    pitches.push(pitch);
                }
            }
            if !pitches.is_empty() {
                score.events.push(Event {
                    start: cursor,
                    dur: 4.0,
                    voice: 0,
                    bar: index,
                    kind: EventKind::Chord(pitches),
                    tie_start: false,
                    tie_stop: false,
                    grace: false,
                    lyric: None,
                    chord_symbol: None,
                    volta: None,
                });
                cursor += 4.0;
            }
        }
        bar = chord_shapes.len();
        score
            .diagnostics
            .push("和弦指法图（320003 式）按每小节扫弦一次播放，节奏近似".to_owned());
    }

    score.bars = bar.max(
        score
            .events
            .iter()
            .map(|event| event.bar + 1)
            .max()
            .unwrap_or(0),
    );
    if score.events.is_empty() {
        score
            .diagnostics
            .push("没认出六线谱行（每行形如 e|---0---3---|，六行一组）".to_owned());
    }
    score.support = Support {
        grade: "近似",
        notes: vec![
            "六线谱按弦/品如实绘制，支持 h 击弦、p 勾弦、/ \\ 滑音、b 推弦、~ 揉弦、x 闷音"
                .to_owned(),
            "ASCII 六线谱通常不写节奏：每个发音列按八分音符播放，节奏是近似的".to_owned(),
        ],
    };
    score
}

fn default_string_label(index: usize, count: usize) -> String {
    const SIX: [&str; 6] = ["e", "B", "G", "D", "A", "E"];
    if count == 6 {
        SIX[index].to_owned()
    } else {
        format!("{}", index + 1)
    }
}

/// One system of tab lines -> events. Returns the new cursor.
fn parse_tab_system(
    score: &mut Score,
    system: &TabSystem,
    tuning: &[i32],
    mut cursor: f64,
    bar: &mut usize,
) -> f64 {
    let width = system
        .lines
        .iter()
        .map(|(_, content)| content.chars().count())
        .max()
        .unwrap_or(0);
    let grid: Vec<Vec<char>> = system
        .lines
        .iter()
        .map(|(_, content)| {
            let mut row: Vec<char> = content.chars().collect();
            row.resize(width, '-');
            row
        })
        .collect();
    let mut column = 0usize;
    while column < width {
        // Barline column: most lines have '|' here.
        let bars = grid.iter().filter(|row| row[column] == '|').count();
        if bars * 2 >= grid.len() && column > 0 {
            *bar += 1;
            while score.bar_starts.len() <= *bar {
                score.bar_starts.push(cursor);
            }
            column += 1;
            continue;
        }
        // Attack column: a digit or x starts on some line and is
        // not the continuation of a multi-digit fret.
        let mut pitches = Vec::new();
        let mut muted = false;
        let mut advance = 1usize;
        for (string, row) in grid.iter().enumerate() {
            let ch = row[column];
            let prev_is_digit = column > 0 && row[column - 1].is_ascii_digit();
            if ch.is_ascii_digit() && !prev_is_digit {
                let mut fret = ch.to_digit(10).unwrap_or(0);
                let mut span = 1usize;
                while column + span < width && row[column + span].is_ascii_digit() {
                    fret = fret * 10 + row[column + span].to_digit(10).unwrap_or(0);
                    span += 1;
                }
                advance = advance.max(span);
                let midi = tuning.get(string).copied().unwrap_or(40) + fret as i32;
                let mut pitch = spell_midi(midi, false);
                pitch.string = Some(string as u8);
                pitch.fret = Some(fret.min(30) as u8);
                // Technique letter just before the fret.
                if column > 0 && matches!(row[column - 1], 'h' | 'p' | '/' | '\\' | 'b' | '~') {
                    pitch.technique = Some(row[column - 1]);
                }
                pitches.push(pitch);
            } else if (ch == 'x' || ch == 'X') && !prev_is_digit {
                muted = true;
            }
        }
        if !pitches.is_empty() || muted {
            let kind = if pitches.is_empty() {
                EventKind::Rest
            } else if pitches.len() == 1 {
                EventKind::Note(pitches.into_iter().next().unwrap())
            } else {
                EventKind::Chord(pitches)
            };
            score.events.push(Event {
                start: cursor,
                dur: 0.5,
                voice: 0,
                bar: *bar,
                kind,
                tie_start: false,
                tie_stop: false,
                grace: false,
                lyric: None,
                chord_symbol: None,
                volta: None,
            });
            cursor += 0.5;
        }
        column += advance;
    }
    *bar += 1;
    cursor
}

// ---- Gongche ----

/// Gongche character -> (jianpu degree, octave offset).
fn gongche_degree(ch: char) -> Option<(u8, i8)> {
    Some(match ch {
        '合' => (5, -1),
        '四' => (6, -1),
        '一' => (7, -1),
        '上' => (1, 0),
        '尺' => (2, 0),
        '工' => (3, 0),
        '凡' => (4, 0),
        '六' => (5, 0),
        '五' => (6, 0),
        '乙' => (7, 0),
        '仕' => (1, 1),
        '伬' => (2, 1),
        '仜' => (3, 1),
        '𠆾' => (4, 1),
        _ => return None,
    })
}

const MAJOR_STEPS: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
const STEP_LETTERS: [char; 7] = ['C', 'D', 'E', 'F', 'G', 'A', 'B'];

pub fn parse_gongche(source: &str) -> Score {
    let mut score = Score {
        kind: ScoreKind::Gongche,
        unit_beats: 1.0,
        ..Score::default()
    };
    // Tonic: degree 1. Default C (上 = C4).
    let mut tonic_step = 'C';
    let mut tonic_alter = 0i8;
    let mut body_lines: Vec<String> = Vec::new();
    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let mut handled = false;
        for prefix in ["T:", "标题:", "标题："] {
            if let Some(title) = line.strip_prefix(prefix) {
                score.title = title.trim().to_owned();
                handled = true;
            }
        }
        for prefix in ["调:", "调：", "K:", "1="] {
            if let Some(key) = line.strip_prefix(prefix) {
                let key = key.trim().trim_end_matches('调').trim();
                let (label, fifths) = super::abc::parse_key(key);
                score.key_label = label.clone();
                score.fifths = fifths;
                let mut chars = label.chars();
                if let Some(step) = chars.next() {
                    tonic_step = step;
                    tonic_alter = match chars.next() {
                        Some('#') => 1,
                        Some('b') => -1,
                        _ => 0,
                    };
                }
                handled = true;
            }
        }
        if let Some(meter) = line.strip_prefix("M:") {
            let meter = meter.trim();
            if let Some((num, den)) = meter.split_once('/')
                && let (Ok(num), Ok(den)) = (num.parse::<u8>(), den.parse::<u8>())
            {
                score.meter = (num, den);
                score.meter_label = meter.to_owned();
            }
            handled = true;
        }
        if let Some(tempo) = line.strip_prefix("Q:") {
            if let Some(bpm) = super::abc::parse_tempo(tempo) {
                score.tempo_bpm = bpm;
            }
            handled = true;
        }
        if !handled {
            body_lines.push(line.to_owned());
        }
    }

    let tonic_midi = midi_of(tonic_step, tonic_alter, 4);
    let tonic_index = STEP_LETTERS
        .iter()
        .position(|step| *step == tonic_step)
        .unwrap_or(0);
    let mut cursor = 0.0f64;
    let mut bar = 0usize;
    let mut pending_alter = 0i8;
    let mut octave_shift = 0i8;
    for line in &body_lines {
        let mut chars = line.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                ' ' | '\t' | '、' | '。' | '·' | '板' | '眼' | '赠' => {}
                '|' | '‖' => {
                    bar += 1;
                    while score.bar_starts.len() <= bar {
                        score.bar_starts.push(cursor);
                    }
                }
                '#' | '♯' => pending_alter = 1,
                'b' | '♭' => pending_alter = -1,
                '亻' => octave_shift = 1,
                '0' | '休' => {
                    let dur = gongche_duration(&mut chars);
                    score.events.push(Event {
                        start: cursor,
                        dur,
                        voice: 0,
                        bar,
                        kind: EventKind::Rest,
                        tie_start: false,
                        tie_stop: false,
                        grace: false,
                        lyric: None,
                        chord_symbol: None,
                        volta: None,
                    });
                    cursor += dur;
                }
                _ => {
                    let Some((degree, octave_offset)) = gongche_degree(ch) else {
                        continue;
                    };
                    let dur = gongche_duration(&mut chars);
                    let step_index = tonic_index + usize::from(degree - 1);
                    let step = STEP_LETTERS[step_index % 7];
                    let octave =
                        4 + (step_index / 7) as i32 + i32::from(octave_offset + octave_shift);
                    let midi = tonic_midi
                        + MAJOR_STEPS[usize::from(degree - 1)]
                        + i32::from(octave_offset + octave_shift) * 12
                        + i32::from(pending_alter);
                    let alter = midi - midi_of(step, 0, octave);
                    let mut pitch = Pitch::new(step, alter.clamp(-2, 2) as i8, octave);
                    pitch.midi = midi;
                    pitch.gongche = Some(ch.to_string());
                    pitch.jianpu = Some((degree, octave_offset + octave_shift));
                    if pending_alter != 0 {
                        pitch.explicit_alter = Some(pitch.alter);
                    }
                    score.events.push(Event {
                        start: cursor,
                        dur,
                        voice: 0,
                        bar,
                        kind: EventKind::Note(pitch),
                        tie_start: false,
                        tie_stop: false,
                        grace: false,
                        lyric: None,
                        chord_symbol: None,
                        volta: None,
                    });
                    cursor += dur;
                    pending_alter = 0;
                    octave_shift = 0;
                }
            }
        }
    }
    score.bars = bar.max(
        score
            .events
            .iter()
            .map(|event| event.bar + 1)
            .max()
            .unwrap_or(0),
    );
    if score.events.is_empty() {
        score
            .diagnostics
            .push("没认出工尺谱字符（合四一上尺工凡六五乙，如：上尺工六五）".to_owned());
    }
    score.support = Support {
        grade: "大体完整",
        notes: vec![
            "工尺谱按简谱式渲染（原字 + 数字 + 高低音点），可转 ABC / MusicXML / MIDI".to_owned(),
            "板眼、赠板等节奏记号按一拍一字近似；- 延一拍，. 或 _ 减半".to_owned(),
        ],
    };
    score
}

/// Duration marks after a gongche character: each `-` adds a
/// beat, `.`/`_` halves. Base is one beat.
fn gongche_duration(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> f64 {
    let mut dur = 1.0;
    loop {
        match chars.peek() {
            Some('-') | Some('—') | Some('–') => {
                dur += 1.0;
                chars.next();
            }
            Some('.') | Some('_') => {
                dur *= 0.5;
                chars.next();
            }
            _ => break,
        }
    }
    dur
}

#[cfg(test)]
mod tests {
    use super::super::{ScoreKind, parse_score};

    #[test]
    fn tab_systems_parse_strings_frets_and_techniques() {
        let score = parse_score(
            ScoreKind::Tab,
            "T:练习\n\
             e|-------0---3---|\n\
             B|-----1---------|\n\
             G|---0-----------|\n\
             D|-2-------------|\n\
             A|---------------|\n\
             E|---------------|\n",
        );
        assert_eq!(score.title, "练习");
        assert_eq!(score.tuning.len(), 6);
        let midis: Vec<i32> = score
            .events
            .iter()
            .flat_map(|e| e.kind.pitches().iter().map(|p| p.midi))
            .collect();
        // D string fret2 = E3(52), G open 55, B fret1 60, e open 64, e fret3 67.
        assert_eq!(midis, vec![52, 55, 60, 64, 67]);
        let first = &score.events[0].kind.pitches()[0];
        assert_eq!((first.string, first.fret), (Some(3), Some(2)));

        let hammer = parse_score(
            ScoreKind::Tab,
            "e|-0h2-3p2-|\nB|----------|\nG|----------|\nD|----------|\nA|----------|\nE|----------|\n",
        );
        let techniques: Vec<Option<char>> = hammer
            .events
            .iter()
            .flat_map(|e| e.kind.pitches().iter().map(|p| p.technique))
            .collect();
        assert_eq!(techniques, vec![None, Some('h'), None, Some('p')]);
    }

    #[test]
    fn chord_shape_lines_become_chords() {
        let score = parse_score(ScoreKind::Tab, "G 320003\nC x32010\n");
        assert_eq!(score.events.len(), 2);
        assert_eq!(score.events[0].kind.pitches().len(), 6);
        assert_eq!(score.events[1].kind.pitches().len(), 5);
    }

    #[test]
    fn gongche_maps_degrees_key_and_durations() {
        let score = parse_score(
            ScoreKind::Gongche,
            "调: D\n上 尺 工 六 五 乙 仕 |\n合- 四 一 上\n",
        );
        let midis: Vec<i32> = score
            .events
            .iter()
            .flat_map(|e| e.kind.pitches().iter().map(|p| p.midi))
            .collect();
        // D major: 上=D4 尺=E 工=F# 六=A 五=B 乙=C# 仕=D5 合=A3 四=B3 一=C#4 上=D4
        assert_eq!(midis, vec![62, 64, 66, 69, 71, 73, 74, 57, 59, 61, 62]);
        assert_eq!(score.events[7].dur, 2.0); // 合-
        assert_eq!(score.events[0].kind.pitches()[0].jianpu, Some((1, 0)));
        assert_eq!(score.events[7].kind.pitches()[0].jianpu, Some((5, -1)));
    }
}
