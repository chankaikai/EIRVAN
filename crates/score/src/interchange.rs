//! MuseScore interchange: export MusicXML (`.musicxml`) and
//! MIDI (`.mid`, written by hand) that MuseScore opens directly,
//! import MusicXML back to a score / ABC. Also `to_abc`, which
//! turns tab / gongche / imported scores into ABC text.
//!
//! MusicXML support is the common subset MuseScore itself
//! writes for a single part: pitch/rest/chord/duration, ties,
//! key/time/tempo, title/composer, multiple voices via
//! backup/forward. Engraving details (slurs, dynamics, lyrics
//! placement, multiple parts/staves) are approximated or
//! diagnosed — the notes, rhythm and key survive the round trip.

use std::collections::HashMap;

use super::{Event, EventKind, Pitch, Score, ScoreKind, Support, key_alter, spell_midi};

const DIVISIONS: i64 = 480; // per quarter note

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn note_type(dur_beats: f64) -> (&'static str, usize) {
    // (type, dots) nearest standard value; duration stays exact.
    let table: [(f64, &str, usize); 10] = [
        (4.0, "whole", 0),
        (3.0, "half", 1),
        (2.0, "half", 0),
        (1.5, "quarter", 1),
        (1.0, "quarter", 0),
        (0.75, "eighth", 1),
        (0.5, "eighth", 0),
        (0.375, "16th", 1),
        (0.25, "16th", 0),
        (0.125, "32nd", 0),
    ];
    table
        .iter()
        .min_by(|a, b| (a.0 - dur_beats).abs().total_cmp(&(b.0 - dur_beats).abs()))
        .map(|(_, name, dots)| (*name, *dots))
        .unwrap_or(("quarter", 0))
}

/// MusicXML 3.1 score-partwise document for this score
/// (repeat-expanded, so MuseScore plays what EIRVAN plays).
pub fn export_musicxml(score: &Score) -> String {
    let events = score.playback_events();
    let bar_beats = score.bar_beats();
    let total = events.iter().map(Event::end).fold(0.0, f64::max);
    let measures = ((total / bar_beats).ceil() as usize).max(1);
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(
        "<!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 3.1 Partwise//EN\" \
         \"http://www.musicxml.org/dtds/partwise.dtd\">\n",
    );
    out.push_str("<score-partwise version=\"3.1\">\n");
    if !score.title.is_empty() {
        out.push_str(&format!(
            "  <work><work-title>{}</work-title></work>\n",
            xml_escape(&score.title)
        ));
    }
    if !score.composer.is_empty() {
        out.push_str(&format!(
            "  <identification><creator type=\"composer\">{}</creator>\
             <encoding><software>EIRVAN</software></encoding></identification>\n",
            xml_escape(&score.composer)
        ));
    }
    out.push_str(
        "  <part-list><score-part id=\"P1\"><part-name>Music</part-name></score-part></part-list>\n",
    );
    out.push_str("  <part id=\"P1\">\n");
    for measure in 0..measures {
        let measure_start = measure as f64 * bar_beats;
        let measure_end = measure_start + bar_beats;
        out.push_str(&format!("    <measure number=\"{}\">\n", measure + 1));
        if measure == 0 {
            out.push_str("      <attributes>\n");
            out.push_str(&format!("        <divisions>{DIVISIONS}</divisions>\n"));
            out.push_str(&format!(
                "        <key><fifths>{}</fifths></key>\n",
                score.fifths
            ));
            if score.meter.0 > 0 {
                out.push_str(&format!(
                    "        <time><beats>{}</beats><beat-type>{}</beat-type></time>\n",
                    score.meter.0, score.meter.1
                ));
            }
            out.push_str(
                "        <clef><sign>G</sign><line>2</line></clef>\n      </attributes>\n",
            );
            out.push_str(&format!(
                "      <direction placement=\"above\"><direction-type><metronome>\
                 <beat-unit>quarter</beat-unit><per-minute>{:.0}</per-minute></metronome>\
                 </direction-type><sound tempo=\"{:.0}\"/></direction>\n",
                score.tempo_bpm, score.tempo_bpm
            ));
        }
        // Voices in this measure, each written in turn with
        // <backup> between them (standard MusicXML practice).
        let mut voices: Vec<u8> = events
            .iter()
            .filter(|e| e.start >= measure_start && e.start < measure_end)
            .map(|e| e.voice)
            .collect();
        voices.sort_unstable();
        voices.dedup();
        if voices.is_empty() {
            voices.push(0);
        }
        for (voice_index, voice) in voices.iter().enumerate() {
            if voice_index > 0 {
                out.push_str(&format!(
                    "      <backup><duration>{}</duration></backup>\n",
                    (bar_beats * DIVISIONS as f64).round() as i64
                ));
            }
            let mut cursor = measure_start;
            for event in events
                .iter()
                .filter(|e| e.voice == *voice && e.start >= measure_start && e.start < measure_end)
            {
                if event.start > cursor + 0.001 {
                    // Gap (another voice filled it): forward.
                    let gap = ((event.start - cursor) * DIVISIONS as f64).round() as i64;
                    if gap > 0 {
                        out.push_str(&format!(
                            "      <forward><duration>{gap}</duration><voice>{}</voice></forward>\n",
                            voice + 1
                        ));
                    }
                    cursor = event.start;
                }
                write_musicxml_event(&mut out, event);
                cursor = cursor.max(event.end());
            }
            if cursor < measure_start + 0.001 {
                // Empty measure / voice: a whole-measure rest.
                let duration = (bar_beats * DIVISIONS as f64).round() as i64;
                out.push_str(&format!(
                    "      <note><rest measure=\"yes\"/><duration>{duration}</duration>\
                     <voice>{}</voice></note>\n",
                    voice + 1
                ));
            }
        }
        out.push_str("    </measure>\n");
    }
    out.push_str("  </part>\n</score-partwise>\n");
    out
}

