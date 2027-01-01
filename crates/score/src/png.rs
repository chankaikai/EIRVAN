//! Transparent PNG rendering of a score (copy-as-image).
//! Hand-drawn rasterization of the same layout the UI uses,
//! hand-written PNG encoder (stored zlib blocks — larger files,
//! zero dependencies). Background is fully transparent; ink is
//! the caller's theme foreground so the paste matches the
//! document it lands in. Tab renders fret numbers, gongche
//! renders jianpu digits with octave dots (Chinese glyphs are
//! not rasterized; the block itself keeps the characters).

use super::layout::{LINE_GAP, STAFF_TOP, layout_staff, position_y, treble_key_position};
use super::{Score, ScoreKind};

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>, // RGBA
    ink: (u8, u8, u8),
}

impl Canvas {
    fn new(width: usize, height: usize, ink: (u8, u8, u8)) -> Canvas {
        Canvas {
            width,
            height,
            pixels: vec![0; width * height * 4],
            ink,
        }
    }

    fn set(&mut self, x: i32, y: i32, alpha: u8) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let at = (y as usize * self.width + x as usize) * 4;
        let existing = self.pixels[at + 3];
        let alpha = alpha.max(existing);
        self.pixels[at] = self.ink.0;
        self.pixels[at + 1] = self.ink.1;
        self.pixels[at + 2] = self.ink.2;
        self.pixels[at + 3] = alpha;
    }

    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, thickness: f32) {
        let steps = ((x2 - x1).abs().max((y2 - y1).abs()) * 2.0).ceil() as i32;
        let radius = (thickness / 2.0).ceil() as i32;
        for step in 0..=steps.max(1) {
            let t = step as f32 / steps.max(1) as f32;
            let x = x1 + (x2 - x1) * t;
            let y = y1 + (y2 - y1) * t;
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    if (dx * dx + dy * dy) as f32 <= (thickness / 2.0 + 0.5).powi(2) {
                        self.set(x.round() as i32 + dx, y.round() as i32 + dy, 255);
                    }
                }
            }
        }
    }

    fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, filled: bool) {
        let x0 = (cx - rx - 1.0).floor() as i32;
        let x1 = (cx + rx + 1.0).ceil() as i32;
        let y0 = (cy - ry - 1.0).floor() as i32;
        let y1 = (cy + ry + 1.0).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                // Slight tilt like a real note head.
                let dx = (x as f32 - cx) / rx;
                let dy = ((y as f32 - cy) + (x as f32 - cx) * 0.18) / ry;
                let d = dx * dx + dy * dy;
                if filled {
                    if d <= 1.0 {
                        self.set(x, y, 255);
                    }
                } else if (0.45..=1.0).contains(&d) {
                    self.set(x, y, 255);
                }
            }
        }
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        for yy in y.round() as i32..(y + h).round() as i32 {
            for xx in x.round() as i32..(x + w).round() as i32 {
                self.set(xx, yy, 255);
            }
        }
    }

    /// Tiny 3x5 bitmap text (digits and basic letters) at scale.
    fn text(&mut self, x: f32, y: f32, text: &str, scale: f32) {
        let mut cursor = x;
        for ch in text.chars() {
            if let Some(glyph) = glyph(ch) {
                for (row, bits) in glyph.iter().enumerate() {
                    for col in 0..3 {
                        if bits & (0b100 >> col) != 0 {
                            self.rect(
                                cursor + col as f32 * scale,
                                y + row as f32 * scale,
                                scale,
                                scale,
                            );
                        }
                    }
                }
            }
            cursor += 4.0 * scale;
        }
    }

    fn text_width(text: &str, scale: f32) -> f32 {
        text.chars().count() as f32 * 4.0 * scale
    }
}

fn glyph(ch: char) -> Option<[u8; 5]> {
    Some(match ch {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        'C' => [0b111, 0b100, 0b100, 0b100, 0b111],
        'G' => [0b111, 0b100, 0b101, 0b101, 0b111],
        'e' => [0b111, 0b100, 0b111, 0b100, 0b111],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'A' => [0b111, 0b101, 0b111, 0b101, 0b101],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        '#' => [0b101, 0b111, 0b101, 0b111, 0b101],
        'b' => [0b100, 0b100, 0b110, 0b101, 0b110],
        '/' => [0b001, 0b001, 0b010, 0b100, 0b100],
        '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        '.' => [0b000, 0b000, 0b000, 0b000, 0b010],
        _ => return None,
    })
}

/// Renders the score to a transparent PNG at 2x scale.
pub fn render_png_transparent(score: &Score, ink: (u8, u8, u8)) -> Vec<u8> {
    let scale = 2.0f32;
    match score.kind {
        ScoreKind::Tab => render_tab_png(score, ink, scale),
        ScoreKind::Gongche => render_gongche_png(score, ink, scale),
        ScoreKind::Abc => render_staff_png(score, ink, scale),
    }
}

