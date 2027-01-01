//! Score notation core: ABC notation, guitar tablature and
//! gongche （工尺谱） parsing into one timeline, MusicXML / MIDI
//! interchange (for MuseScore and friends), sample synthesis for
//! playback, spectrum-band analysis and transparent-PNG rendering.
//!
//! Pure logic, no GPUI and no audio device: the editor draws the
//! staff itself (see `layout_staff`) and `eirvan-audio` plays the
//! synthesized samples. Support is graded honestly per notation
//! ([`Support`]): ABC is the fullest, tab timing is approximate
//! (ASCII tab rarely encodes rhythm), gongche covers the common
//! characters and converts to ABC / jianpu-style rendering.

mod abc;
mod interchange;
mod layout;
mod png;
mod synth;
mod tab_gongche;

pub use interchange::{export_midi, export_musicxml, import_musicxml, pitch_name, to_abc};
pub use layout::{
    LINE_GAP, NoteLayout, STAFF_TOP, SYSTEM_HEIGHT, SYSTEM_LEFT, StaffLayout, SystemLayout,
    layout_staff, position_y, staff_position, treble_key_position,
};
pub use png::render_png_transparent;
pub use synth::{spectrum_bands, synth_samples};

/// Which notation a score block was written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScoreKind {
    Abc,
    Tab,
    Gongche,
}

impl ScoreKind {
    /// Fence language -> notation. `abc`, `tab` / `guitar-tab` /
    /// `guitartab`, `gongche` / `工尺谱` / `gong-chi`.
    pub fn from_fence(language: &str) -> Option<ScoreKind> {
        match language.trim().to_ascii_lowercase().as_str() {
            "abc" => Some(ScoreKind::Abc),
            "tab" | "guitar-tab" | "guitartab" | "guitar" => Some(ScoreKind::Tab),
            "gongche" | "gong-chi" | "工尺谱" | "工尺" => Some(ScoreKind::Gongche),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ScoreKind::Abc => "ABC 记谱",
            ScoreKind::Tab => "吉他六线谱",
            ScoreKind::Gongche => "工尺谱",
        }
    }
}

/// Honest support grade shown under a rendered score: what is
/// faithful, what is approximate, what was skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Support {
    /// "完整" / "大体完整" / "近似" style short grade.
    pub grade: &'static str,
    /// Plain-language notes (approximations, skipped constructs).
    pub notes: Vec<String>,
}

/// One pitched note. `step`/`alter`/`octave` are the spelling
/// (for staff placement and MusicXML); `midi` is the sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Pitch {
    pub midi: i32,
    /// Diatonic step letter 'C'..'B'.
    pub step: char,
    /// -2..=2 (double flat .. double sharp).
    pub alter: i8,
    /// Scientific octave: middle C is C4.
    pub octave: i32,
    /// Accidental written explicitly in the source, if any
    /// (drawn on the staff; `None` = from key signature / bar).
    pub explicit_alter: Option<i8>,
    /// Guitar string index from the top line (0 = high e) and
    /// fret, for tab rendering.
    pub string: Option<u8>,
    pub fret: Option<u8>,
    /// Playing technique before this note in tab (`h`, `p`, `/`,
    /// `\`, `b`, `~`), kept for display.
    pub technique: Option<char>,
    /// Original gongche character, for gongche rendering.
    pub gongche: Option<String>,
    /// Jianpu degree 1..=7 and octave offset (-1 low, +1 high).
    pub jianpu: Option<(u8, i8)>,
}

impl Pitch {
    pub fn new(step: char, alter: i8, octave: i32) -> Pitch {
        Pitch {
            midi: midi_of(step, alter, octave),
            step,
            alter,
            octave,
            explicit_alter: None,
            string: None,
            fret: None,
            technique: None,
            gongche: None,
            jianpu: None,
        }
    }

    /// Frequency in Hz (A4 = 440).
    pub fn frequency(&self) -> f64 {
        440.0 * 2f64.powf((self.midi - 69) as f64 / 12.0)
    }
}

/// MIDI number of a spelled pitch (C4 = 60).
pub fn midi_of(step: char, alter: i8, octave: i32) -> i32 {
    let base = match step {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => 0,
    };
    (octave + 1) * 12 + base + i32::from(alter)
}

