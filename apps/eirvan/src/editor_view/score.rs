//! Score blocks + spectrum （乐谱与频谱）: ABC / guitar tab /
//! gongche code blocks rendered natively in the preview (staff,
//! six-line tab, jianpu-style gongche — self-drawn GPUI canvas,
//! no webview), synthesized playback with pause / seek /
//! progress, the long pill （复制代码 / 复制透明 PNG / 隐藏）
//! with its secondary menu, MuseScore interchange (MusicXML +
//! MIDI export, MusicXML import), and the transparent spectrum
//! strip above the status bar fed by the real playing samples
//! (score player, ambient music page, ambient loops).
//!
//! Motion （每个操作匹配动效）: every open/close here is an
//! interruptible [`Anim`] — value + target + start stamp, so
//! reversing mid-flight continues from the current pose instead
//! of snapping. Entrances ease out strong from the surface they
//! belong to (menu drops from the pill, spectrum strip rises
//! from the status bar, hide swap crossfades toward the hidden
//! surface); exits run the same path backwards, a touch faster.
//! Reduced mode keeps opacity only and shortens; off (or the
//! remote `animations` switch) lands in the end state. The
//! spectrum canvases repaint element-locally at 24fps reading
//! live bands at paint time, so the shell never re-renders at
//! animation rate for them.

use super::*;
use eirvan_audio::music::PlaybackStatus;
use eirvan_audio::score_player::ScorePlayer;
use eirvan_audio::spectrum::SpectrumSnapshot;
use eirvan_score::{EventKind, Score, ScoreKind};
use eirvan_settings::{AnimationMode, SpectrumStyle};
use gpui::{AnimationExt as _, Hsla, PathBuilder, point};
use std::time::Instant;

/// One action on one score block, dispatched like every other
/// command so the feature gate in `dispatch` is the defense.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ScoreAct {
    CopyCode,
    CopyPng,
    ToggleMenu,
    HideCode,
    HideImage,
    ShowBoth,
    PlayPause,
    Stop,
    ExportMusicXml,
    ExportMidi,
    ImportMusicXml,
    ConvertAbc,
}

/// Which surface of a score block is hidden. Exactly one of
/// code / image may hide — the enum makes hiding both
/// unrepresentable （二选一，不可同隐）.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Hide {
    #[default]
    None,
    Code,
    Image,
}

/// Interruptible animation value: retargeting mid-flight keeps
/// the current pose and scales the remaining duration by the
/// remaining distance, so rapid toggles never jump.
#[derive(Clone, Copy)]
struct Anim {
    from: f32,
    target: f32,
    started: Instant,
    duration_ms: u64,
}

impl Anim {
    fn settled(value: f32) -> Anim {
        Anim {
            from: value,
            target: value,
            started: Instant::now(),
            duration_ms: 1,
        }
    }

    fn value(&self, mode: AnimationMode) -> f32 {
        if mode == AnimationMode::Off {
            return self.target;
        }
        let scale = mode.duration_scale();
        let total = (self.duration_ms as f32 * scale).max(1.);
        let t = (self.started.elapsed().as_secs_f32() * 1000. / total).clamp(0., 1.);
        self.from + (self.target - self.from) * design::ease_out_strong(t)
    }

    fn animating(&self, mode: AnimationMode) -> bool {
        mode != AnimationMode::Off && (self.value(mode) - self.target).abs() > 0.005
    }

    fn retarget(&mut self, target: f32, designed_ms: u64, mode: AnimationMode) {
        let current = self.value(mode);
        let distance = (target - current).abs().clamp(0.05, 1.);
        self.from = current;
        self.target = target;
        self.started = Instant::now();
        self.duration_ms = ((designed_ms as f32 * distance) as u64).max(1);
    }
}

struct HideTrans {
    from: Hide,
    to: Hide,
    anim: Anim,
}

#[derive(Default)]
struct ScoreUiInner {
    hidden: HashMap<u64, Hide>,
    hide_trans: HashMap<u64, HideTrans>,
    /// Secondary menu: which block + open progress (0..1).
    menu: Option<(u64, Anim)>,
    /// Spectrum strip above the status bar: rise progress.
    strip: Option<Anim>,
    strip_wanted: bool,
    /// Copy feedback: (block, which segment, when).
    copied: Option<(u64, u8, Instant)>,
    /// Play/pause icon swap stamp per block.
    play_stamp: HashMap<u64, Instant>,
    /// Progress-bar drag preview: (block, fraction).
    drag: Option<(u64, f32)>,
    /// Seek-while-stopped start offset per block (seconds).
    pending_start: HashMap<u64, f32>,
    /// Painted progress-bar bounds (x, width) per block.
    seek_bounds: HashMap<u64, (f32, f32)>,
    /// Parsed scores by block key + source hash.
    cache: HashMap<u64, (u64, Arc<Score>)>,
    /// Settings spectrum preview fade on style/color change.
    settings_anim: Option<Anim>,
    ticker_gen: u64,
    ticker_running: bool,
}

/// Per-window score UI state; cheap to clone into the preview
/// list closure (shared interior, like `slider_bounds`).
#[derive(Clone, Default)]
pub(super) struct ScoreUi {
    inner: Rc<RefCell<ScoreUiInner>>,
}

fn hash_source(source: &str) -> u64 {
    // FNV-1a; only a cache key.
    let mut hash = 0xcbf29ce484222325u64;
    for byte in source.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Stable per-block key from the document block id.
/// Deterministic key for surfaces without a stable block id
/// (presentation slides): same content, same playback state.
pub(super) fn score_key_raw(raw: u64) -> u64 {
    raw | 1
}

pub(super) fn score_key(block: BlockId) -> u64 {
    let raw = block.0.as_u128();
    ((raw >> 64) as u64) ^ (raw as u64) | 1
}

impl ScoreUi {
    fn parse(&self, key: u64, kind: ScoreKind, body: &str) -> Arc<Score> {
        let hash = hash_source(body);
        if let Some((known, score)) = self.inner.borrow().cache.get(&key)
            && *known == hash
        {
            return score.clone();
        }
        let score = Arc::new(eirvan_score::parse_score(kind, body));
        self.inner
            .borrow_mut()
            .cache
            .insert(key, (hash, score.clone()));
        score
    }

    fn hide(&self, key: u64) -> Hide {
        self.inner
            .borrow()
            .hidden
            .get(&key)
            .copied()
            .unwrap_or_default()
    }

    fn any_animating(&self, mode: AnimationMode) -> bool {
        let inner = self.inner.borrow();
        inner
            .menu
            .as_ref()
            .is_some_and(|(_, anim)| anim.animating(mode))
            || inner
                .strip
                .as_ref()
                .is_some_and(|anim| anim.animating(mode))
            || inner
                .hide_trans
                .values()
                .any(|trans| trans.anim.animating(mode))
            || inner
                .settings_anim
                .as_ref()
                .is_some_and(|anim| anim.animating(mode))
    }
}

/// Spectrum colour from the settings id; `theme` follows the
/// current theme primary. Flat colours only — zero gradients.
fn spectrum_color(id: &str, theme: &gpui_component::theme::Theme) -> Hsla {
    match id {
        "mint" => gpui::rgb(0x2fbf9b).into(),
        "sky" => gpui::rgb(0x3aa0e8).into(),
        "violet" => gpui::rgb(0x8b6fe8).into(),
        "amber" => gpui::rgb(0xe8a33a).into(),
        "rose" => gpui::rgb(0xe85a7a).into(),
        _ => theme.primary,
    }
}

/// Paints one spectrum frame. Styles: bars / wave / ring /
/// dots / mirror. `bands` are 0..1, low to high frequency.
fn paint_spectrum(
    bounds: gpui::Bounds<gpui::Pixels>,
    bands: &[f32],
    style: SpectrumStyle,
    color: Hsla,
    window: &mut Window,
) {
    if bands.is_empty() {
        return;
    }
    let x0 = bounds.origin.x.as_f32();
    let y0 = bounds.origin.y.as_f32();
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    if w < 8. || h < 6. {
        return;
    }
    let n = bands.len() as f32;
    match style {
        SpectrumStyle::Bars | SpectrumStyle::Dots => {
            let slot = w / n;
            let bar_w = (slot * 0.62).max(1.5);
            for (index, band) in bands.iter().enumerate() {
                let level = band.clamp(0., 1.);
                let x = x0 + index as f32 * slot + (slot - bar_w) / 2.;
                if style == SpectrumStyle::Dots {
                    let size = 2. + level * 3.5;
                    let y = y0 + h - 3. - level * (h - 8.);
                    let mut c = color;
                    c.a = 0.35 + 0.65 * level;
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(
                            point(px(x + (bar_w - size) / 2.), px(y - size / 2.)),
                            gpui::size(px(size), px(size)),
                        ),
                        c,
                    ));
                } else {
                    let bar_h = (2. + level * (h - 4.)).min(h);
                    let mut c = color;
                    c.a = 0.38 + 0.62 * level;
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(
                            point(px(x), px(y0 + h - bar_h)),
                            gpui::size(px(bar_w), px(bar_h)),
                        ),
                        c,
                    ));
                }
            }
        }
        SpectrumStyle::Mirror => {
            let slot = w / n;
            let bar_w = (slot * 0.62).max(1.5);
            let mid = y0 + h / 2.;
            for (index, band) in bands.iter().enumerate() {
                let level = band.clamp(0., 1.);
                let half = (1. + level * (h / 2. - 2.)).min(h / 2.);
                let x = x0 + index as f32 * slot + (slot - bar_w) / 2.;
                let mut c = color;
                c.a = 0.38 + 0.62 * level;
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(
                        point(px(x), px(mid - half)),
                        gpui::size(px(bar_w), px(half * 2.)),
                    ),
                    c,
                ));
            }
        }
        SpectrumStyle::Wave => {
            let mut builder = PathBuilder::stroke(px(1.8));
            for (index, band) in bands.iter().enumerate() {
                let level = band.clamp(0., 1.);
                let x = x0 + (index as f32 + 0.5) / n * w;
                let y = y0 + h - 2. - level * (h - 5.);
                if index == 0 {
                    builder.move_to(point(px(x), px(y)));
                } else {
                    builder.line_to(point(px(x), px(y)));
                }
            }
            if let Ok(path) = builder.build() {
                let mut c = color;
                c.a = 0.92;
                window.paint_path(path, c);
            }
            // Faint baseline the wave rides on.
            let mut base = color;
            base.a = 0.18;
            window.paint_quad(gpui::fill(
                gpui::Bounds::new(point(px(x0), px(y0 + h - 1.)), gpui::size(px(w), px(1.))),
                base,
            ));
        }
        SpectrumStyle::Ring => {
            let cx = x0 + w / 2.;
            let cy = y0 + h / 2.;
            let base_r = (h.min(w) / 2. - 3.).max(4.);
            for (index, band) in bands.iter().enumerate() {
                let level = band.clamp(0., 1.);
                let angle = index as f32 / n * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let inner = base_r * 0.55;
                let outer = inner + 1.5 + level * (base_r * 0.45);
                let mut builder = PathBuilder::stroke(px(2.));
                builder.move_to(point(
                    px(cx + angle.cos() * inner),
                    px(cy + angle.sin() * inner),
                ));
                builder.line_to(point(
                    px(cx + angle.cos() * outer),
                    px(cy + angle.sin() * outer),
                ));
                if let Ok(path) = builder.build() {
                    let mut c = color;
                    c.a = 0.35 + 0.65 * level;
                    window.paint_path(path, c);
                }
            }
        }
    }
}