fn render_staff_png(score: &Score, ink: (u8, u8, u8), scale: f32) -> Vec<u8> {
    let layout = layout_staff(score, 860.0);
    let title_h = if score.title.is_empty() { 0.0 } else { 26.0 };
    let width = (layout.width * scale) as usize;
    let height = ((layout.height + title_h + 12.0) * scale) as usize;
    let mut canvas = Canvas::new(width, height, ink);
    let s = |v: f32| v * scale;
    if !score.title.is_empty() {
        // ASCII part of the title only (bitmap font).
        let ascii: String = score.title.chars().filter(|c| c.is_ascii()).collect();
        if !ascii.trim().is_empty() {
            let w = Canvas::text_width(&ascii, 2.2 * scale);
            canvas.text((width as f32 - w) / 2.0, s(6.0), &ascii, 2.2 * scale);
        }
    }
    for system in &layout.systems {
        let top = title_h + system.top;
        // Staff lines.
        for line in 0..5 {
            let y = top + STAFF_TOP + line as f32 * LINE_GAP;
            canvas.line(s(system.left), s(y), s(system.right), s(y), 1.1 * scale);
        }
        // Opening barline + barlines.
        canvas.line(
            s(system.left),
            s(top + STAFF_TOP),
            s(system.left),
            s(top + STAFF_TOP + 4.0 * LINE_GAP),
            1.4 * scale,
        );
        for bar_x in &system.bar_xs {
            canvas.line(
                s(*bar_x),
                s(top + STAFF_TOP),
                s(*bar_x),
                s(top + STAFF_TOP + 4.0 * LINE_GAP),
                1.1 * scale,
            );
        }
        // Clef: a stylised G swirl (circle + stem + hook).
        let clef_x = system.left + 16.0;
        let clef_y = top + STAFF_TOP + position_y(2);
        canvas.ellipse(s(clef_x), s(clef_y), s(7.0), s(6.0), false);
        canvas.line(
            s(clef_x + 3.0),
            s(top + STAFF_TOP - 12.0),
            s(clef_x + 3.0),
            s(top + STAFF_TOP + 4.0 * LINE_GAP + 10.0),
            1.6 * scale,
        );
        canvas.ellipse(
            s(clef_x),
            s(top + STAFF_TOP + 4.0 * LINE_GAP + 8.0),
            s(5.0),
            s(4.0),
            false,
        );
        if system.first {
            // Key signature accidentals.
            let mut kx = system.left + 30.0;
            for (step, alter) in super::key_accidentals(score.fifths) {
                let position = treble_key_position(step, alter);
                let y = top + STAFF_TOP + position_y(position);
                draw_accidental(&mut canvas, s(kx), s(y), alter, scale);
                kx += 10.0;
            }
            // Meter.
            if score.meter.0 > 0 {
                let mx = kx + 2.0;
                canvas.text(
                    s(mx),
                    s(top + STAFF_TOP + 1.0),
                    &score.meter.0.to_string(),
                    2.6 * scale,
                );
                canvas.text(
                    s(mx),
                    s(top + STAFF_TOP + 2.0 * LINE_GAP + 1.0),
                    &score.meter.1.to_string(),
                    2.6 * scale,
                );
            }
        }
        for note in &system.notes {
            if note.is_rest {
                let y = top + STAFF_TOP + 2.0 * LINE_GAP;
                canvas.line(
                    s(note.x - 4.0),
                    s(y - 6.0),
                    s(note.x + 4.0),
                    s(y + 2.0),
                    1.6 * scale,
                );
                canvas.ellipse(s(note.x + 2.0), s(y + 5.0), s(3.4), s(2.6), true);
                continue;
            }
            for ledger_y in &note.ledger {
                canvas.line(
                    s(note.x - 9.0),
                    s(top + ledger_y),
                    s(note.x + 9.0),
                    s(top + ledger_y),
                    1.1 * scale,
                );
            }
            for (head_y, accidental) in &note.heads {
                if let Some(alter) = accidental {
                    draw_accidental(
                        &mut canvas,
                        s(note.x - 15.0),
                        s(top + head_y),
                        *alter,
                        scale,
                    );
                }
                let r = if note.grace { 4.2 } else { 5.6 };
                canvas.ellipse(s(note.x), s(top + head_y), s(r), s(r * 0.72), note.filled);
            }
            if let Some(stem_end) = note.stem_end {
                let stem_x = if note.stem_up {
                    note.x + 5.2
                } else {
                    note.x - 5.2
                };
                let head_y = if note.stem_up {
                    note.heads.iter().map(|(y, _)| *y).fold(f32::MAX, f32::min)
                } else {
                    note.heads.iter().map(|(y, _)| *y).fold(f32::MIN, f32::max)
                };
                canvas.line(
                    s(stem_x),
                    s(top + head_y),
                    s(stem_x),
                    s(top + stem_end),
                    1.3 * scale,
                );
                // Flags.
                for flag in 0..note.flags {
                    let fy = stem_end
                        + if note.stem_up {
                            flag as f32 * 7.0
                        } else {
                            -(flag as f32) * 7.0
                        };
                    let dir = if note.stem_up { 1.0 } else { -1.0 };
                    canvas.line(
                        s(stem_x),
                        s(top + fy),
                        s(stem_x + 8.0),
                        s(top + fy + dir * 9.0),
                        1.8 * scale,
                    );
                }
            }
            if note.dots > 0
                && let Some((head_y, _)) = note.heads.first()
            {
                canvas.ellipse(
                    s(note.x + 11.0),
                    s(top + head_y - 2.0),
                    s(1.8),
                    s(1.8),
                    true,
                );
            }
        }
        for (x1, y1, x2, y2, count) in &system.beams {
            for beam in 0..*count {
                let offset = beam as f32 * 6.0;
                let dir = if y1 < &STAFF_TOP { 1.0 } else { -1.0 };
                canvas.line(
                    s(x1 + 5.2),
                    s(top + y1 + dir * offset),
                    s(x2 + 5.2),
                    s(top + y2 + dir * offset),
                    3.4 * scale,
                );
            }
        }
    }
    encode_png(&canvas)
}

