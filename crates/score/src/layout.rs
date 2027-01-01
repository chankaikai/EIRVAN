//! Staff layout shared by the GPUI renderer and the PNG
//! rasterizer: bars packed into systems at a given width,
//! note x by rhythmic spacing, y by diatonic staff position,
//! stem direction, ledger lines, beams for eighth-and-shorter
//! runs. Coordinates are CSS-like pixels; the staff line
//! spacing is [`LINE_GAP`].

use super::{Event, Pitch, Score};

/// Distance between adjacent staff lines, px.
pub const LINE_GAP: f32 = 9.0;
/// Left margin inside a system (clef + key + meter live here).
pub const SYSTEM_LEFT: f32 = 86.0;
/// Vertical space one system occupies (staff + room above and
/// below for ledger notes, lyrics, chord symbols).
pub const SYSTEM_HEIGHT: f32 = 118.0;
/// Staff top offset within a system.
pub const STAFF_TOP: f32 = 38.0;

/// Diatonic position: 0 = bottom line (E4), +1 = space above,
/// 8 = top line (F5). Negative below the staff.
pub fn staff_position(pitch: &Pitch) -> i32 {
    let step_index = match pitch.step {
        'C' => 0,
        'D' => 1,
        'E' => 2,
        'F' => 3,
        'G' => 4,
        'A' => 5,
        'B' => 6,
        _ => 0,
    };
    (pitch.octave * 7 + step_index) - (4 * 7 + 2)
}

/// Treble-clef staff position for a key-signature accidental.
pub fn treble_key_position(step: char, alter: i8) -> i32 {
    // Standard order positions (diatonic, 0 = bottom line E4).
    if alter > 0 {
        match step {
            'F' => 8,
            'C' => 5,
            'G' => 9,
            'D' => 6,
            'A' => 3,
            'E' => 7,
            'B' => 4,
            _ => 4,
        }
    } else {
        match step {
            'B' => 4,
            'E' => 7,
            'A' => 3,
            'D' => 6,
            'G' => 2,
            'C' => 5,
            'F' => 1,
            _ => 4,
        }
    }
}