/// A spectrum canvas that repaints element-locally (24fps)
/// reading live bands from `provider` at paint time. In
/// reduced/off mode it paints once per shell render.
fn spectrum_canvas(
    id: (&'static str, u64),
    provider: Arc<dyn Fn() -> SpectrumSnapshot + Send + Sync>,
    style: SpectrumStyle,
    color: Hsla,
    mode: AnimationMode,
) -> gpui::AnyElement {
    let element = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let snapshot = provider();
            paint_spectrum(bounds, &snapshot.bands, style, color, window);
        },
    )
    .size_full();
    if mode.decorative() {
        element
            .with_animation(
                id,
                gpui::Animation::new(Duration::from_millis(1000))
                    .repeat_synced()
                    .with_max_fps(24.),
                |element, _| element,
            )
            .into_any_element()
    } else {
        element.into_any_element()
    }
}

fn fmt_time(seconds: f32) -> String {
    let total = seconds.max(0.).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// Original-event index sounding at `seconds` (repeat passes
/// map back to the written note by bar/voice/pitch — the
/// highlight is a reading aid, exact on first pass).
fn current_event(score: &Score, seconds: f32) -> Option<usize> {
    let beats = f64::from(seconds) * score.tempo_bpm.max(1.) / 60.;
    let playing = score
        .playback_events()
        .into_iter()
        .filter(|event| event.voice == 0 && event.start <= beats && beats < event.end())
        .min_by(|a, b| a.start.total_cmp(&b.start))?;
    let midis: Vec<i32> = playing.kind.pitches().iter().map(|p| p.midi).collect();
    score.events.iter().position(|event| {
        event.bar == playing.bar
            && event.voice == playing.voice
            && event
                .kind
                .pitches()
                .iter()
                .map(|p| p.midi)
                .collect::<Vec<_>>()
                == midis
            && (event.dur - playing.dur).abs() < 0.01
    })
}

#[allow(clippy::too_many_arguments)]
fn line(window: &mut Window, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Hsla) {
    let mut builder = PathBuilder::stroke(px(width));
    builder.move_to(point(px(x1), px(y1)));
    builder.line_to(point(px(x2), px(y2)));
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn ellipse(window: &mut Window, cx: f32, cy: f32, rx: f32, ry: f32, filled: bool, color: Hsla) {
    // Slightly tilted note head, polygon-approximated.
    let tilt = -0.32f32;
    let mut points = Vec::with_capacity(20);
    for step in 0..20 {
        let angle = step as f32 / 20. * std::f32::consts::TAU;
        let (x, y) = (angle.cos() * rx, angle.sin() * ry);
        points.push(point(
            px(cx + x * tilt.cos() - y * tilt.sin()),
            px(cy + x * tilt.sin() + y * tilt.cos()),
        ));
    }
    let mut builder = if filled {
        PathBuilder::fill()
    } else {
        PathBuilder::stroke(px(1.4))
    };
    builder.add_polygon(&points, true);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Five-line staff element: canvas for lines/notes/beams,
/// absolutely positioned text for clef/key/meter/accidentals/
/// lyrics/chord symbols. Background stays transparent so the
/// theme card behind it shows through.
fn staff_element(
    score: &Score,
    width: f32,
    theme: &gpui_component::theme::Theme,
    highlight: Option<usize>,
    accent: Hsla,
) -> gpui::AnyElement {
    let layout = eirvan_score::layout_staff(score, width);
    let height = layout.height.max(eirvan_score::SYSTEM_HEIGHT);
    let ink = theme.foreground;
    let muted = theme.muted_foreground;
    let paint_layout = layout.clone();
    let canvas_el = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let ox = bounds.origin.x.as_f32();
            let oy = bounds.origin.y.as_f32();
            let mut staff_ink = ink;
            staff_ink.a = 0.82;
            for system in &paint_layout.systems {
                let top = oy + system.top + eirvan_score::STAFF_TOP;
                for row in 0..5 {
                    let y = top + row as f32 * eirvan_score::LINE_GAP;
                    line(
                        window,
                        ox + system.left - 34.,
                        y,
                        ox + system.right,
                        y,
                        1.,
                        staff_ink,
                    );
                }
                // Opening + bar lines; final bar gets a thin-thick pair.
                line(
                    window,
                    ox + system.left - 34.,
                    top,
                    ox + system.left - 34.,
                    top + 4. * eirvan_score::LINE_GAP,
                    1.2,
                    staff_ink,
                );
                for (index, bar_x) in system.bar_xs.iter().enumerate() {
                    let last = index + 1 == system.bar_xs.len()
                        && system.top + eirvan_score::SYSTEM_HEIGHT >= paint_layout.height - 1.;
                    line(
                        window,
                        ox + bar_x,
                        top,
                        ox + bar_x,
                        top + 4. * eirvan_score::LINE_GAP,
                        1.,
                        staff_ink,
                    );
                    if last {
                        line(
                            window,
                            ox + bar_x + 3.5,
                            top,
                            ox + bar_x + 3.5,
                            top + 4. * eirvan_score::LINE_GAP,
                            2.6,
                            staff_ink,
                        );
                    }
                }
                for beam in &system.beams {
                    let (x1, y1, x2, y2, count) = *beam;
                    for row in 0..count {
                        let dy = row as f32 * 5.5 * if y1 < top + 18. { 1. } else { -1. };
                        let mut builder = PathBuilder::fill();
                        builder.add_polygon(
                            &[
                                point(px(ox + x1), px(oy + system.top + y1 + dy)),
                                point(px(ox + x2), px(oy + system.top + y2 + dy)),
                                point(px(ox + x2), px(oy + system.top + y2 + dy + 3.6)),
                                point(px(ox + x1), px(oy + system.top + y1 + dy + 3.6)),
                            ],
                            true,
                        );
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, ink);
                        }
                    }
                }
                for note in &system.notes {
                    let active = highlight == Some(note.event_index);
                    let color = if active { accent } else { ink };
                    let x = ox + note.x;
                    for ledger_y in &note.ledger {
                        let y = oy + system.top + ledger_y;
                        line(window, x - 9., y, x + 9., y, 1., staff_ink);
                    }
                    if note.is_rest {
                        // Rest: a slanted block + dot, readable at
                        // staff size without a music font.
                        let y = top + eirvan_score::LINE_GAP * 1.5;
                        let mut builder = PathBuilder::fill();
                        builder.add_polygon(
                            &[
                                point(px(x - 3.), px(y - 7.)),
                                point(px(x + 4.), px(y - 3.)),
                                point(px(x - 2.), px(y + 2.)),
                                point(px(x + 3.), px(y + 8.)),
                                point(px(x - 4.), px(y + 4.)),
                            ],
                            true,
                        );
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, color);
                        }
                    } else {
                        for (head_y, _) in &note.heads {
                            let y = oy + system.top + head_y;
                            let scale = if note.grace { 0.72 } else { 1. };
                            ellipse(window, x, y, 5.6 * scale, 4. * scale, note.filled, color);
                        }
                    }
                    if let Some(stem_end) = note.stem_end {
                        let stem_x = if note.stem_up { x + 5.2 } else { x - 5.2 };
                        let head_y = note.heads.iter().map(|(y, _)| *y).fold(
                            if note.stem_up { f32::MAX } else { f32::MIN },
                            |acc, y| {
                                if note.stem_up { acc.min(y) } else { acc.max(y) }
                            },
                        );
                        line(
                            window,
                            stem_x,
                            oy + system.top + head_y,
                            stem_x,
                            oy + system.top + stem_end,
                            1.3,
                            color,
                        );
                        // Flags for unbeamed eighth-and-shorter.
                        for flag in 0..note.flags {
                            let fy = oy
                                + system.top
                                + stem_end
                                + flag as f32 * 7. * if note.stem_up { 1. } else { -1. };
                            let dir = if note.stem_up { 1. } else { -1. };
                            let mut builder = PathBuilder::stroke(px(1.6));
                            builder.move_to(point(px(stem_x), px(fy)));
                            builder.curve_to(
                                point(px(stem_x + 7.), px(fy + 9. * dir)),
                                point(px(stem_x + 8.), px(fy + 2. * dir)),
                            );
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, color);
                            }
                        }
                    }
                    for dot in 0..note.dots {
                        let y = note.heads.first().map_or(top + 18., |(y, _)| {
                            oy + system.top + y - eirvan_score::LINE_GAP / 2.
                        });
                        ellipse(window, x + 11. + dot as f32 * 7., y, 1.8, 1.8, true, color);
                    }
                    let _ = muted;
                }
            }
        },
    )
    .absolute()
    .inset_0();

    let mut labels: Vec<gpui::AnyElement> = Vec::new();
    for system in &layout.systems {
        let top = system.top + eirvan_score::STAFF_TOP;
        labels.push(
            div()
                .absolute()
                .left(px(system.left - 36.))
                .top(px(top - 14.))
                .text_size(px(40.))
                .line_height(px(40.))
                .text_color(ink)
                .child("𝄞")
                .into_any_element(),
        );
        if system.first {
            let mut x = system.left + 2.;
            for (step, alter) in eirvan_score::key_accidentals(score.fifths) {
                let pos = eirvan_score::treble_key_position(step, alter);
                let y = top + eirvan_score::position_y(pos) - 9.;
                labels.push(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .text_size(px(17.))
                        .line_height(px(17.))
                        .text_color(ink)
                        .child(if alter > 0 { "♯" } else { "♭" })
                        .into_any_element(),
                );
                x += 10.;
            }
            if score.meter.0 > 0 {
                for (row, number) in [score.meter.0, score.meter.1].into_iter().enumerate() {
                    labels.push(
                        div()
                            .absolute()
                            .left(px(x + 4.))
                            .top(px(top + row as f32 * 18. - 2.))
                            .text_size(px(17.))
                            .line_height(px(17.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(ink)
                            .child(number.to_string())
                            .into_any_element(),
                    );
                }
            }
        }
        for note in &system.notes {
            for (head_y, accidental) in &note.heads {
                if let Some(alter) = accidental {
                    labels.push(
                        div()
                            .absolute()
                            .left(px(note.x - 17.))
                            .top(px(system.top + head_y - 9.))
                            .text_size(px(16.))
                            .line_height(px(16.))
                            .text_color(ink)
                            .child(match alter {
                                1 => "♯",
                                -1 => "♭",
                                2 => "𝄪",
                                -2 => "𝄫",
                                _ => "♮",
                            })
                            .into_any_element(),
                    );
                }
            }
            if let Some(chord) = &note.chord_symbol {
                labels.push(
                    div()
                        .absolute()
                        .left(px(note.x - 6.))
                        .top(px(system.top + 8.))
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.primary)
                        .child(chord.clone())
                        .into_any_element(),
                );
            }
            if let Some(lyric) = &note.lyric {
                labels.push(
                    div()
                        .absolute()
                        .left(px(note.x - 8.))
                        .top(px(system.top + eirvan_score::SYSTEM_HEIGHT - 24.))
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child(lyric.clone())
                        .into_any_element(),
                );
            }
        }
    }
    div()
        .relative()
        .w_full()
        .h(px(height))
        .child(canvas_el)
        .children(labels)
        .into_any_element()
}