fn write_musicxml_event(out: &mut String, event: &Event) {
    let duration = ((event.dur * DIVISIONS as f64).round() as i64).max(1);
    let (type_name, dots) = note_type(event.dur);
    let pitches = event.kind.pitches();
    if pitches.is_empty() {
        out.push_str(&format!(
            "      <note><rest/><duration>{duration}</duration><voice>{}</voice>\
             <type>{type_name}</type>{}</note>\n",
            event.voice + 1,
            "<dot/>".repeat(dots)
        ));
        return;
    }
    for (index, pitch) in pitches.iter().enumerate() {
        out.push_str("      <note>");
        if index > 0 {
            out.push_str("<chord/>");
        }
        if event.grace {
            out.push_str("<grace/>");
        }
        out.push_str(&format!(
            "<pitch><step>{}</step>{}<octave>{}</octave></pitch>",
            pitch.step,
            if pitch.alter != 0 {
                format!("<alter>{}</alter>", pitch.alter)
            } else {
                String::new()
            },
            pitch.octave
        ));
        if !event.grace {
            out.push_str(&format!("<duration>{duration}</duration>"));
        }
        if event.tie_stop {
            out.push_str("<tie type=\"stop\"/>");
        }
        if event.tie_start {
            out.push_str("<tie type=\"start\"/>");
        }
        out.push_str(&format!("<voice>{}</voice>", event.voice + 1));
        out.push_str(&format!("<type>{type_name}</type>"));
        out.push_str(&"<dot/>".repeat(dots));
        if let Some(alter) = pitch.explicit_alter {
            let accidental = match alter {
                2 => "double-sharp",
                1 => "sharp",
                0 => "natural",
                -1 => "flat",
                _ => "flat-flat",
            };
            out.push_str(&format!("<accidental>{accidental}</accidental>"));
        }
        if let (Some(string), Some(fret)) = (pitch.string, pitch.fret) {
            out.push_str(&format!(
                "<notations><technical><string>{}</string><fret>{}</fret></technical></notations>",
                string + 1,
                fret
            ));
        }
        if index == 0
            && let Some(lyric) = &event.lyric
        {
            out.push_str(&format!(
                "<lyric><text>{}</text></lyric>",
                xml_escape(lyric)
            ));
        }
        out.push_str("</note>\n");
    }
    if let Some(symbol) = &event.chord_symbol {
        // Harmony before the note would be ideal; MuseScore also
        // accepts it after within the same measure position via
        // offset — keep it simple and put a words direction.
        out.push_str(&format!(
            "      <direction placement=\"above\"><direction-type><words>{}</words>\
             </direction-type></direction>\n",
            xml_escape(symbol)
        ));
    }
}