/// Y of a staff position relative to the staff top line.
pub fn position_y(position: i32) -> f32 {
    (8 - position) as f32 * (LINE_GAP / 2.0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct NoteLayout {
    pub event_index: usize,
    pub x: f32,
    /// Y of each pitch head, relative to the system top.
    pub heads: Vec<(f32, Option<i8>)>, // (y, explicit accidental)
    pub stem_up: bool,
    /// Stem end y (relative to system top); None for whole notes.
    pub stem_end: Option<f32>,
    pub filled: bool,
    /// Flag count (1 = eighth, 2 = sixteenth) when not beamed.
    pub flags: u8,
    pub dots: u8,
    pub ledger: Vec<f32>,
    pub is_rest: bool,
    pub grace: bool,
    pub lyric: Option<String>,
    pub chord_symbol: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SystemLayout {
    /// Top of this system within the whole drawing.
    pub top: f32,
    pub left: f32,
    pub right: f32,
    /// Barline x positions (excluding the opening line).
    pub bar_xs: Vec<f32>,
    pub notes: Vec<NoteLayout>,
    /// Beam groups: (x1, y1, x2, y2, beam count) relative to
    /// the system top.
    pub beams: Vec<(f32, f32, f32, f32, u8)>,
    /// First system carries clef/key/meter; later systems only
    /// the clef.
    pub first: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StaffLayout {
    pub width: f32,
    pub height: f32,
    pub systems: Vec<SystemLayout>,
}

fn event_width(event: &Event) -> f32 {
    // Rhythmic spacing: wider for longer notes, sub-linear so
    // whole notes do not hog the system.
    let base = 17.0 + 15.0 * (event.dur.max(0.05) as f32).sqrt();
    if event.grace { base * 0.55 } else { base }
}

fn bar_width(score: &Score, bar: usize) -> f32 {
    let width: f32 = score
        .events
        .iter()
        .filter(|event| event.bar == bar && event.voice == 0)
        .map(event_width)
        .sum();
    // Other voices share the bar; make a little room.
    let extra = if score
        .events
        .iter()
        .any(|event| event.bar == bar && event.voice != 0)
    {
        14.0
    } else {
        0.0
    };
    (width + extra + 14.0).max(64.0)
}

/// Lays the score out at `width` px (the preview column width,
/// or the PNG width). Empty scores get one empty system so the
/// UI still shows a staff to write against.
pub fn layout_staff(score: &Score, width: f32) -> StaffLayout {
    let width = width.max(320.0);
    let usable = width - SYSTEM_LEFT - 16.0;
    let bars = score.bars.max(1);
    // Pack bars into systems.
    let mut systems_bars: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut current_width = 0.0f32;
    for bar in 0..bars {
        let bw = bar_width(score, bar);
        if !current.is_empty() && current_width + bw > usable {
            systems_bars.push(std::mem::take(&mut current));
            current_width = 0.0;
        }
        current.push(bar);
        current_width += bw;
    }
    if !current.is_empty() || systems_bars.is_empty() {
        systems_bars.push(current);
    }

    let mut systems = Vec::new();
    for (system_index, system_bars) in systems_bars.iter().enumerate() {
        let top = system_index as f32 * SYSTEM_HEIGHT;
        let total_bar_width: f32 = system_bars.iter().map(|bar| bar_width(score, *bar)).sum();
        // Stretch bars to fill the system (justification), but
        // never squash below the natural width.
        let stretch = if total_bar_width > 0.0 {
            (usable / total_bar_width).clamp(1.0, 1.9)
        } else {
            1.0
        };
        let mut x = SYSTEM_LEFT;
        let mut bar_xs = Vec::new();
        let mut notes = Vec::new();
        for &bar in system_bars {
            let bw = bar_width(score, bar) * stretch;
            layout_bar(score, bar, x, bw, &mut notes);
            x += bw;
            bar_xs.push(x);
        }
        let beams = beam_groups(score, &notes);
        // Beamed notes lose their flags.
        let beamed: Vec<usize> = beams
            .iter()
            .flat_map(|(x1, _, x2, _, _)| {
                notes
                    .iter()
                    .filter(|note| note.x >= *x1 - 0.5 && note.x <= *x2 + 0.5)
                    .map(|note| note.event_index)
                    .collect::<Vec<_>>()
            })
            .collect();
        for note in notes.iter_mut() {
            if beamed.contains(&note.event_index) {
                note.flags = 0;
            }
        }
        systems.push(SystemLayout {
            top,
            left: 8.0,
            right: x,
            bar_xs,
            notes,
            beams,
            first: system_index == 0,
        });
    }
    let height = systems.len() as f32 * SYSTEM_HEIGHT;
    StaffLayout {
        width,
        height,
        systems,
    }
}

fn layout_bar(score: &Score, bar: usize, bar_x: f32, bar_w: f32, notes: &mut Vec<NoteLayout>) {
    // Voice 0 sets the x positions; other voices reuse the x of
    // the nearest voice-0 event at the same start (or interpolate).
    let voice0: Vec<(usize, &Event)> = score
        .events
        .iter()
        .enumerate()
        .filter(|(_, event)| event.bar == bar && event.voice == 0)
        .collect();
    let total: f32 = voice0.iter().map(|(_, event)| event_width(event)).sum();
    let mut x_of: Vec<(f64, f32)> = Vec::new();
    let mut cursor = bar_x + 10.0;
    let available = (bar_w - 18.0).max(20.0);
    for (_, event) in &voice0 {
        let share = if total > 0.0 {
            event_width(event) / total * available
        } else {
            available
        };
        x_of.push((event.start, cursor + share * 0.32));
        cursor += share;
    }
    for (index, event) in score
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| e.bar == bar)
    {
        let x = x_of
            .iter()
            .min_by(|a, b| {
                (a.0 - event.start)
                    .abs()
                    .total_cmp(&(b.0 - event.start).abs())
            })
            .map_or(
                bar_x + 14.0,
                |(_, x)| {
                    if event.voice == 0 { *x } else { x + 3.0 }
                },
            );
        notes.push(note_layout(index, event, x));
    }
}

fn note_layout(index: usize, event: &Event, x: f32) -> NoteLayout {
    let pitches = event.kind.pitches();
    let staff_top = STAFF_TOP;
    let mut heads = Vec::new();
    let mut ledger = Vec::new();
    for pitch in pitches {
        let position = staff_position(pitch);
        let y = staff_top + position_y(position);
        heads.push((y, pitch.explicit_alter));
        // Ledger lines every 2 positions beyond the staff.
        if position < 0 {
            let mut p = -2;
            while p >= position {
                ledger.push(staff_top + position_y(p));
                p -= 2;
            }
        }
        if position > 8 {
            let mut p = 10;
            while p <= position {
                ledger.push(staff_top + position_y(p));
                p += 2;
            }
        }
    }
    ledger.sort_by(|a, b| a.total_cmp(b));
    ledger.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    let middle_y = staff_top + position_y(4);
    let average_y = if heads.is_empty() {
        middle_y
    } else {
        heads.iter().map(|(y, _)| y).sum::<f32>() / heads.len() as f32
    };
    // Voice 2 stems down by convention; otherwise by pitch.
    let stem_up = if event.voice >= 1 {
        false
    } else {
        average_y >= middle_y
    };
    let filled = event.dur < 2.0;
    let stem_end = if event.dur >= 4.0 || pitches.is_empty() {
        None
    } else if stem_up {
        Some(heads.iter().map(|(y, _)| *y).fold(f32::MAX, f32::min) - 30.0)
    } else {
        Some(heads.iter().map(|(y, _)| *y).fold(f32::MIN, f32::max) + 30.0)
    };
    let flags = if pitches.is_empty() || event.dur >= 1.0 {
        0
    } else if event.dur >= 0.5 {
        1
    } else if event.dur >= 0.25 {
        2
    } else {
        3
    };
    let dots = if (event.dur - 0.75).abs() < 0.01
        || (event.dur - 1.5).abs() < 0.01
        || (event.dur - 3.0).abs() < 0.01
    {
        1
    } else {
        0
    };
    NoteLayout {
        event_index: index,
        x,
        heads,
        stem_up,
        stem_end,
        filled,
        flags,
        dots,
        ledger,
        is_rest: pitches.is_empty(),
        grace: event.grace,
        lyric: event.lyric.clone(),
        chord_symbol: event.chord_symbol.clone(),
    }
}

/// Beams join consecutive eighth-or-shorter notes of one voice
/// within a beat group (simple meter: per quarter beat; compound
/// 6/8-style: per dotted quarter).
fn beam_groups(score: &Score, notes: &[NoteLayout]) -> Vec<(f32, f32, f32, f32, u8)> {
    let group_beats = if score.meter.1 == 8 && score.meter.0.is_multiple_of(3) && score.meter.0 > 3
    {
        1.5
    } else {
        1.0
    };
    let mut beams = Vec::new();
    let mut run: Vec<&NoteLayout> = Vec::new();
    let flush = |run: &mut Vec<&NoteLayout>, beams: &mut Vec<(f32, f32, f32, f32, u8)>| {
        if run.len() >= 2 {
            let first = run.first().unwrap();
            let last = run.last().unwrap();
            if let (Some(y1), Some(y2)) = (first.stem_end, last.stem_end) {
                // Beam at the stem ends, levelled to the
                // farthest stem so no stem is crossed.
                let y = if first.stem_up {
                    y1.min(y2)
                } else {
                    y1.max(y2)
                };
                let count = if run.iter().all(|note| note.flags >= 2) {
                    2
                } else {
                    1
                };
                beams.push((first.x, y, last.x, y, count));
            }
        }
        run.clear();
    };
    for note in notes {
        let event = &score.events[note.event_index];
        let beamable = !note.is_rest && !note.grace && event.dur < 1.0 && note.stem_end.is_some();
        if beamable {
            if let Some(previous) = run.last() {
                let prev_event = &score.events[previous.event_index];
                let same_group = (prev_event.start / group_beats).floor()
                    == (event.start / group_beats).floor()
                    && prev_event.voice == event.voice
                    && prev_event.bar == event.bar;
                if !same_group {
                    flush(&mut run, &mut beams);
                }
            }
            run.push(note);
        } else {
            flush(&mut run, &mut beams);
        }
    }
    flush(&mut run, &mut beams);
    beams
}

#[cfg(test)]
mod tests {
    use super::super::{ScoreKind, parse_score};
    use super::*;

    #[test]
    fn staff_positions_and_ledger_lines() {
        let score = parse_score(ScoreKind::Abc, "K:C\nL:1/4\nC E G c C, |\n");
        let layout = layout_staff(&score, 720.0);
        assert_eq!(layout.systems.len(), 1);
        let notes = &layout.systems[0].notes;
        assert_eq!(notes.len(), 5);
        // C4 below staff, E4 bottom line, G4 second line, c5 third space.
        assert!(notes[0].heads[0].0 > notes[1].heads[0].0);
        assert!(!notes[0].ledger.is_empty());
        assert!(notes[4].ledger.len() >= 2);
        // x increases left to right.
        assert!(notes.windows(2).all(|pair| pair[0].x < pair[1].x));
    }

    #[test]
    fn long_scores_wrap_into_systems_and_beam_eighths() {
        let mut source = String::from("K:C\nL:1/8\n");
        for _ in 0..16 {
            source.push_str("C D E F G A B c | ");
        }
        let score = parse_score(ScoreKind::Abc, &source);
        let layout = layout_staff(&score, 640.0);
        assert!(layout.systems.len() >= 3, "{}", layout.systems.len());
        assert!(layout.systems[0].beams.len() >= 2);
    }
}