/// Guitar tab element: string lines + fret numbers at their
/// columns, bar lines, technique letters; the sounding column
/// highlights while playing.
fn tab_element(
    score: &Score,
    width: f32,
    theme: &gpui_component::theme::Theme,
    highlight: Option<usize>,
    accent: Hsla,
) -> gpui::AnyElement {
    let strings = score.tuning.len().max(1);
    // Columns: one per distinct event start (voice 0).
    let mut starts: Vec<f64> = score
        .events
        .iter()
        .filter(|event| event.voice == 0)
        .map(|event| event.start)
        .collect();
    starts.sort_by(|a, b| a.total_cmp(b));
    starts.dedup_by(|a, b| (*a - *b).abs() < 0.001);
    let left = 34.;
    let usable = (width - left - 18.).max(120.);
    let col_w = if starts.is_empty() {
        26.
    } else {
        (usable / starts.len() as f32).clamp(13., 30.)
    };
    let rows = ((starts.len() as f32 * col_w) / usable).ceil().max(1.) as usize;
    let per_row = if starts.is_empty() {
        1
    } else {
        starts.len().div_ceil(rows)
    };
    let row_h = strings as f32 * 15. + 26.;
    let height = rows as f32 * row_h + 6.;
    let ink = theme.foreground;
    let events = score.events.clone();
    let tuning = score.tuning.clone();
    let starts_paint = starts.clone();
    let canvas_el = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let ox = bounds.origin.x.as_f32();
            let oy = bounds.origin.y.as_f32();
            let mut line_ink = ink;
            line_ink.a = 0.65;
            for row in 0..rows {
                let top = oy + 8. + row as f32 * row_h;
                let cols = per_row.min(starts_paint.len().saturating_sub(row * per_row));
                let right = ox + left + (cols as f32 * col_w).max(40.) + 10.;
                for string in 0..strings {
                    let y = top + string as f32 * 15.;
                    line(window, ox + left, y, right, y, 1., line_ink);
                }
                line(
                    window,
                    ox + left,
                    top,
                    ox + left,
                    top + (strings - 1) as f32 * 15.,
                    1.4,
                    line_ink,
                );
                // Bar lines where the bar changes.
                for col in 0..cols {
                    let start = starts_paint[row * per_row + col];
                    let bar = events
                        .iter()
                        .find(|event| (event.start - start).abs() < 0.001)
                        .map_or(0, |event| event.bar);
                    let next_bar = starts_paint.get(row * per_row + col + 1).and_then(|next| {
                        events
                            .iter()
                            .find(|event| (event.start - next).abs() < 0.001)
                            .map(|event| event.bar)
                    });
                    if next_bar.is_some_and(|next| next != bar) {
                        let x = ox + left + (col as f32 + 1.) * col_w;
                        line(
                            window,
                            x,
                            top,
                            x,
                            top + (strings - 1) as f32 * 15.,
                            1.,
                            line_ink,
                        );
                    }
                }
                let _ = &tuning;
                let _ = accent;
            }
        },
    )
    .absolute()
    .inset_0();
    let string_names: Vec<String> = score
        .tuning
        .iter()
        .map(|midi| {
            eirvan_score::pitch_name(&eirvan_score::spell_midi(*midi, false))
                .trim_end_matches(|c: char| c.is_ascii_digit() || c == '-')
                .to_owned()
        })
        .collect();
    let mut labels: Vec<gpui::AnyElement> = Vec::new();
    for row in 0..rows {
        for (string, name) in string_names.iter().enumerate() {
            labels.push(
                div()
                    .absolute()
                    .left(px(4.))
                    .top(px(8. + row as f32 * row_h + string as f32 * 15. - 8.))
                    .text_size(px(12.))
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(name.clone())
                    .into_any_element(),
            );
        }
    }
    for (index, event) in score.events.iter().enumerate() {
        let Some(col) = starts
            .iter()
            .position(|start| (*start - event.start).abs() < 0.001)
        else {
            continue;
        };
        let row = col / per_row.max(1);
        let col_in_row = col % per_row.max(1);
        let x = left + col_in_row as f32 * col_w + col_w / 2.;
        for pitch in event.kind.pitches() {
            let (Some(string), Some(fret)) = (pitch.string, pitch.fret) else {
                continue;
            };
            let y = 8. + row as f32 * row_h + f32::from(string) * 15.;
            let active = highlight == Some(index);
            let label = match pitch.technique {
                Some(technique) => format!("{technique}{fret}"),
                None => fret.to_string(),
            };
            labels.push(
                div()
                    .absolute()
                    .left(px(x - 9.))
                    .top(px(y - 9.))
                    .w(px(18.))
                    .text_center()
                    .rounded(px(4.))
                    .bg(theme.background)
                    .text_size(px(13.))
                    .font_family(theme.mono_font_family.clone())
                    .font_weight(if active {
                        gpui::FontWeight::BOLD
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .text_color(if active { theme.primary } else { ink })
                    .child(label)
                    .into_any_element(),
            );
        }
    }
    div()
        .relative()
        .w_full()
        .h(px(height))
        .child(canvas_el)
        .children(labels)
        .into_any_element()
}

/// Gongche element: original character over its jianpu degree,
/// octave dots, duration underlines; wraps by width.
fn gongche_element(
    score: &Score,
    width: f32,
    theme: &gpui_component::theme::Theme,
    highlight: Option<usize>,
    accent: Hsla,
) -> gpui::AnyElement {
    let cell_w = 44.;
    let per_row = ((width - 16.) / cell_w).floor().max(4.) as usize;
    let mut rows: Vec<gpui::AnyElement> = Vec::new();
    let mut cells: Vec<gpui::AnyElement> = Vec::new();
    let mut in_row = 0usize;
    for (index, event) in score.events.iter().enumerate() {
        if event.voice != 0 {
            continue;
        }
        let active = highlight == Some(index);
        let color = if active { accent } else { theme.foreground };
        let (glyph, degree, octave) = match &event.kind {
            EventKind::Rest => ("休".to_owned(), "0".to_owned(), 0),
            kind => {
                let pitch = &kind.pitches()[0];
                let (degree, octave) = pitch.jianpu.unwrap_or((1, 0));
                (
                    pitch.gongche.clone().unwrap_or_else(|| "上".into()),
                    degree.to_string(),
                    octave,
                )
            }
        };
        let underlines = if event.dur <= 0.26 {
            2
        } else if event.dur <= 0.51 {
            1
        } else {
            0
        };
        let mut cell = v_flex()
            .w(px(cell_w))
            .items_center()
            .gap_0()
            .child(
                div()
                    .text_size(px(19.))
                    .line_height(px(23.))
                    .font_weight(if active {
                        gpui::FontWeight::BOLD
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .text_color(color)
                    .child(glyph),
            )
            .child(
                div()
                    .relative()
                    .text_size(px(15.))
                    .line_height(px(18.))
                    .font_family(theme.mono_font_family.clone())
                    .text_color(color)
                    .child(degree)
                    .when(octave > 0, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left(px(2.))
                                .top(px(-7.))
                                .text_size(px(10.))
                                .child("·"),
                        )
                    })
                    .when(octave < 0, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left(px(2.))
                                .top(px(13.))
                                .text_size(px(10.))
                                .child("·"),
                        )
                    }),
            );
        for _ in 0..underlines {
            cell = cell.child(div().w(px(16.)).h(px(1.5)).bg(color).mt(px(1.)));
        }
        if event.dur >= 1.99 {
            cell = cell.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child("—".repeat((event.dur.round() as usize).saturating_sub(1).min(3))),
            );
        }
        cells.push(cell.into_any_element());
        in_row += 1;
        if in_row >= per_row {
            rows.push(
                h_flex()
                    .gap_1()
                    .children(std::mem::take(&mut cells))
                    .into_any_element(),
            );
            in_row = 0;
        }
    }
    if !cells.is_empty() {
        rows.push(h_flex().gap_1().children(cells).into_any_element());
    }
    if rows.is_empty() {
        rows.push(
            div()
                .text_size(px(13.))
                .text_color(theme.muted_foreground)
                .child(t("（暂无音符）"))
                .into_any_element(),
        );
    }
    v_flex().gap_2().py_1().children(rows).into_any_element()
}