/// Spelling for a MIDI number preferring sharps (or flats when
/// `prefer_flats`, e.g. flat key signatures).
pub fn spell_midi(midi: i32, prefer_flats: bool) -> Pitch {
    const SHARP: [(char, i8); 12] = [
        ('C', 0),
        ('C', 1),
        ('D', 0),
        ('D', 1),
        ('E', 0),
        ('F', 0),
        ('F', 1),
        ('G', 0),
        ('G', 1),
        ('A', 0),
        ('A', 1),
        ('B', 0),
    ];
    const FLAT: [(char, i8); 12] = [
        ('C', 0),
        ('D', -1),
        ('D', 0),
        ('E', -1),
        ('E', 0),
        ('F', 0),
        ('G', -1),
        ('G', 0),
        ('A', -1),
        ('A', 0),
        ('B', -1),
        ('B', 0),
    ];
    let pc = midi.rem_euclid(12) as usize;
    let (step, alter) = if prefer_flats { FLAT[pc] } else { SHARP[pc] };
    // Octave from the spelled step: midi = (octave+1)*12 + base + alter.
    let base = midi_of(step, 0, 0) - 12;
    let octave = (midi - base - i32::from(alter)).div_euclid(12) - 1;
    Pitch::new(step, alter, octave)
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    Note(Pitch),
    Chord(Vec<Pitch>),
    Rest,
}

impl EventKind {
    pub fn pitches(&self) -> &[Pitch] {
        match self {
            EventKind::Note(pitch) => std::slice::from_ref(pitch),
            EventKind::Chord(pitches) => pitches,
            EventKind::Rest => &[],
        }
    }
}

/// One timeline event. Times are in quarter-note beats from the
/// start (tempo converts to seconds for playback).
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub start: f64,
    pub dur: f64,
    pub voice: u8,
    pub bar: usize,
    pub kind: EventKind,
    pub tie_start: bool,
    pub tie_stop: bool,
    pub grace: bool,
    pub lyric: Option<String>,
    pub chord_symbol: Option<String>,
    /// First/second ending this event belongs to, if any.
    pub volta: Option<u8>,
}

impl Event {
    pub fn end(&self) -> f64 {
        self.start + self.dur
    }
}

/// A repeat region in beats: play `start..end` twice (volta
/// events inside are filtered per pass by [`Score::playback_events`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Repeat {
    pub start: f64,
    pub end: f64,
}

/// One original tab line, kept so the UI can show the source
/// faithfully next to / instead of the drawn six-line staff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabLine {
    pub label: String,
    pub text: String,
    pub open_midi: i32,
}

/// A parsed score: metadata + timeline + diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub struct Score {
    pub kind: ScoreKind,
    pub title: String,
    pub composer: String,
    /// Time signature (numerator, denominator); (0, 0) = none.
    pub meter: (u8, u8),
    pub meter_label: String,
    /// Default note length in beats (ABC `L:`).
    pub unit_beats: f64,
    /// Quarter notes per minute.
    pub tempo_bpm: f64,
    pub key_label: String,
    /// Key signature fifths (-7 flats .. +7 sharps).
    pub fifths: i8,
    pub events: Vec<Event>,
    pub bars: usize,
    /// Beat at which each bar starts (index = bar number).
    pub bar_starts: Vec<f64>,
    pub repeats: Vec<Repeat>,
    pub tab_lines: Vec<TabLine>,
    /// Open-string MIDI numbers, top line first (tab).
    pub tuning: Vec<i32>,
    pub diagnostics: Vec<String>,
    pub support: Support,
}

impl Default for Score {
    fn default() -> Score {
        Score {
            kind: ScoreKind::Abc,
            title: String::new(),
            composer: String::new(),
            meter: (4, 4),
            meter_label: "4/4".to_owned(),
            unit_beats: 0.5,
            tempo_bpm: 120.0,
            key_label: "C".to_owned(),
            fifths: 0,
            events: Vec::new(),
            bars: 0,
            bar_starts: vec![0.0],
            repeats: Vec::new(),
            tab_lines: Vec::new(),
            tuning: Vec::new(),
            diagnostics: Vec::new(),
            support: Support {
                grade: "大体完整",
                notes: Vec::new(),
            },
        }
    }
}

impl Score {
    /// Beats per bar from the meter (4.0 when free / unknown).
    pub fn bar_beats(&self) -> f64 {
        if self.meter.0 == 0 || self.meter.1 == 0 {
            4.0
        } else {
            f64::from(self.meter.0) * 4.0 / f64::from(self.meter.1)
        }
    }

    /// Written length in beats (before repeat expansion).
    pub fn duration_beats(&self) -> f64 {
        self.events.iter().map(Event::end).fold(0.0, f64::max)
    }