/// Standard MIDI File (format 0, PPQ 480), written by hand:
/// tempo, time/key signature, note on/off with ties merged.
pub fn export_midi(score: &Score) -> Vec<u8> {
    let events = score.playback_events();
    // (tick, order, bytes) — note-offs before note-ons at a tick.
    let mut messages: Vec<(u64, u8, Vec<u8>)> = Vec::new();
    let tick = |beats: f64| (beats * DIVISIONS as f64).round().max(0.0) as u64;
    // Tempo meta.
    let micros = (60_000_000.0 / score.tempo_bpm.max(1.0)).round() as u32;
    messages.push((
        0,
        0,
        vec![
            0xFF,
            0x51,
            0x03,
            (micros >> 16) as u8,
            (micros >> 8) as u8,
            micros as u8,
        ],
    ));
    if score.meter.0 > 0 && score.meter.1 > 0 {
        let denominator_power = score.meter.1.ilog2() as u8;
        messages.push((
            0,
            0,
            vec![0xFF, 0x58, 0x04, score.meter.0, denominator_power, 24, 8],
        ));
    }
    messages.push((0, 0, vec![0xFF, 0x59, 0x02, score.fifths as u8, 0]));
    if !score.title.is_empty() {
        let mut meta = vec![0xFF, 0x03];
        meta.extend(vlq(score.title.len() as u64));
        meta.extend(score.title.bytes());
        messages.push((0, 0, meta));
    }
    for (start, dur, pitch, voice) in merged_notes(&events) {
        let channel = voice.min(15);
        let note = pitch.midi.clamp(0, 127) as u8;
        messages.push((tick(start), 1, vec![0x90 | channel, note, 88]));
        messages.push((tick(start + dur), 0, vec![0x80 | channel, note, 0]));
    }
    messages.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut track = Vec::new();
    let mut last_tick = 0u64;
    for (at, _, bytes) in messages {
        track.extend(vlq(at - last_tick));
        last_tick = at;
        track.extend(bytes);
    }
    track.extend(vlq(0));
    track.extend([0xFF, 0x2F, 0x00]); // end of track

    let mut out = Vec::new();
    out.extend(b"MThd");
    out.extend(6u32.to_be_bytes());
    out.extend(0u16.to_be_bytes()); // format 0
    out.extend(1u16.to_be_bytes()); // one track
    out.extend((DIVISIONS as u16).to_be_bytes());
    out.extend(b"MTrk");
    out.extend((track.len() as u32).to_be_bytes());
    out.extend(track);
    out
}

fn vlq(mut value: u64) -> Vec<u8> {
    let mut bytes = vec![(value & 0x7F) as u8];
    value >>= 7;
    while value > 0 {
        bytes.push(((value & 0x7F) as u8) | 0x80);
        value >>= 7;
    }
    bytes.reverse();
    bytes
}

/// Notes with ties merged: (start, dur, pitch, voice).
pub fn merged_notes(events: &[Event]) -> Vec<(f64, f64, Pitch, u8)> {
    let mut notes: Vec<(f64, f64, Pitch, u8)> = Vec::new();
    // Open tied notes by (voice, midi) -> index in `notes`.
    let mut open: HashMap<(u8, i32), usize> = HashMap::new();
    let mut sorted: Vec<&Event> = events.iter().collect();
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.voice.cmp(&b.voice)));
    for event in sorted {
        for pitch in event.kind.pitches() {
            let key = (event.voice, pitch.midi);
            if event.tie_stop
                && let Some(&index) = open.get(&key)
            {
                notes[index].1 = event.end() - notes[index].0;
                if !event.tie_start {
                    open.remove(&key);
                }
                continue;
            }
            let index = notes.len();
            notes.push((event.start, event.dur.max(0.05), pitch.clone(), event.voice));
            if event.tie_start {
                open.insert(key, index);
            }
        }
    }
    notes
}

// ---- MusicXML import ----