fn dispatch_act(
    weak: &WeakEntity<EditorView>,
    key: u64,
    act: ScoreAct,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let weak = weak.clone();
    move |_, window, cx| {
        cx.stop_propagation();
        if let Some(view) = weak.upgrade() {
            view.update(cx, |this, cx| {
                this.dispatch(Command::ScoreAct(key, act), window, cx);
            });
        }
    }
}

fn pill_segment(
    id: (&'static str, u64),
    icon: gpui_kit_assets::IconName,
    label: String,
    selected: bool,
    theme: &gpui_component::theme::Theme,
    mode: AnimationMode,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let press = match mode {
        AnimationMode::Full => 0.72,
        AnimationMode::Reduced => 0.86,
        AnimationMode::Off => 1.,
    };
    h_flex()
        .id(id)
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_full()
        .cursor_pointer()
        .when(selected, |this| this.bg(theme.primary.opacity(0.16)))
        .hover(|style| style.bg(theme.muted.opacity(0.75)))
        .active(move |style| style.opacity(press))
        .on_click(on_click)
        .child(Icon::new(icon).small().text_color(if selected {
            theme.primary
        } else {
            theme.muted_foreground
        }))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.foreground)
                .child(label),
        )
        .into_any_element()
}

fn menu_row(
    id: (&'static str, u64),
    icon: gpui_kit_assets::IconName,
    label: String,
    checked: bool,
    theme: &gpui_component::theme::Theme,
    mode: AnimationMode,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let press = match mode {
        AnimationMode::Full => 0.72,
        AnimationMode::Reduced => 0.86,
        AnimationMode::Off => 1.,
    };
    h_flex()
        .id(id)
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded(px(design::radius::ROW))
        .cursor_pointer()
        .hover(|style| style.bg(theme.muted.opacity(0.75)))
        .active(move |style| style.opacity(press))
        .on_click(on_click)
        .child(Icon::new(icon).small().text_color(theme.muted_foreground))
        .child(div().flex_1().text_size(px(13.)).child(label))
        .when(checked, |this| {
            this.child(
                Icon::new(gpui_kit_assets::IconName::Check)
                    .small()
                    .text_color(theme.primary),
            )
        })
        .into_any_element()
}

/// One score block in the preview: header + long pill, the
/// drawn score and/or its source (hide-one-of-two), player,
/// support grade + diagnostics. Clicks on controls stop
/// propagation; clicking the score itself still enters source
/// editing like any paragraph.
/// `editing` is true under the in-place editor: the textarea
/// above is the code surface, so the duplicate source surface
/// (with visible fences) and the copy/hide pill are omitted —
/// drawn score + player stay, live.
#[allow(clippy::too_many_arguments)]
pub(super) fn score_block_element(
    key: u64,
    kind: ScoreKind,
    body: &str,
    full_source: &str,
    editing: bool,
    width: f32,
    theme: &gpui_component::theme::Theme,
    ui: &ScoreUi,
    player: &ScorePlayer,
    settings: &Settings,
    mode: AnimationMode,
    weak: &WeakEntity<EditorView>,
    cx: &App,
) -> gpui::AnyElement {
    let score = ui.parse(key, kind, body);
    let snapshot = player.snapshot();
    let mine = snapshot.block_key == key;
    let playing = mine && snapshot.status == PlaybackStatus::Playing;
    let paused = mine && snapshot.status == PlaybackStatus::Paused;
    let duration = if mine && snapshot.duration > 0. {
        snapshot.duration
    } else {
        score.duration_seconds() as f32
    };
    let (drag_key, drag_fraction) = ui
        .inner
        .borrow()
        .drag
        .map_or((0, None), |(k, f)| (k, Some(f)));
    let position = if drag_key == key {
        drag_fraction.unwrap_or(0.) * duration
    } else if mine {
        snapshot.position
    } else {
        ui.inner
            .borrow()
            .pending_start
            .get(&key)
            .copied()
            .unwrap_or(0.)
    };
    let highlight = if playing || paused {
        current_event(&score, position)
    } else {
        None
    };

    // Hide state + transition poses (crossfade, direction
    // toward the surface being hidden; reverse on restore).
    let hide = ui.hide(key);
    let (code_opacity, image_opacity, code_dy, image_dy) = {
        let inner = ui.inner.borrow();
        match inner.hide_trans.get(&key) {
            Some(trans) if trans.anim.animating(mode) => {
                let t = trans.anim.value(mode);
                let travel = match mode {
                    AnimationMode::Full => 8.,
                    AnimationMode::Reduced => 2.,
                    AnimationMode::Off => 0.,
                };
                let code_from = f32::from(trans.from != Hide::Code);
                let code_to = f32::from(trans.to != Hide::Code);
                let image_from = f32::from(trans.from != Hide::Image);
                let image_to = f32::from(trans.to != Hide::Image);
                (
                    code_from + (code_to - code_from) * t,
                    image_from + (image_to - image_from) * t,
                    (code_to - code_from) * (1. - t) * -travel,
                    (image_to - image_from) * (1. - t) * -travel,
                )
            }
            _ => (
                f32::from(hide != Hide::Code),
                f32::from(hide != Hide::Image),
                0.,
                0.,
            ),
        }
    };

    // Secondary menu pose: drops from the pill, returns to it.
    let menu_value = {
        let inner = ui.inner.borrow();
        inner
            .menu
            .as_ref()
            .and_then(|(menu_key, anim)| (*menu_key == key).then(|| anim.value(mode)))
    };

    let copied = ui.inner.borrow().copied.and_then(|(k, segment, at)| {
        (k == key && at.elapsed() < Duration::from_millis(1400)).then_some(segment)
    });

    let title = if score.title.is_empty() {
        kind.label().to_owned()
    } else {
        score.title.clone()
    };
    let meta = format!(
        "{} · {} · {} · ♩={}",
        kind.label(),
        score.key_label,
        score.meter_label,
        score.tempo_bpm.round() as i64
    );

    // Long pill: 复制代码 / 复制透明 PNG / 隐藏 (or 恢复）.
    let pill = h_flex()
        .items_center()
        .gap_0()
        .p(px(2.))
        .rounded_full()
        .border_1()
        .border_color(theme.border.opacity(design::hairline::SHELL))
        .bg(theme.popover.opacity(0.92))
        .shadow_sm()
        .child(pill_segment(
            ("score-copy-code", key),
            gpui_kit_assets::IconName::Copy,
            if copied == Some(0) {
                t("已复制").to_owned()
            } else {
                t("复制代码").to_owned()
            },
            copied == Some(0),
            theme,
            mode,
            dispatch_act(weak, key, ScoreAct::CopyCode),
        ))
        .child(div().w(px(1.)).h(px(16.)).bg(theme.border.opacity(0.6)))
        .child(pill_segment(
            ("score-copy-png", key),
            gpui_kit_assets::IconName::Image,
            if copied == Some(1) {
                t("已复制").to_owned()
            } else {
                t("复制透明 PNG").to_owned()
            },
            copied == Some(1),
            theme,
            mode,
            dispatch_act(weak, key, ScoreAct::CopyPng),
        ))
        .child(div().w(px(1.)).h(px(16.)).bg(theme.border.opacity(0.6)))
        .child(pill_segment(
            ("score-hide", key),
            if hide == Hide::None {
                gpui_kit_assets::IconName::EyeOff
            } else {
                gpui_kit_assets::IconName::Eye
            },
            if hide == Hide::None {
                t("隐藏").to_owned()
            } else {
                t("显示全部").to_owned()
            },
            menu_value.is_some_and(|value| value > 0.5),
            theme,
            mode,
            dispatch_act(
                weak,
                key,
                if hide == Hide::None {
                    ScoreAct::ToggleMenu
                } else {
                    ScoreAct::ShowBoth
                },
            ),
        ));

    let menu = menu_value.filter(|value| *value > 0.01).map(|value| {
        let travel = match mode {
            AnimationMode::Full => 6.,
            AnimationMode::Reduced => 0.,
            AnimationMode::Off => 0.,
        };
        let menu_el = v_flex()
            .id(("score-menu", key))
            .gap_0()
            .p_1()
            .w(px(232.))
            .opacity(value)
            .mt(px(-travel * (1. - value)))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(menu_row(
                ("score-menu-hide-code", key),
                gpui_kit_assets::IconName::Code,
                t("隐藏代码").to_owned(),
                hide == Hide::Code,
                theme,
                mode,
                dispatch_act(weak, key, ScoreAct::HideCode),
            ))
            .child(menu_row(
                ("score-menu-hide-image", key),
                gpui_kit_assets::IconName::EyeOff,
                t("隐藏图片").to_owned(),
                hide == Hide::Image,
                theme,
                mode,
                dispatch_act(weak, key, ScoreAct::HideImage),
            ))
            .child(
                div()
                    .h(px(1.))
                    .mx_2()
                    .my_1()
                    .bg(theme.border.opacity(design::hairline::DIVIDER)),
            )
            .child(menu_row(
                ("score-menu-export-xml", key),
                gpui_kit_assets::IconName::Download,
                t("导出 MusicXML（MuseScore）").to_owned(),
                false,
                theme,
                mode,
                dispatch_act(weak, key, ScoreAct::ExportMusicXml),
            ))
            .child(menu_row(
                ("score-menu-export-midi", key),
                gpui_kit_assets::IconName::Music,
                t("导出 MIDI").to_owned(),
                false,
                theme,
                mode,
                dispatch_act(weak, key, ScoreAct::ExportMidi),
            ))
            .child(menu_row(
                ("score-menu-import-xml", key),
                gpui_kit_assets::IconName::Import,
                t("导入 MusicXML 转 ABC").to_owned(),
                false,
                theme,
                mode,
                dispatch_act(weak, key, ScoreAct::ImportMusicXml),
            ))
            .when(kind != ScoreKind::Abc, |this| {
                this.child(menu_row(
                    ("score-menu-convert", key),
                    gpui_kit_assets::IconName::Repeat,
                    t("转 ABC 插入").to_owned(),
                    false,
                    theme,
                    mode,
                    dispatch_act(weak, key, ScoreAct::ConvertAbc),
                ))
            });
        div()
            .absolute()
            .right(px(0.))
            .top(px(40.))
            .child(design::floating_shell(div().child(menu_el), false, cx))
            .into_any_element()
    });

    let header = h_flex()
        .items_start()
        .gap_2()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child(meta),
                ),
        )
        .when(!editing, |this| {
            this.child(div().relative().child(pill).children(menu))
        });

    let accent = spectrum_color(&settings.score_highlight_color, theme);
    // Drawn score surface.
    let inner_width = (width - 24.).clamp(320., 920.);
    let drawn = match kind {
        ScoreKind::Abc => staff_element(&score, inner_width, theme, highlight, accent),
        ScoreKind::Tab => tab_element(&score, inner_width, theme, highlight, accent),
        ScoreKind::Gongche => gongche_element(&score, inner_width, theme, highlight, accent),
    };
    let image_surface = (editing || image_opacity > 0.01).then(|| {
        div()
            .opacity(if editing { 1. } else { image_opacity })
            .mt(px(if editing { 0. } else { image_dy }))
            .rounded(px(design::radius::CARD))
            .border_1()
            .border_color(theme.border.opacity(design::hairline::ROW))
            .bg(theme.background.opacity(0.55))
            .px_3()
            .py_2()
            .child(drawn)
            .into_any_element()
    });

    // Source surface.
    let source_surface = (!editing && code_opacity > 0.01).then(|| {
        // Current line follows playback like lyrics: the
        // source line whose bar range holds the sounding event.
        let active_line = highlight.and_then(|event_index| {
            let bar = score.events.get(event_index)?.bar;
            let mut seen = 0usize;
            for (index, line) in full_source.lines().enumerate() {
                let bars = line.matches('|').count();
                if bars > 0 && bar < seen + bars {
                    return Some(index);
                }
                seen += bars;
            }
            None
        });
        let lines: Vec<gpui::AnyElement> = full_source
            .lines()
            .enumerate()
            .map(|(index, line)| {
                let active = active_line == Some(index);
                div()
                    .text_size(px(12.5))
                    .line_height(px(17.))
                    .font_family(theme.mono_font_family.clone())
                    .when(active, |this| {
                        this.bg(accent.opacity(0.22))
                            .rounded(px(design::radius::CONTROL))
                            .px_1()
                    })
                    .text_color(if active {
                        accent
                    } else {
                        theme.foreground.opacity(0.88)
                    })
                    .child(if line.is_empty() {
                        " ".to_owned()
                    } else {
                        line.to_owned()
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .opacity(code_opacity)
            .mt(px(code_dy))
            .rounded(px(design::radius::CARD))
            .bg(theme.muted.opacity(0.45))
            .px_3()
            .py_2()
            .overflow_hidden()
            .children(lines)
            .into_any_element()
    });

    // Player: play/pause, stop, seek bar, time, mini spectrum.
    let fraction = if duration > 0. {
        (position / duration).clamp(0., 1.)
    } else {
        0.
    };
    let play_stamp = ui.inner.borrow().play_stamp.get(&key).copied();
    let icon_opacity = match (play_stamp, mode) {
        (Some(at), AnimationMode::Full | AnimationMode::Reduced) => {
            let t = (at.elapsed().as_secs_f32() * 1000.
                / (design::duration::MENU as f32 * mode.duration_scale()).max(1.))
            .clamp(0., 1.);
            0.25 + 0.75 * design::ease_out_strong(t)
        }
        _ => 1.,
    };
    let seek_bounds = ui.clone();
    let seek_canvas = canvas(
        move |bounds, _, _| {
            seek_bounds
                .inner
                .borrow_mut()
                .seek_bounds
                .insert(key, (bounds.origin.x.as_f32(), bounds.size.width.as_f32()));
        },
        {
            let track = theme.muted_foreground.opacity(0.35);
            let fill = theme.primary;
            move |bounds, _, window, _| {
                let x0 = bounds.origin.x.as_f32();
                let y = bounds.origin.y.as_f32() + bounds.size.height.as_f32() / 2.;
                let w = bounds.size.width.as_f32();
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(point(px(x0), px(y - 2.)), gpui::size(px(w), px(4.))),
                    track,
                ));
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(
                        point(px(x0), px(y - 2.)),
                        gpui::size(px(w * fraction), px(4.)),
                    ),
                    fill,
                ));
                ellipse(window, x0 + w * fraction, y, 6., 6., true, fill);
            }
        },
    )
    .size_full();
    let seek_weak = weak.clone();
    let seek_ui = ui.clone();
    let seek_bar = div()
        .id(("score-seek", key))
        .relative()
        .flex_1()
        .min_w(px(80.))
        .h(px(24.))
        .cursor_pointer()
        .child(seek_canvas)
        .on_mouse_down(MouseButton::Left, {
            let weak = seek_weak.clone();
            let ui = seek_ui.clone();
            move |event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let Some((x, w)) = ui.inner.borrow().seek_bounds.get(&key).copied() else {
                    return;
                };
                let fraction = ((event.position.x.as_f32() - x) / w.max(1.)).clamp(0., 1.);
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.dispatch(Command::ScoreSeek(key, fraction, 0), window, cx);
                    });
                }
            }
        })
        .on_mouse_move({
            let weak = seek_weak.clone();
            let ui = seek_ui.clone();
            move |event: &gpui::MouseMoveEvent, window, cx| {
                if event.pressed_button != Some(MouseButton::Left)
                    || ui.inner.borrow().drag.map(|(k, _)| k) != Some(key)
                {
                    return;
                }
                cx.stop_propagation();
                let Some((x, w)) = ui.inner.borrow().seek_bounds.get(&key).copied() else {
                    return;
                };
                let fraction = ((event.position.x.as_f32() - x) / w.max(1.)).clamp(0., 1.);
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.dispatch(Command::ScoreSeek(key, fraction, 1), window, cx);
                    });
                }
            }
        })
        .on_mouse_up(MouseButton::Left, {
            let weak = seek_weak.clone();
            let ui = seek_ui.clone();
            move |event: &gpui::MouseUpEvent, window, cx| {
                if ui.inner.borrow().drag.map(|(k, _)| k) != Some(key) {
                    return;
                }
                cx.stop_propagation();
                let Some((x, w)) = ui.inner.borrow().seek_bounds.get(&key).copied() else {
                    return;
                };
                let fraction = ((event.position.x.as_f32() - x) / w.max(1.)).clamp(0., 1.);
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |this, cx| {
                        this.dispatch(Command::ScoreSeek(key, fraction, 2), window, cx);
                    });
                }
            }
        });

    let mini_provider: Arc<dyn Fn() -> SpectrumSnapshot + Send + Sync> = {
        let player = player.clone();
        Arc::new(move || {
            if player.snapshot().block_key == key {
                player.spectrum()
            } else {
                SpectrumSnapshot::default()
            }
        })
    };
    let spectrum_opacity = if playing {
        1.
    } else if paused {
        0.45
    } else {
        0.18
    };
    let player_row = h_flex()
        .id(("score-player", key))
        .items_center()
        .gap_2()
        .px_1()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id(("score-play", key))
                .size(px(34.))
                .rounded_full()
                .bg(theme.primary)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|style| style.opacity(0.88))
                .active(|style| style.opacity(0.72))
                .opacity(icon_opacity)
                .on_click(dispatch_act(weak, key, ScoreAct::PlayPause))
                .child(
                    Icon::new(if playing {
                        gpui_kit_assets::IconName::Pause
                    } else {
                        gpui_kit_assets::IconName::Play
                    })
                    .small()
                    .text_color(theme.primary_foreground),
                ),
        )
        .child(
            div()
                .id(("score-stop", key))
                .size(px(28.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|style| style.bg(theme.muted.opacity(0.75)))
                .active(|style| style.opacity(0.72))
                .on_click(dispatch_act(weak, key, ScoreAct::Stop))
                .child(
                    Icon::new(gpui_kit_assets::IconName::Square)
                        .small()
                        .text_color(theme.muted_foreground),
                ),
        )
        .child(seek_bar)
        .child(
            div()
                .text_size(px(12.))
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .child(format!("{} / {}", fmt_time(position), fmt_time(duration))),
        )
        .child(
            div()
                .w(px(96.))
                .h(px(28.))
                .opacity(spectrum_opacity)
                .child(spectrum_canvas(
                    ("score-mini-spectrum", key),
                    mini_provider,
                    settings.spectrum_style,
                    spectrum_color(&settings.spectrum_color, theme),
                    mode,
                )),
        );

    // Support grade + diagnostics, honestly stated.
    let mut notes: Vec<String> = vec![format!("{}：{}", t("支持程度"), t(score.support.grade))];
    notes.extend(score.support.notes.iter().cloned());
    notes.extend(score.diagnostics.iter().cloned());
    if mine && let Some(error) = &snapshot.error {
        notes.push(format!("{}：{error}", t("播放失败")));
    }
    let notes_el = div()
        .text_size(px(11.5))
        .line_height(px(15.))
        .text_color(theme.muted_foreground)
        .child(notes.join(" · "));

    v_flex()
        .gap_2()
        .py_1()
        .child(header)
        .children(image_surface)
        .child(player_row)
        .children(source_surface)
        .child(notes_el)
        .into_any_element()
}