    /// Events as played: repeat regions twice, volta 1 only on
    /// the first pass and volta 2 only on the second, everything
    /// after a repeat shifted accordingly. Non-nested repeats;
    /// nested ones were diagnosed at parse time.
    pub fn playback_events(&self) -> Vec<Event> {
        if self.repeats.is_empty() {
            return self
                .events
                .iter()
                .filter(|event| event.volta != Some(2))
                .cloned()
                .collect();
        }
        let mut repeats = self.repeats.clone();
        repeats.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut out: Vec<Event> = Vec::new();
        let mut cursor = 0.0f64; // written-time cursor
        let mut shift = 0.0f64; // playback - written
        for repeat in &repeats {
            if repeat.end <= cursor {
                continue;
            }
            // Material before the repeat, then pass 1, then pass 2.
            for event in &self.events {
                if event.start >= cursor && event.start < repeat.start {
                    out.push(shifted(event, shift));
                }
            }
            for pass in 1..=2u8 {
                for event in &self.events {
                    let in_region = event.start >= repeat.start && event.start < repeat.end;
                    let volta_ok = match event.volta {
                        None => true,
                        Some(v) => v == pass,
                    };
                    if in_region && volta_ok {
                        out.push(shifted(event, shift));
                    }
                }
                if pass == 1 {
                    shift += repeat.end - repeat.start;
                }
            }
            cursor = repeat.end;
        }
        for event in &self.events {
            if event.start >= cursor {
                out.push(shifted(event, shift));
            }
        }
        out.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.voice.cmp(&b.voice)));
        out
    }

    /// Playback length in seconds at the written tempo.
    pub fn duration_seconds(&self) -> f64 {
        let beats = self
            .playback_events()
            .iter()
            .map(Event::end)
            .fold(0.0, f64::max);
        beats * 60.0 / self.tempo_bpm.max(1.0)
    }

    pub fn is_empty(&self) -> bool {
        self.events.iter().all(|e| e.kind.pitches().is_empty())
    }
}

fn shifted(event: &Event, shift: f64) -> Event {
    let mut event = event.clone();
    event.start += shift;
    event
}

/// Parses a score block body in the given notation.
pub fn parse_score(kind: ScoreKind, source: &str) -> Score {
    match kind {
        ScoreKind::Abc => abc::parse_abc(source),
        ScoreKind::Tab => tab_gongche::parse_tab(source),
        ScoreKind::Gongche => tab_gongche::parse_gongche(source),
    }
}

/// Key-signature accidentals in drawing order:
/// (step, alter) pairs, sharps F C G D A E B, flats B E A D G C F.
pub fn key_accidentals(fifths: i8) -> Vec<(char, i8)> {
    const SHARPS: [char; 7] = ['F', 'C', 'G', 'D', 'A', 'E', 'B'];
    const FLATS: [char; 7] = ['B', 'E', 'A', 'D', 'G', 'C', 'F'];
    if fifths > 0 {
        SHARPS
            .iter()
            .take(usize::from(fifths.unsigned_abs().min(7)))
            .map(|step| (*step, 1))
            .collect()
    } else {
        FLATS
            .iter()
            .take(usize::from(fifths.unsigned_abs().min(7)))
            .map(|step| (*step, -1))
            .collect()
    }
}

/// Default alter for a step under a key signature.
pub fn key_alter(fifths: i8, step: char) -> i8 {
    key_accidentals(fifths)
        .iter()
        .find(|(s, _)| *s == step)
        .map_or(0, |(_, alter)| *alter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_languages_map_to_notations() {
        assert_eq!(ScoreKind::from_fence("abc"), Some(ScoreKind::Abc));
        assert_eq!(ScoreKind::from_fence("ABC"), Some(ScoreKind::Abc));
        assert_eq!(ScoreKind::from_fence("tab"), Some(ScoreKind::Tab));
        assert_eq!(ScoreKind::from_fence("guitar-tab"), Some(ScoreKind::Tab));
        assert_eq!(ScoreKind::from_fence("gongche"), Some(ScoreKind::Gongche));
        assert_eq!(ScoreKind::from_fence("工尺谱"), Some(ScoreKind::Gongche));
        assert_eq!(ScoreKind::from_fence("rust"), None);
    }

    #[test]
    fn midi_spelling_round_trips() {
        assert_eq!(midi_of('C', 0, 4), 60);
        assert_eq!(midi_of('A', 0, 4), 69);
        for midi in 36..=96 {
            for flats in [false, true] {
                let pitch = spell_midi(midi, flats);
                assert_eq!(pitch.midi, midi, "{midi} flats={flats}");
            }
        }
        assert_eq!(spell_midi(61, false).step, 'C');
        assert_eq!(spell_midi(61, true).step, 'D');
    }
}