fn draw_accidental(canvas: &mut Canvas, x: f32, y: f32, alter: i8, scale: f32) {
    match alter {
        1 | 2 => {
            for _ in 0..alter {
                canvas.line(x, y - 7.0 * scale, x, y + 7.0 * scale, 1.2 * scale);
                canvas.line(
                    x + 4.0 * scale,
                    y - 7.0 * scale,
                    x + 4.0 * scale,
                    y + 7.0 * scale,
                    1.2 * scale,
                );
                canvas.line(
                    x - 1.5 * scale,
                    y - 2.0 * scale,
                    x + 5.5 * scale,
                    y - 3.5 * scale,
                    2.0 * scale,
                );
                canvas.line(
                    x - 1.5 * scale,
                    y + 3.5 * scale,
                    x + 5.5 * scale,
                    y + 2.0 * scale,
                    2.0 * scale,
                );
            }
        }
        -1 | -2 => {
            canvas.line(x, y - 8.0 * scale, x, y + 4.0 * scale, 1.3 * scale);
            canvas.ellipse(
                x + 3.0 * scale,
                y + 1.0 * scale,
                3.2 * scale,
                3.6 * scale,
                false,
            );
        }
        _ => {
            canvas.line(x, y - 7.0 * scale, x, y + 5.0 * scale, 1.2 * scale);
            canvas.line(
                x + 4.0 * scale,
                y - 5.0 * scale,
                x + 4.0 * scale,
                y + 7.0 * scale,
                1.2 * scale,
            );
            canvas.line(
                x,
                y - 2.0 * scale,
                x + 4.0 * scale,
                y - 3.0 * scale,
                2.0 * scale,
            );
            canvas.line(
                x,
                y + 3.0 * scale,
                x + 4.0 * scale,
                y + 2.0 * scale,
                2.0 * scale,
            );
        }
    }
}

fn render_tab_png(score: &Score, ink: (u8, u8, u8), scale: f32) -> Vec<u8> {
    let strings = score.tuning.len().max(6);
    let events: Vec<&super::Event> = score.events.iter().collect();
    let per_row = 28usize;
    let rows = events.len().div_ceil(per_row).max(1);
    let row_h = (strings as f32) * 15.0 + 34.0;
    let width = (860.0 * scale) as usize;
    let height = ((rows as f32 * row_h + 16.0) * scale) as usize;
    let mut canvas = Canvas::new(width, height, ink);
    let s = |v: f32| v * scale;
    for row in 0..rows {
        let top = 12.0 + row as f32 * row_h;
        for string in 0..strings {
            let y = top + string as f32 * 15.0;
            canvas.line(s(34.0), s(y), s(844.0), s(y), 1.1 * scale);
            let label = score
                .tab_lines
                .get(string)
                .map(|line| line.label.clone())
                .unwrap_or_default();
            if !label.is_empty() {
                canvas.text(s(8.0), s(y - 5.0), &label, 2.0 * scale);
            }
        }
        for (slot, event) in events.iter().skip(row * per_row).take(per_row).enumerate() {
            let x = 52.0 + slot as f32 * 28.0;
            for pitch in event.kind.pitches() {
                if let (Some(string), Some(fret)) = (pitch.string, pitch.fret) {
                    let y = top + f32::from(string) * 15.0;
                    let text = fret.to_string();
                    let w = Canvas::text_width(&text, 2.2 * scale);
                    // Clear the line behind the number (alpha 0).
                    canvas.clear_rect(s(x - w / 2.0 - 2.0), s(y - 7.0), w + 4.0 * scale, s(14.0));
                    canvas.text(s(x) - w / 2.0, s(y - 5.5), &text, 2.2 * scale);
                }
            }
        }
    }
    encode_png(&canvas)
}