/// (kind, body, full fenced source) for one block's text, via
/// the fence parser so ~~~ fences and info aliases play too
/// (the old ```-only scan made those blocks unplayable).
pub(super) fn score_block_source(block_text: &str) -> Option<(ScoreKind, String, String)> {
    let trimmed = block_text.trim();
    let parsed = eirvan_document::code::parse_fence(trimmed)?;
    let kind = ScoreKind::from_fence(&parsed.info)?;
    Some((kind, parsed.body.trim().to_owned(), trimmed.to_owned()))
}

impl EditorView {
    /// Finds a score block in the active tab by key:
    /// (kind, body, full fenced source).
    fn score_source(&self, key: u64) -> Option<(ScoreKind, String, String)> {
        for block in self.tab().session.blocks() {
            if score_key(block.id) != key {
                continue;
            }
            return score_block_source(&block.text);
        }
        None
    }

    pub(super) fn score_close_menu(&mut self, cx: &mut Context<Self>) {
        let mode = self.motion_mode(cx);
        let mut inner = self.score_ui.inner.borrow_mut();
        if let Some((_, anim)) = &mut inner.menu {
            anim.retarget(0., design::duration::EXIT, mode);
        }
    }

    pub(super) fn score_action(
        &mut self,
        key: u64,
        act: ScoreAct,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = self.motion_mode(cx);
        match act {
            ScoreAct::ToggleMenu => {
                let mut inner = self.score_ui.inner.borrow_mut();
                match &mut inner.menu {
                    Some((menu_key, anim)) if *menu_key == key && anim.target > 0.5 => {
                        anim.retarget(0., design::duration::EXIT, mode);
                    }
                    Some((menu_key, anim)) if *menu_key == key => {
                        anim.retarget(1., design::duration::MENU, mode);
                    }
                    _ => {
                        let mut anim = Anim::settled(0.);
                        anim.retarget(1., design::duration::MENU, mode);
                        inner.menu = Some((key, anim));
                    }
                }
                cx.notify();
            }
            ScoreAct::HideCode | ScoreAct::HideImage | ScoreAct::ShowBoth => {
                let to = match act {
                    ScoreAct::HideCode => Hide::Code,
                    ScoreAct::HideImage => Hide::Image,
                    _ => Hide::None,
                };
                {
                    let mut inner = self.score_ui.inner.borrow_mut();
                    let from = inner.hidden.get(&key).copied().unwrap_or_default();
                    if from != to {
                        // Continue from the current pose when a
                        // swap is already in flight.
                        let current = inner
                            .hide_trans
                            .get(&key)
                            .map_or(0., |trans| trans.anim.value(mode));
                        let mut anim = Anim::settled(current);
                        anim.retarget(1., design::duration::PANEL, mode);
                        inner.hide_trans.insert(key, HideTrans { from, to, anim });
                        inner.hidden.insert(key, to);
                    }
                    if let Some((_, menu_anim)) = &mut inner.menu {
                        menu_anim.retarget(0., design::duration::EXIT, mode);
                    }
                }
                cx.notify();
            }
            ScoreAct::CopyCode => {
                if let Some((_, _, full)) = self.score_source(key) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(full));
                    self.score_ui.inner.borrow_mut().copied = Some((key, 0, Instant::now()));
                    self.report(t("乐谱代码已复制"), cx);
                }
            }
            ScoreAct::CopyPng => {
                if let Some((kind, body, _)) = self.score_source(key) {
                    let score = self.score_ui.parse(key, kind, &body);
                    let ink = gpui::Rgba::from(cx.theme().foreground);
                    let png = eirvan_score::render_png_transparent(
                        &score,
                        (
                            (ink.r * 255.) as u8,
                            (ink.g * 255.) as u8,
                            (ink.b * 255.) as u8,
                        ),
                    );
                    let image = gpui::Image {
                        format: gpui::ImageFormat::Png,
                        bytes: png,
                        id: key ^ hash_source(&body),
                    };
                    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
                    self.score_ui.inner.borrow_mut().copied = Some((key, 1, Instant::now()));
                    self.report(t("透明 PNG 已复制，墨色跟随当前主题"), cx);
                }
            }
            ScoreAct::PlayPause => {
                let snapshot = self.shared.score_player.snapshot();
                if snapshot.block_key == key && snapshot.status == PlaybackStatus::Playing {
                    self.shared.score_player.pause();
                } else if snapshot.block_key == key && snapshot.status == PlaybackStatus::Paused {
                    self.shared.score_player.resume();
                } else if let Some((kind, body, _)) = self.score_source(key) {
                    let score = self.score_ui.parse(key, kind, &body);
                    if score.is_empty() {
                        self.report(t("这段乐谱还没有可播放的音符"), cx);
                        return;
                    }
                    let start = self
                        .score_ui
                        .inner
                        .borrow()
                        .pending_start
                        .get(&key)
                        .copied()
                        .unwrap_or(0.);
                    let samples = eirvan_score::synth_samples(&score, 22_050);
                    self.shared.score_player.play_from(
                        key,
                        samples,
                        22_050,
                        score.duration_seconds() as f32,
                        start,
                    );
                }
                self.score_ui
                    .inner
                    .borrow_mut()
                    .play_stamp
                    .insert(key, Instant::now());
                self.score_start_ticker(cx);
                cx.notify();
            }
            ScoreAct::Stop => {
                if self.shared.score_player.snapshot().block_key == key {
                    self.shared.score_player.stop();
                }
                let mut inner = self.score_ui.inner.borrow_mut();
                inner.pending_start.remove(&key);
                inner.play_stamp.insert(key, Instant::now());
                drop(inner);
                cx.notify();
            }
            ScoreAct::ExportMusicXml => self.score_export(key, false, window, cx),
            ScoreAct::ExportMidi => self.score_export(key, true, window, cx),
            ScoreAct::ImportMusicXml => self.score_import(window, cx),
            ScoreAct::ConvertAbc => {
                if let Some((kind, body, _)) = self.score_source(key) {
                    let score = self.score_ui.parse(key, kind, &body);
                    let abc = eirvan_score::to_abc(&score);
                    self.apply_format(
                        markdown_format::FormatOp::RawBlock(format!(
                            "```abc\n{}\n```",
                            abc.trim_end()
                        )),
                        window,
                        cx,
                    );
                    self.report(t("已转成 ABC 乐谱插入"), cx);
                }
            }
        }
    }

    /// Progress-bar drag: phase 0 down / 1 move (preview only)
    /// / 2 up (commit the seek).
    pub(super) fn score_seek(
        &mut self,
        key: u64,
        fraction: f32,
        phase: u8,
        cx: &mut Context<Self>,
    ) {
        let fraction = fraction.clamp(0., 1.);
        match phase {
            0 | 1 => {
                self.score_ui.inner.borrow_mut().drag = Some((key, fraction));
            }
            _ => {
                self.score_ui.inner.borrow_mut().drag = None;
                if let Some((kind, body, _)) = self.score_source(key) {
                    let score = self.score_ui.parse(key, kind, &body);
                    let target = fraction * score.duration_seconds() as f32;
                    let snapshot = self.shared.score_player.snapshot();
                    if snapshot.block_key == key && snapshot.status != PlaybackStatus::Stopped {
                        self.shared.score_player.seek(target);
                    } else {
                        self.score_ui
                            .inner
                            .borrow_mut()
                            .pending_start
                            .insert(key, target);
                    }
                }
            }
        }
        cx.notify();
    }

    fn score_export(&mut self, key: u64, midi: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, body, _)) = self.score_source(key) else {
            return;
        };
        let score = self.score_ui.parse(key, kind, &body);
        let stem: String = if score.title.is_empty() {
            "score".to_owned()
        } else {
            score
                .title
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect()
        };
        let (ext, bytes): (&str, Vec<u8>) = if midi {
            ("mid", eirvan_score::export_midi(&score))
        } else {
            (
                "musicxml",
                eirvan_score::export_musicxml(&score).into_bytes(),
            )
        };
        let directory = self
            .tab()
            .session
            .path()
            .and_then(|path| path.parent().map(|p| p.to_owned()))
            .or_else(|| self.vault.clone())
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&directory, Some(&format!("{stem}.{ext}")));
        self.score_close_menu(cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut path))) = chosen.await {
                if path.extension().is_none_or(|e| e != ext) {
                    path.set_extension(ext);
                }
                let result = std::fs::write(&path, bytes).map_err(|error| error.to_string());
                this.update_in(cx, |this, _, cx| match result {
                    Ok(()) => this.report(
                        tf(
                            "已导出到 {path}，可用 MuseScore 打开",
                            &[("path", path.display().to_string())],
                        ),
                        cx,
                    ),
                    Err(error) => this.report(tf("导出失败：{error}", &[("error", error)]), cx),
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn score_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.score_close_menu(cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(path) = paths.first()
            {
                let path = path.clone();
                this.update_in(cx, |this, window, cx| {
                    if !this.feature("score_notation", cx) {
                        return;
                    }
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("mxl"))
                    {
                        this.report(
                            t(".mxl 是压缩格式，请先在 MuseScore 里另存为 .musicxml 再导入"),
                            cx,
                        );
                        return;
                    }
                    match std::fs::read_to_string(&path)
                        .map_err(|error| error.to_string())
                        .and_then(|text| eirvan_score::import_musicxml(&text))
                    {
                        Ok(score) => {
                            let notes = score
                                .events
                                .iter()
                                .map(|event| event.kind.pitches().len())
                                .sum::<usize>();
                            let abc = eirvan_score::to_abc(&score);
                            this.apply_format(
                                markdown_format::FormatOp::RawBlock(format!(
                                    "```abc\n{}\n```",
                                    abc.trim_end()
                                )),
                                window,
                                cx,
                            );
                            this.report(
                                tf(
                                    "已导入 MusicXML 并转成 ABC（{notes} 个音符）",
                                    &[("notes", notes.to_string())],
                                ),
                                cx,
                            );
                        }
                        Err(error) => this.report(tf("导入失败：{error}", &[("error", error)]), cx),
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn score_insert(
        &mut self,
        kind: ScoreKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let template = match kind {
            ScoreKind::Abc => {
                "```abc\nX:1\nT:小星星\nM:4/4\nL:1/4\nK:C\nC C G G | A A G2 |\nF F E E | D D C2 |\n```"
            }
            ScoreKind::Tab => {
                "```tab\nT:示例\nQ:1/4=90\ne|---0---3---|\nB|---1---0---|\nG|---0---0---|\nD|---2---0---|\nA|---3---2---|\nE|-------3---|\n```"
            }
            ScoreKind::Gongche => {
                "```gongche\nT:示例\n调: D\nM:4/4\nQ:1/4=80\n上 尺 工 六 | 五 乙 仕- |\n```"
            }
        };
        self.apply_format(
            markdown_format::FormatOp::RawBlock(template.to_owned()),
            window,
            cx,
        );
        // Template body selected: first keystroke replaces it
        // instead of prepending to 小星星.
        self.select_inserted_block_body(window, cx);
    }

    /// 250ms progress ticker while a score plays (spectrum
    /// canvases repaint themselves element-locally; this only
    /// moves the progress bar / time / note highlight).
    fn score_start_ticker(&mut self, cx: &mut Context<Self>) {
        {
            let mut inner = self.score_ui.inner.borrow_mut();
            if inner.ticker_running {
                return;
            }
            inner.ticker_running = true;
            inner.ticker_gen += 1;
        }
        let generation = self.score_ui.inner.borrow().ticker_gen;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        let snapshot = this.shared.score_player.snapshot();
                        let playing = snapshot.status == PlaybackStatus::Playing;
                        if !playing {
                            let mut inner = this.score_ui.inner.borrow_mut();
                            if inner.ticker_gen == generation {
                                inner.ticker_running = false;
                            }
                        }
                        cx.notify();
                        playing
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    /// Per-frame hook: request frames while score animations
    /// run so exits land, and notice the strip wanting to
    /// appear/disappear when audio starts/stops elsewhere.
    pub(super) fn score_frame_hook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.motion_mode(cx);
        let copied_recent = self
            .score_ui
            .inner
            .borrow()
            .copied
            .is_some_and(|(_, _, at)| at.elapsed() < Duration::from_millis(1500));
        if self.score_ui.any_animating(mode) || copied_recent {
            window.request_animation_frame();
        }
        let _ = cx;
    }

    fn spectrum_provider(&self) -> Arc<dyn Fn() -> SpectrumSnapshot + Send + Sync> {
        let score = self.shared.score_player.clone();
        let music = self.shared.music.borrow().player.clone();
        let ambient = self.shared.ambient.clone();
        Arc::new(move || {
            let mut merged = SpectrumSnapshot::default();
            for snapshot in [score.spectrum(), music.spectrum(), ambient.spectrum()] {
                if snapshot.active {
                    merged.active = true;
                    if merged.bands.len() < snapshot.bands.len() {
                        merged.bands.resize(snapshot.bands.len(), 0.);
                    }
                    for (slot, band) in merged.bands.iter_mut().zip(&snapshot.bands) {
                        *slot = slot.max(*band);
                    }
                }
            }
            merged
        })
    }

    fn spectrum_active(&self) -> bool {
        // Cheap checks only (this runs per shell render): the
        // band computation happens in the canvas paint.
        self.shared.score_player.spectrum().active
            || self.shared.music.borrow().player.spectrum().active
            || self.shared.ambient.current_kind().is_some()
    }

    /// Transparent spectrum strip above the status bar: rises
    /// from the status bar when audio plays, sinks back when
    /// it stops; interruptible either way.
    pub(super) fn spectrum_strip(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let settings = self.shared.settings();
        let wanted = settings.spectrum_enabled
            && self.feature("audio_spectrum", cx)
            && self.spectrum_active();
        let mode = self.motion_mode(cx);
        let value = {
            let mut inner = self.score_ui.inner.borrow_mut();
            if inner.strip_wanted != wanted {
                inner.strip_wanted = wanted;
                let target = if wanted { 1. } else { 0. };
                let designed = if wanted {
                    design::duration::PANEL
                } else {
                    design::duration::EXIT
                };
                match &mut inner.strip {
                    Some(anim) => anim.retarget(target, designed, mode),
                    None => {
                        let mut anim = Anim::settled(1. - target);
                        anim.retarget(target, designed, mode);
                        inner.strip = Some(anim);
                    }
                }
            }
            inner.strip.as_ref().map_or(0., |anim| anim.value(mode))
        };
        if value <= 0.01 {
            return None;
        }
        let travel = match mode {
            AnimationMode::Full => 10.,
            AnimationMode::Reduced => 2.,
            AnimationMode::Off => 0.,
        };
        Some(
            div()
                .h(px(40. * value))
                .overflow_hidden()
                .opacity(value)
                .px_4()
                .child(
                    div()
                        .h(px(38.))
                        .mt(px(travel * (1. - value)))
                        .child(spectrum_canvas(
                            ("ambient-spectrum-strip", 0),
                            self.spectrum_provider(),
                            settings.spectrum_style,
                            spectrum_color(&settings.spectrum_color, cx.theme()),
                            mode,
                        )),
                )
                .into_any_element(),
        )
    }

    /// Settings「主题」→「频谱」: switch, five styles, six
    /// colours, live preview. Every control dispatches.
    pub(super) fn spectrum_settings(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let theme = cx.theme().clone();
        let mode = self.motion_mode(cx);
        let fade = self
            .score_ui
            .inner
            .borrow()
            .settings_anim
            .as_ref()
            .map_or(1., |anim| anim.value(mode));
        let chip = |id: (&'static str, u64),
                    label: String,
                    selected: bool,
                    command: Command|
         -> gpui::AnyElement {
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(if selected {
                    theme.primary
                } else {
                    theme.border.opacity(design::hairline::SHELL)
                })
                .when(selected, |this| this.bg(theme.primary.opacity(0.14)))
                .cursor_pointer()
                .hover(|style| style.bg(theme.muted.opacity(0.7)))
                .active(|style| style.opacity(0.72))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.dispatch(command.clone(), window, cx);
                }))
                .child(div().text_size(px(12.)).child(label))
                .into_any_element()
        };
        let provider: Arc<dyn Fn() -> SpectrumSnapshot + Send + Sync> = {
            let live = self.spectrum_provider();
            Arc::new(move || {
                let snapshot = live();
                if snapshot.active {
                    return snapshot;
                }
                // Idle preview so styles/colours are visible
                // before anything plays (labelled as preview).
                let phase = Instant::now().elapsed().as_secs_f32();
                let bands = (0..eirvan_audio::spectrum::SPECTRUM_BANDS)
                    .map(|index| {
                        let x = index as f32 / 8.;
                        (0.35 + 0.3 * (x + phase * 2.).sin() * (x * 0.6).cos()).clamp(0.05, 0.9)
                    })
                    .collect();
                SpectrumSnapshot {
                    bands,
                    active: false,
                }
            })
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(chip(
                        ("spectrum-toggle", 0),
                        if settings.spectrum_enabled {
                            t("频谱：开").to_owned()
                        } else {
                            t("频谱：关").to_owned()
                        },
                        settings.spectrum_enabled,
                        Command::ScoreSpectrumToggle,
                    ))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child(t("有声音播放时在状态栏上方显示透明频谱")),
                    ),
            )
            .child(
                h_flex().gap_1().flex_wrap().children(
                    SpectrumStyle::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(index, style)| {
                            chip(
                                ("spectrum-style", index as u64),
                                t(style.label()).to_owned(),
                                settings.spectrum_style == style,
                                Command::ScoreSpectrumStyle(index as u8),
                            )
                        }),
                ),
            )
            .child(
                h_flex().gap_1().flex_wrap().children(
                    eirvan_settings::SPECTRUM_COLORS.iter().enumerate().map(
                        |(index, (id, label))| {
                            chip(
                                ("spectrum-color", index as u64),
                                t(label).to_owned(),
                                settings.spectrum_color == *id,
                                Command::ScoreSpectrumColor(index as u8),
                            )
                        },
                    ),
                ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child(t("乐谱高亮颜色")),
                    )
                    .children(eirvan_settings::SPECTRUM_COLORS.iter().enumerate().map(
                        |(index, (id, label))| {
                            chip(
                                ("score-highlight-color", index as u64),
                                t(label).to_owned(),
                                settings.score_highlight_color == *id,
                                Command::ScoreHighlightColor(index as u8),
                            )
                        },
                    )),
            )
            .child(
                div()
                    .h(px(44.))
                    .opacity(0.35 + 0.65 * fade)
                    .rounded(px(design::radius::CARD))
                    .border_1()
                    .border_color(theme.border.opacity(design::hairline::ROW))
                    .px_2()
                    .child(spectrum_canvas(
                        ("spectrum-settings-preview", 0),
                        provider,
                        settings.spectrum_style,
                        spectrum_color(&settings.spectrum_color, &theme),
                        mode,
                    )),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.muted_foreground)
                    .child(t("预览：播放氛围音、音乐或乐谱时显示真实频段")),
            )
            .into_any_element()
    }

    pub(super) fn score_spectrum_setting(&mut self, command: &Command, cx: &mut Context<Self>) {
        let mode = self.motion_mode(cx);
        match command {
            Command::ScoreSpectrumToggle => {
                let enabled = !self.shared.settings().spectrum_enabled;
                self.shared
                    .update_settings(|settings| settings.spectrum_enabled = enabled);
                self.report(
                    if enabled {
                        t("氛围频谱已开启")
                    } else {
                        t("氛围频谱已关闭")
                    },
                    cx,
                );
            }
            Command::ScoreSpectrumStyle(index) => {
                if let Some(style) = SpectrumStyle::ALL.get(usize::from(*index)) {
                    let style = *style;
                    self.shared
                        .update_settings(|settings| settings.spectrum_style = style);
                }
            }
            Command::ScoreSpectrumColor(index) => {
                if let Some((id, _)) = eirvan_settings::SPECTRUM_COLORS.get(usize::from(*index)) {
                    let id = (*id).to_owned();
                    self.shared
                        .update_settings(|settings| settings.spectrum_color = id);
                }
            }
            Command::ScoreHighlightColor(index) => {
                if let Some((id, _)) = eirvan_settings::SPECTRUM_COLORS.get(usize::from(*index)) {
                    let id = (*id).to_owned();
                    self.shared
                        .update_settings(|settings| settings.score_highlight_color = id);
                }
            }
            _ => return,
        }
        // Style/colour/switch change crossfades the preview.
        let mut inner = self.score_ui.inner.borrow_mut();
        let mut anim = Anim::settled(0.);
        anim.retarget(1., design::duration::MENU, mode);
        inner.settings_anim = Some(anim);
        drop(inner);
        self.shared.notify_all(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anim_reverses_from_current_pose() {
        let mut anim = Anim::settled(0.);
        anim.retarget(1., 160, AnimationMode::Full);
        anim.started = Instant::now() - Duration::from_millis(80);
        let mid = anim.value(AnimationMode::Full);
        assert!(mid > 0.5 && mid < 1.);
        anim.retarget(0., 160, AnimationMode::Full);
        // No jump at the reversal point.
        assert!((anim.value(AnimationMode::Full) - mid).abs() < 0.02);
        assert_eq!(anim.value(AnimationMode::Off), 0.);
    }

    #[test]
    fn score_source_recognises_fence_variants() {
        let (kind, body, _) = score_block_source("~~~abc\nC D E\n~~~").unwrap();
        assert_eq!(kind, ScoreKind::Abc);
        assert_eq!(body, "C D E");
        let (kind, _, _) = score_block_source("```guitar-tab\ne|---|\n```").unwrap();
        assert_eq!(kind, ScoreKind::Tab);
        assert!(score_block_source("```rust\nlet x = 1;\n```").is_none());
        assert!(score_block_source("普通段落").is_none());
    }

    #[test]
    fn playback_highlight_follows_position() {
        // Insert -> play -> highlight: the sounding event index
        // advances with position and clears after the end.
        let score = eirvan_score::parse_score(
            ScoreKind::Abc,
            "X:1\nM:4/4\nL:1/4\nQ:1/4=60\nK:C\nC D E F |",
        );
        assert!(!score.events.is_empty());
        let first = current_event(&score, 0.1);
        let later = current_event(&score, 2.1);
        assert!(first.is_some() && later.is_some());
        assert!(later.unwrap() > first.unwrap());
        assert_eq!(current_event(&score, 999.), None);
    }

    #[test]
    fn hide_is_one_of_two() {
        // The enum has no both-hidden state; transitions keep
        // exactly one surface at full opacity when settled.
        for hide in [Hide::None, Hide::Code, Hide::Image] {
            let code = f32::from(hide != Hide::Code);
            let image = f32::from(hide != Hide::Image);
            assert!(code + image >= 1.);
        }
    }
}