struct XmlNote {
    chord: bool,
    grace: bool,
    rest: bool,
    step: Option<char>,
    alter: i8,
    octave: i32,
    duration: i64,
    voice: u8,
    tie_start: bool,
    tie_stop: bool,
    lyric: Option<String>,
}

/// Imports a MusicXML document (uncompressed `.musicxml`/`.xml`;
/// `.mxl` zip containers are diagnosed by the caller). First
/// part only; further parts become extra voices when present.
pub fn import_musicxml(source: &str) -> Result<Score, String> {
    if !source.contains("<score-partwise") && !source.contains("<score-timewise") {
        return Err("这不是 MusicXML 文件（没找到 score-partwise）".to_owned());
    }
    let mut score = Score {
        kind: ScoreKind::Abc,
        ..Score::default()
    };
    let mut divisions = DIVISIONS;
    let mut cursor = 0.0f64;
    let mut bar = 0usize;
    let mut part_index = 0u8;
    let mut in_part = false;
    let mut current: Option<XmlNote> = None;
    let mut last_start = 0.0f64;
    let mut saw_note = false;
    let mut in_backup = false;
    let mut in_forward = false;

    for token in xml_tokens(source) {
        match token {
            XmlToken::Open(name, attrs) => match name.as_str() {
                "part" => {
                    in_part = true;
                    cursor = 0.0;
                    bar = 0;
                }
                "measure" if in_part => {
                    if saw_note || bar > 0 {
                        bar += 1;
                    }
                    while score.bar_starts.len() <= bar {
                        score.bar_starts.push(cursor);
                    }
                }
                "note" if in_part => {
                    current = Some(XmlNote {
                        chord: false,
                        grace: false,
                        rest: false,
                        step: None,
                        alter: 0,
                        octave: 4,
                        duration: 0,
                        voice: part_index,
                        tie_start: false,
                        tie_stop: false,
                        lyric: None,
                    });
                }
                "chord" => {
                    if let Some(note) = &mut current {
                        note.chord = true;
                    }
                }
                "grace" => {
                    if let Some(note) = &mut current {
                        note.grace = true;
                    }
                }
                "rest" => {
                    if let Some(note) = &mut current {
                        note.rest = true;
                    }
                }
                "tie" => {
                    if let Some(note) = &mut current {
                        match attr(&attrs, "type") {
                            Some("start") => note.tie_start = true,
                            Some("stop") => note.tie_stop = true,
                            _ => {}
                        }
                    }
                }
                "backup" => in_backup = true,
                "forward" => in_forward = true,
                "sound" => {
                    if let Some(tempo) = attr(&attrs, "tempo").and_then(|v| v.parse::<f64>().ok()) {
                        score.tempo_bpm = tempo;
                    }
                }
                _ => {}
            },
            XmlToken::Close(name) => match name.as_str() {
                "backup" => in_backup = false,
                "forward" => in_forward = false,
                "part" => {
                    in_part = false;
                    part_index = part_index.saturating_add(1);
                    if part_index > 0 && score.events.iter().any(|e| e.voice == 0) {
                        // Later parts overlay as extra voices.
                    }
                }
                "note" if in_part => {
                    if let Some(note) = current.take() {
                        saw_note = true;
                        let dur = if note.grace {
                            0.12
                        } else {
                            note.duration as f64 / divisions.max(1) as f64
                        };
                        let start = if note.chord { last_start } else { cursor };
                        if !note.chord && !note.grace {
                            last_start = cursor;
                            cursor += dur;
                        }
                        let kind = if note.rest || note.step.is_none() {
                            EventKind::Rest
                        } else {
                            EventKind::Note(Pitch::new(
                                note.step.unwrap_or('C'),
                                note.alter,
                                note.octave,
                            ))
                        };
                        // Merge chord tones into the previous event.
                        if note.chord
                            && let Some(previous) = score.events.last_mut()
                            && (previous.start - start).abs() < 0.001
                            && !previous.kind.pitches().is_empty()
                            && !kind.pitches().is_empty()
                        {
                            let mut pitches = previous.kind.pitches().to_vec();
                            pitches.extend(kind.pitches().iter().cloned());
                            previous.kind = EventKind::Chord(pitches);
                            continue;
                        }
                        score.events.push(Event {
                            start,
                            dur,
                            voice: note.voice,
                            bar,
                            kind,
                            tie_start: note.tie_start,
                            tie_stop: note.tie_stop,
                            grace: note.grace,
                            lyric: note.lyric,
                            chord_symbol: None,
                            volta: None,
                        });
                    }
                }
                _ => {}
            },
            XmlToken::Text(parent, text) => {
                let text = text.trim();
                if text.is_empty() {
                    continue;
                }
                match parent.as_str() {
                    "work-title" | "movement-title" => score.title = text.to_owned(),
                    "creator" => {
                        if score.composer.is_empty() {
                            score.composer = text.to_owned();
                        }
                    }
                    "divisions" => {
                        if let Ok(value) = text.parse::<i64>() {
                            divisions = value.max(1);
                        }
                    }
                    "fifths" => {
                        if let Ok(value) = text.parse::<i8>() {
                            score.fifths = value.clamp(-7, 7);
                            score.key_label = key_label_for_fifths(score.fifths);
                        }
                    }
                    "beats" => {
                        if let Ok(value) = text.parse::<u8>() {
                            score.meter.0 = value;
                            score.meter_label =
                                format!("{}/{}", score.meter.0, score.meter.1.max(1));
                        }
                    }
                    "beat-type" => {
                        if let Ok(value) = text.parse::<u8>() {
                            score.meter.1 = value;
                            score.meter_label = format!("{}/{}", score.meter.0.max(1), value);
                        }
                    }
                    "per-minute" => {
                        if let Ok(value) = text.parse::<f64>() {
                            score.tempo_bpm = value;
                        }
                    }
                    "step" => {
                        if let Some(note) = &mut current {
                            note.step = text.chars().next();
                        }
                    }
                    "alter" => {
                        if let Some(note) = &mut current {
                            note.alter = text.parse::<f64>().unwrap_or(0.0).round() as i8;
                        }
                    }
                    "octave" => {
                        if let Some(note) = &mut current {
                            note.octave = text.parse().unwrap_or(4);
                        }
                    }
                    "duration" if in_part => {
                        let value: i64 = text.parse().unwrap_or(0);
                        if in_backup {
                            cursor = (cursor - value as f64 / divisions.max(1) as f64).max(0.0);
                        } else if in_forward {
                            cursor += value as f64 / divisions.max(1) as f64;
                        } else if let Some(note) = &mut current {
                            note.duration = value;
                        }
                    }
                    "voice" => {
                        if let Some(note) = &mut current
                            && let Ok(value) = text.parse::<u8>()
                        {
                            note.voice = part_index * 4 + value.saturating_sub(1);
                        }
                    }
                    "backup" => {}
                    "text" => {
                        if let Some(note) = &mut current
                            && note.lyric.is_none()
                        {
                            note.lyric = Some(text.to_owned());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if score.events.is_empty() {
        return Err("MusicXML 里没找到音符".to_owned());
    }
    score.bars = bar + 1;
    score
        .events
        .sort_by(|a, b| a.start.total_cmp(&b.start).then(a.voice.cmp(&b.voice)));
    if part_index > 1 {
        score.diagnostics.push(format!(
            "MusicXML 有 {part_index} 个声部（part），已叠为多声部单谱表"
        ));
    }
    score.support = Support {
        grade: "大体完整",
        notes: vec![
            "MusicXML 导入保留音高/节奏/调号/拍号/速度/连音线，排版细节（力度、滑音、多谱表）近似"
                .to_owned(),
        ],
    };
    Ok(score)
}

fn key_label_for_fifths(fifths: i8) -> String {
    match fifths {
        0 => "C",
        1 => "G",
        2 => "D",
        3 => "A",
        4 => "E",
        5 => "B",
        6 => "F#",
        7 => "C#",
        -1 => "F",
        -2 => "Bb",
        -3 => "Eb",
        -4 => "Ab",
        -5 => "Db",
        -6 => "Gb",
        _ => "Cb",
    }
    .to_owned()
}

enum XmlToken {
    Open(String, String),
    Close(String),
    /// (parent element, text)
    Text(String, String),
}

fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let start = attrs.find(&needle)? + needle.len();
    let end = attrs[start..].find('"')? + start;
    Some(&attrs[start..end])
}

/// Minimal XML tokenizer: tags + text with parent tracking.
/// Enough for MusicXML; not a general XML parser (no entity
/// expansion beyond the five predefined ones).
fn xml_tokens(source: &str) -> Vec<XmlToken> {
    let mut tokens = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut rest = source;
    while let Some(open) = rest.find('<') {
        let text = &rest[..open];
        if !text.trim().is_empty()
            && let Some(parent) = stack.last()
        {
            tokens.push(XmlToken::Text(parent.clone(), xml_unescape(text)));
        }
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let tag = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let tag = tag.trim();
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim().to_owned();
            if stack.last() == Some(&name) {
                stack.pop();
            }
            tokens.push(XmlToken::Close(name));
        } else if let Some(tag) = tag.strip_suffix('/') {
            let (name, attrs) = split_tag(tag.trim());
            tokens.push(XmlToken::Open(name.clone(), attrs));
            tokens.push(XmlToken::Close(name));
        } else {
            let (name, attrs) = split_tag(tag);
            stack.push(name.clone());
            tokens.push(XmlToken::Open(name, attrs));
        }
    }
    tokens
}

fn split_tag(tag: &str) -> (String, String) {
    match tag.split_once(char::is_whitespace) {
        Some((name, attrs)) => (name.to_owned(), attrs.to_owned()),
        None => (tag.to_owned(), String::new()),
    }
}

fn xml_unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

// ---- ABC export ----

/// Renders any score as ABC text (unit 1/8), e.g. to turn a
/// gongche/tab block or an imported MusicXML into an editable
/// ```abc block.
pub fn to_abc(score: &Score) -> String {
    let mut out = String::new();
    out.push_str("X:1\n");
    if !score.title.is_empty() {
        out.push_str(&format!("T:{}\n", score.title));
    }
    if !score.composer.is_empty() {
        out.push_str(&format!("C:{}\n", score.composer));
    }
    if score.meter.0 > 0 {
        out.push_str(&format!("M:{}/{}\n", score.meter.0, score.meter.1));
    }
    out.push_str("L:1/8\n");
    out.push_str(&format!("Q:1/4={:.0}\n", score.tempo_bpm));
    out.push_str(&format!(
        "K:{}\n",
        if score.key_label.is_empty() {
            "C"
        } else {
            &score.key_label
        }
    ));
    let mut voices: Vec<u8> = score.events.iter().map(|e| e.voice).collect();
    voices.sort_unstable();
    voices.dedup();
    for voice in voices {
        if voices_len(score) > 1 {
            out.push_str(&format!("V:{}\n", voice + 1));
        }
        let mut bar_alters: HashMap<(char, i32), i8> = HashMap::new();
        let mut current_bar = usize::MAX;
        let mut line_len = 0usize;
        for event in score.events.iter().filter(|e| e.voice == voice) {
            if event.bar != current_bar {
                if current_bar != usize::MAX {
                    out.push_str(" | ");
                    line_len += 3;
                }
                current_bar = event.bar;
                bar_alters.clear();
            }
            let mut token = String::new();
            if let Some(symbol) = &event.chord_symbol {
                token.push_str(&format!("\"{symbol}\""));
            }
            let pitches = event.kind.pitches();
            if pitches.is_empty() {
                token.push('z');
            } else if pitches.len() == 1 {
                token.push_str(&abc_pitch(&pitches[0], score.fifths, &mut bar_alters));
            } else {
                token.push('[');
                for pitch in pitches {
                    token.push_str(&abc_pitch(pitch, score.fifths, &mut bar_alters));
                }
                token.push(']');
            }
            token.push_str(&abc_duration(event.dur));
            if event.tie_start {
                token.push('-');
            }
            out.push_str(&token);
            out.push(' ');
            line_len += token.len() + 1;
            if line_len > 72 {
                out.push('\n');
                line_len = 0;
            }
        }
        out.push_str(" |]\n");
    }
    out
}

fn voices_len(score: &Score) -> usize {
    let mut voices: Vec<u8> = score.events.iter().map(|e| e.voice).collect();
    voices.sort_unstable();
    voices.dedup();
    voices.len()
}

fn abc_pitch(pitch: &Pitch, fifths: i8, bar_alters: &mut HashMap<(char, i32), i8>) -> String {
    let mut out = String::new();
    let expected = bar_alters
        .get(&(pitch.step, pitch.octave))
        .copied()
        .unwrap_or_else(|| key_alter(fifths, pitch.step));
    if pitch.alter != expected {
        out.push_str(match pitch.alter {
            2 => "^^",
            1 => "^",
            0 => "=",
            -1 => "_",
            _ => "__",
        });
        bar_alters.insert((pitch.step, pitch.octave), pitch.alter);
    }
    if pitch.octave >= 5 {
        out.push(pitch.step.to_ascii_lowercase());
        for _ in 5..pitch.octave {
            out.push('\'');
        }
    } else {
        out.push(pitch.step);
        for _ in pitch.octave..4 {
            out.push(',');
        }
    }
    out
}

/// Duration in beats -> ABC suffix at L:1/8 (unit = 0.5 beat).
fn abc_duration(dur_beats: f64) -> String {
    let units = dur_beats / 0.5;
    if (units - units.round()).abs() < 0.01 {
        let whole = units.round() as i64;
        if whole <= 1 {
            if whole == 1 {
                return String::new();
            }
            return "/2".to_owned();
        }
        return whole.to_string();
    }
    // Rational approximation with denominator up to 8.
    for den in [2i64, 3, 4, 6, 8] {
        let num = (units * den as f64).round() as i64;
        if num > 0 && (num as f64 / den as f64 - units).abs() < 0.02 {
            return format!("{num}/{den}");
        }
    }
    String::new()
}

/// Spelling helper re-exported for the UI (tab pitch names).
pub fn pitch_name(pitch: &Pitch) -> String {
    let accidental = match pitch.alter {
        2 => "𝄪",
        1 => "#",
        0 => "",
        -1 => "b",
        _ => "𝄫",
    };
    format!("{}{}{}", pitch.step, accidental, pitch.octave)
}

#[allow(dead_code)]
fn _spell(midi: i32) -> Pitch {
    spell_midi(midi, false)
}

#[cfg(test)]
mod tests {
    use super::super::{ScoreKind, parse_score};
    use super::*;

    #[test]
    fn musicxml_round_trip_keeps_notes() {
        let score = parse_score(
            ScoreKind::Abc,
            "T:Test\nM:3/4\nL:1/4\nQ:1/4=90\nK:G\nD E F# | G2 z |\n",
        );
        let xml = export_musicxml(&score);
        assert!(xml.contains("<fifths>1</fifths>"));
        assert!(xml.contains("<work-title>Test</work-title>"));
        let back = import_musicxml(&xml).expect("import own export");
        let midis: Vec<i32> = back
            .events
            .iter()
            .flat_map(|e| e.kind.pitches().iter().map(|p| p.midi))
            .collect();
        assert_eq!(midis, vec![62, 64, 66, 67]);
        assert_eq!(back.meter, (3, 4));
        assert_eq!(back.tempo_bpm, 90.0);
        assert_eq!(back.title, "Test");
    }

    #[test]
    fn midi_file_is_well_formed() {
        let score = parse_score(ScoreKind::Abc, "K:C\nL:1/4\nC E G c |\n");
        let midi = export_midi(&score);
        assert_eq!(&midi[0..4], b"MThd");
        assert_eq!(&midi[14..18], b"MTrk");
        // Note-on for middle C (0x90 60) and end-of-track meta.
        assert!(midi.windows(2).any(|w| w == [0x90, 60]));
        assert!(midi.ends_with(&[0xFF, 0x2F, 0x00]));
    }

    #[test]
    fn gongche_converts_to_abc_and_back() {
        let score = parse_score(ScoreKind::Gongche, "调: D\n上 尺 工 六 |\n");
        let abc = to_abc(&score);
        assert!(abc.contains("K:D"), "{abc}");
        let back = parse_score(ScoreKind::Abc, &abc);
        let midis: Vec<i32> = back
            .events
            .iter()
            .flat_map(|e| e.kind.pitches().iter().map(|p| p.midi))
            .collect();
        assert_eq!(midis, vec![62, 64, 66, 69]);
    }
}