fn render_gongche_png(score: &Score, ink: (u8, u8, u8), scale: f32) -> Vec<u8> {
    let per_row = 16usize;
    let rows = score.events.len().div_ceil(per_row).max(1);
    let width = (860.0 * scale) as usize;
    let height = ((rows as f32 * 64.0 + 16.0) * scale) as usize;
    let mut canvas = Canvas::new(width, height, ink);
    let s = |v: f32| v * scale;
    for (index, event) in score.events.iter().enumerate() {
        let row = index / per_row;
        let slot = index % per_row;
        let x = 30.0 + slot as f32 * 50.0;
        let y = 24.0 + row as f32 * 64.0;
        if let Some(pitch) = event.kind.pitches().first()
            && let Some((degree, octave)) = pitch.jianpu
        {
            canvas.text(s(x), s(y), &degree.to_string(), 4.0 * scale);
            if octave > 0 {
                canvas.ellipse(s(x + 6.0), s(y - 8.0), s(2.2), s(2.2), true);
            }
            if octave < 0 {
                canvas.ellipse(s(x + 6.0), s(y + 28.0), s(2.2), s(2.2), true);
            }
            if event.dur >= 2.0 {
                canvas.line(
                    s(x + 18.0),
                    s(y + 10.0),
                    s(x + 34.0),
                    s(y + 10.0),
                    1.6 * scale,
                );
            }
            if event.dur <= 0.5 {
                canvas.line(s(x), s(y + 24.0), s(x + 12.0), s(y + 24.0), 1.6 * scale);
            }
        } else {
            canvas.text(s(x), s(y), "0", 4.0 * scale);
        }
    }
    encode_png(&canvas)
}

impl Canvas {
    fn clear_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        for yy in y.round() as i32..(y + h).round() as i32 {
            for xx in x.round() as i32..(x + w).round() as i32 {
                if xx >= 0 && yy >= 0 && (xx as usize) < self.width && (yy as usize) < self.height {
                    let at = (yy as usize * self.width + xx as usize) * 4;
                    self.pixels[at + 3] = 0;
                }
            }
        }
    }
}

// ---- PNG encoder (stored zlib) ----

fn encode_png(canvas: &Canvas) -> Vec<u8> {
    let mut raw = Vec::with_capacity((canvas.width * 4 + 1) * canvas.height);
    for y in 0..canvas.height {
        raw.push(0); // filter: none
        raw.extend_from_slice(&canvas.pixels[y * canvas.width * 4..(y + 1) * canvas.width * 4]);
    }
    let mut out = Vec::new();
    out.extend([137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::new();
    ihdr.extend((canvas.width as u32).to_be_bytes());
    ihdr.extend((canvas.height as u32).to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib_stored(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(kind);
    out.extend(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend(kind);
    crc_data.extend(data);
    out.extend(crc32(&crc_data).to_be_bytes());
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut chunks = data.chunks(65_535).peekable();
    if data.is_empty() {
        out.extend([1, 0, 0, 0xFF, 0xFF]);
    }
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        out.push(u8::from(last));
        out.extend((chunk.len() as u16).to_le_bytes());
        out.extend((!(chunk.len() as u16)).to_le_bytes());
        out.extend(chunk);
    }
    out.extend(adler32(data).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::super::{ScoreKind, parse_score};
    use super::*;

    #[test]
    fn png_is_transparent_and_well_formed() {
        let score = parse_score(
            ScoreKind::Abc,
            "T:Test\nM:4/4\nL:1/4\nK:G\nD E F G | A B c2 |\n",
        );
        let png = render_png_transparent(&score, (20, 20, 20));
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert!(png.windows(4).any(|w| w == b"IHDR"));
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert!(png.ends_with(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]));
        // Tab and gongche also render.
        let tab = parse_score(
            ScoreKind::Tab,
            "e|-0-3-|\nB|-----|\nG|-----|\nD|-----|\nA|-----|\nE|-----|\n",
        );
        assert_eq!(&render_png_transparent(&tab, (0, 0, 0))[1..4], b"PNG");
        let gongche = parse_score(ScoreKind::Gongche, "上尺工六五\n");
        assert_eq!(&render_png_transparent(&gongche, (0, 0, 0))[1..4], b"PNG");
    }
}
