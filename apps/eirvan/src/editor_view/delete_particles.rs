//! Delete dissolve effect, modelled on the phone-uninstall
//! reference the user supplied, redone to read as *slowly
//! dissolving* rather than bursting: the card does not vanish
//! and then play particles, and nothing explodes outward. An
//! irregular dissolution front creeps across the card; ahead
//! of it the card is still itself (ghost surface + folder
//! tongue), at the front the surface frays into grains, and
//! behind it those grains hang, swirl in slow turbulence and
//! fade. Grains take the card's own colours (surface tint,
//! folder/tag colour, a few dark text-coloured specks), never
//! generic white dust.
//!
//! Grains are 1.2–3px quads painted with `paint_quad` (scene
//! primitives, far cheaper than a path per grain), generated
//! once per burst and cached in it, so a frame only evaluates
//! positions. Deterministic per burst seed; counts capped
//! across simultaneous bursts.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Bounds, Hsla, PathBuilder, Pixels, canvas, point, px};

/// Total grains across all simultaneous bursts.
pub const MAX_PARTICLES: usize = 2600;
/// Grains for a single-entry delete.
pub const PER_BURST: usize = 1100;
/// Burst lifetime; the overlay drops bursts after this. Slow
/// on purpose: the user asked for 慢慢溶解， not a pop.
pub const LIFETIME: Duration = Duration::from_millis(2600);
/// Fraction of the lifetime the front needs to cross the card;
/// the rest is grains finishing their drift.
const SWEEP: f32 = 0.58;

/// One grain of the dissolved surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    /// Birth position in burst-local coordinates (on the card).
    pub x: f32,
    pub y: f32,
    /// Grain size in px (fine dust, never a tile).
    pub size: f32,
    /// Gentle drift velocity, px/s: slow rise, barely sideways.
    /// Kept small so the card melts in place instead of
    /// bursting apart.
    pub vx: f32,
    pub vy: f32,
    /// When the front reaches this grain, as a fraction of the
    /// lifetime. Before that the grain is still card surface.
    pub delay: f32,
    /// Colour pick 0..1 across the card palette (see
    /// `grain_color`): mostly surface, some card colour, a few
    /// dark specks like the name text dissolving.
    pub shade: f32,
    /// Turbulence phase for the swirling drift.
    pub phase: f32,
    /// Turbulence strength 0..1 (some grains swirl more).
    pub swirl: f32,
}

fn next_random(state: &mut u64) -> f32 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / (1u64 << 24) as f32
}

/// Smootherstep easing: the front starts gently, crosses at a
/// steady creep and settles — no initial bite.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * t * (t * (t * 6. - 15.) + 10.)
}

fn ease_inverse(y: f32) -> f32 {
    // Bisection; runs once per grain at burst creation.
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.;
        if ease(mid) < y {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.
}

/// Front position (burst-local x) at normalised time `t` for
/// the row at height fraction `gy`: the mean front plus a
/// multi-octave ragged offset, so bays and peninsulas of card
/// survive longer instead of a straight wipe line. The front
/// starts just left of the card and ends just right of it.
pub fn front_x(t: f32, width: f32, gy: f32, seed: u64) -> f32 {
    let mean = -width * 0.08 + ease(t / SWEEP) * width * 1.16;
    mean + front_noise(seed, gy) * width * 0.085
}

/// Raggedness of the front at height fraction `gy` for a seed:
/// three octaves of sine noise in roughly [-1, 1], smooth
/// enough that neighbouring rows erode together in patches.
fn front_noise(seed: u64, gy: f32) -> f32 {
    let a = ((seed % 251) as f32) * 0.731;
    let b = ((seed / 251 % 241) as f32) * 1.317;
    ((gy * 9. + a).sin() * 0.55 + (gy * 23. + b).sin() * 0.30 + (gy * 51. + a * 2.3).sin() * 0.15)
        .clamp(-1., 1.)
}

/// Grains scattered over the card surface, each born when the
/// irregular front reaches it. Delay inverts the same eased
/// sweep + row noise as `front_x`, so grains appear exactly
/// at the fraying edge — some rows dissolve well ahead of
/// their neighbours, never in a straight line.
pub fn particles(seed: u64, width: f32, height: f32, count: usize) -> Vec<Particle> {
    let count = count.min(MAX_PARTICLES);
    if count == 0 || width <= 0. || height <= 0. {
        return Vec::new();
    }
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..count)
        .map(|_| {
            let gx = next_random(&mut state);
            let gy = next_random(&mut state);
            // Invert front_x: mean front must reach
            // gx - noise*0.085 (in width fractions).
            let along = ((gx - front_noise(seed, gy) * 0.085 + 0.08) / 1.16).clamp(0., 1.);
            Particle {
                x: gx * width,
                y: gy * height,
                size: 1.2 + next_random(&mut state) * 1.9,
                vx: -5. + next_random(&mut state) * 17.,
                vy: -(7. + next_random(&mut state) * 26.),
                delay: (ease_inverse(along) * SWEEP).clamp(0., 0.92),
                shade: next_random(&mut state),
                phase: next_random(&mut state) * std::f32::consts::TAU,
                swirl: next_random(&mut state),
            }
        })
        .collect()
}

/// Grain state at normalised time `t`: (x, y, size, alpha).
/// Alpha 0 before the front arrives (still card) and after
/// the grain has faded; in between it eases away from the
/// surface (no burst), rises slowly, swirls in turbulence
/// that grows as it loosens, shrinks and fades.
pub fn particle_at(particle: &Particle, t: f32) -> (f32, f32, f32, f32) {
    let life = ((t - particle.delay) / (1. - particle.delay)).clamp(0., 1.);
    if life <= 0. || life >= 1. {
        return (particle.x, particle.y, particle.size, 0.);
    }
    let seconds = life * LIFETIME.as_secs_f32();
    // Ease-in displacement: grains detach gently and only
    // gradually pick up drift, the opposite of an explosion.
    let detach = 1. - (-1.15 * seconds).exp();
    let travel = detach * seconds * 0.55;
    // Turbulence: two crossing sine fields keyed to the birth
    // position, so nearby grains curl together in eddies
    // instead of jittering independently.
    let amp = (4. + particle.swirl * 11.) * life;
    let eddy_x = (particle.phase + seconds * 1.6 + particle.y * 0.021).sin() * amp;
    let eddy_y = (particle.phase * 1.7 + seconds * 1.25 + particle.x * 0.017).cos() * amp * 0.6;
    (
        particle.x + particle.vx * travel + eddy_x,
        particle.y + particle.vy * travel + eddy_y - 5. * seconds * seconds * 0.35,
        particle.size * (1. - 0.55 * life),
        (1. - life).powf(1.5) * (life * 9.).min(1.),
    )
}

/// The card's own colours, sampled at delete time: folder/tag
/// colour, card surface, and the dark foreground the name was
/// written in. Grains mix across these so the dissolve looks
/// like this card coming apart, not generic dust.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardPalette {
    pub card: Hsla,
    pub surface: Hsla,
    pub ink: Hsla,
}

fn mix_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    // Shortest hue path so blue→warm mixes don't go the long
    // way around the wheel.
    let mut dh = b.h - a.h;
    if dh > 0.5 {
        dh -= 1.;
    } else if dh < -0.5 {
        dh += 1.;
    }
    Hsla {
        h: (a.h + dh * t).rem_euclid(1.),
        s: a.s + (b.s - a.s) * t,
        l: a.l + (b.l - a.l) * t,
        a: 1.,
    }
}

/// Colour of one grain from the card palette: ~55% surface
/// tinted toward the card colour, ~35% the card colour
/// itself (lightness varied), ~10% ink specks.
pub fn grain_color(palette: &CardPalette, shade: f32) -> Hsla {
    if shade < 0.55 {
        mix_hsla(palette.surface, palette.card, 0.15 + shade * 0.7)
    } else if shade < 0.9 {
        let mut color = palette.card;
        color.l = (color.l + (shade - 0.725) * 0.35).clamp(0.05, 0.95);
        color.a = 1.;
        color
    } else {
        mix_hsla(palette.ink, palette.card, (shade - 0.9) * 3.)
    }
}

/// One in-flight dissolve burst over the window.
#[derive(Clone)]
pub struct ParticleBurst {
    pub id: u64,
    pub started: Instant,
    /// Entry bounds in window coordinates at delete time.
    pub origin: (f32, f32),
    pub size: (f32, f32),
    pub palette: CardPalette,
    pub seed: u64,
    /// Grains, generated once at capture (never per frame).
    pub grains: Rc<Vec<Particle>>,
    /// Entry name + kind, so the ghost reads as this file/folder.
    pub name: String,
    pub is_dir: bool,
}

impl ParticleBurst {
    pub fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.started) > LIFETIME
    }

    /// Normalised progress 0..1.
    pub fn progress(&self, now: Instant) -> f32 {
        (now.duration_since(self.started).as_secs_f32() / LIFETIME.as_secs_f32()).clamp(0., 1.)
    }
}

/// Per-burst grain count for `bursts` simultaneous deletes.
pub fn per_burst_count(bursts: usize) -> usize {
    if bursts == 0 {
        return 0;
    }
    (MAX_PARTICLES / bursts).clamp(90, PER_BURST)
}

fn paint_polygon(window: &mut gpui::Window, points: &[(f32, f32)], color: Hsla) {
    let points: Vec<_> = points.iter().map(|(x, y)| point(px(*x), px(*y))).collect();
    let mut builder = PathBuilder::fill();
    builder.add_polygon(&points, true);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// The still-solid part of the card: everything right of the
/// ragged front, plus a translucent fraying fringe just
/// behind the edge where the surface is already coming
/// apart. Drawn as polygons whose left edge follows the
/// front noise, so the card visibly erodes in patches.
fn paint_remaining_card(
    window: &mut gpui::Window,
    burst: &ParticleBurst,
    ox: f32,
    oy: f32,
    t: f32,
) {
    let (w, h) = burst.size;
    let rows = 40;
    // Fraying fringe first (behind the solid edge): same
    // ragged outline shifted left, fading as the front passes.
    for (shift, alpha) in [(0.055, 0.30), (0.028, 0.52)] {
        let mut points = Vec::with_capacity(rows + 3);
        let mut any = false;
        for row in 0..=rows {
            let gy = row as f32 / rows as f32;
            let edge = (front_x(t, w, gy, burst.seed) - w * shift).clamp(0., w);
            any |= edge < w;
            points.push((ox + edge, oy + gy * h));
        }
        if !any {
            continue;
        }
        points.push((ox + w, oy + h));
        points.push((ox + w, oy));
        let mut fringe = mix_hsla(burst.palette.surface, burst.palette.card, 0.35);
        fringe.a = alpha;
        paint_polygon(window, &points, fringe);
    }
    let mut points = Vec::with_capacity(rows + 3);
    let mut any = false;
    for row in 0..=rows {
        let gy = row as f32 / rows as f32;
        let edge = front_x(t, w, gy, burst.seed).clamp(0., w);
        any |= edge < w;
        points.push((ox + edge, oy + gy * h));
    }
    if any {
        points.push((ox + w, oy + h));
        points.push((ox + w, oy));
        let mut body = mix_hsla(burst.palette.surface, burst.palette.card, 0.22);
        body.a = 0.96;
        paint_polygon(window, &points, body);
    }
    if burst.is_dir {
        // Folder tongue, eaten row by row like the body: it
        // survives only where the front has not reached it.
        let tongue_right = w * 0.42;
        let tongue_rows = 6;
        let mut points = Vec::with_capacity(tongue_rows + 3);
        let mut any = false;
        for row in 0..=tongue_rows {
            let gy = row as f32 / tongue_rows as f32 * 0.13;
            let edge = front_x(t, w, gy, burst.seed).clamp(0., tongue_right);
            any |= edge < tongue_right;
            points.push((ox + edge, oy - h * 0.02 + gy * h));
        }
        if any {
            points.push((ox + tongue_right, oy + h * 0.11));
            points.push((ox + tongue_right, oy - h * 0.02));
            let mut tongue = burst.palette.card;
            tongue.a = 0.96;
            paint_polygon(window, &points, tongue);
        }
    }
}

/// Canvas overlay painting every live burst: eroding card
/// first, then the grains it dissolved into.
pub fn particle_canvas(bursts: Vec<ParticleBurst>) -> impl gpui::IntoElement + gpui::Styled {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let now = Instant::now();
            for burst in &bursts {
                let t = burst.progress(now);
                if t >= 1. {
                    continue;
                }
                let ox = bounds.origin.x.as_f32() + burst.origin.0;
                let oy = bounds.origin.y.as_f32() + burst.origin.1;
                paint_remaining_card(window, burst, ox, oy, t);
                for particle in burst.grains.iter() {
                    let (x, y, size, alpha) = particle_at(particle, t);
                    if alpha <= 0.01 || size <= 0.3 {
                        continue;
                    }
                    let mut color = grain_color(&burst.palette, particle.shade);
                    color.a = alpha * 0.95;
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(ox + x - size / 2.), px(oy + y - size / 2.)),
                            gpui::size(px(size), px(size)),
                        ),
                        color,
                    ));
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particles_are_capped_and_deterministic() {
        let a = particles(42, 264., 198., 100_000);
        assert_eq!(a.len(), MAX_PARTICLES);
        assert_eq!(a, particles(42, 264., 198., 100_000));
        assert_ne!(a, particles(43, 264., 198., 100_000));
        assert!(particles(1, 0., 10., 10).is_empty());
    }

    #[test]
    fn grains_are_fine_dust_not_tiles() {
        for particle in particles(7, 264., 198., PER_BURST) {
            assert!(particle.size < 3.5, "grain {}px is a tile", particle.size);
            assert!(particle.x >= 0. && particle.x <= 264.);
            assert!(particle.y >= 0. && particle.y <= 198.);
        }
    }

    #[test]
    fn grains_are_born_at_the_irregular_front() {
        for particle in particles(7, 200., 100., 400) {
            let gy = particle.y / 100.;
            let (_, _, _, before) = particle_at(&particle, (particle.delay - 0.02).max(0.));
            if particle.delay > 0.02 {
                assert_eq!(before, 0.);
            }
            let (_, _, _, after) = particle_at(&particle, particle.delay + 0.03);
            assert!(after > 0., "grain should appear at the front");
            assert!(
                front_x(particle.delay + 0.03, 200., gy, 7) > particle.x - 200. * 0.06,
                "front must have reached the grain"
            );
        }
        // Front crosses the whole card during the sweep, and
        // rows disagree about where it is (irregular, not a
        // straight wipe).
        assert!(front_x(0., 200., 0.5, 7) < 0.);
        assert!(front_x(SWEEP, 200., 0.5, 7) > 200.);
        let edges: Vec<f32> = (0..=20)
            .map(|row| front_x(SWEEP / 2., 200., row as f32 / 20., 7))
            .collect();
        let spread = edges.iter().cloned().fold(f32::MIN, f32::max)
            - edges.iter().cloned().fold(f32::MAX, f32::min);
        assert!(spread > 12., "front spread {spread}px is a straight line");
    }

    #[test]
    fn dissolve_is_slow_and_never_bursts() {
        // Lifetime is a slow melt, velocities are a gentle
        // rise, and no grain ever travels far from the card.
        assert!(LIFETIME >= Duration::from_millis(2400));
        for particle in particles(7, 200., 100., PER_BURST) {
            assert!(particle.vy > -40. && particle.vy < 0.);
            assert!(particle.vx.abs() < 20.);
            for step in 0..=10 {
                let t = particle.delay + (1. - particle.delay) * step as f32 / 10.;
                let (x, y, _, _) = particle_at(&particle, t);
                assert!(
                    (x - particle.x).abs() < 55. && (y - particle.y).abs() < 70.,
                    "grain flew ({}, {}) from ({}, {})",
                    x,
                    y,
                    particle.x,
                    particle.y
                );
            }
        }
        // Early motion is slower than later motion (detach,
        // not explosion): displacement in the first fifth of
        // a grain's life is a small share of its total.
        let particle = particles(7, 100., 80., 1)[0];
        let at = |frac: f32| particle_at(&particle, particle.delay + (1. - particle.delay) * frac);
        let (x1, y1, _, _) = at(0.2);
        let (x2, y2, size2, alpha2) = at(0.6);
        let early = ((x1 - particle.x).powi(2) + (y1 - particle.y).powi(2)).sqrt();
        let later = ((x2 - particle.x).powi(2) + (y2 - particle.y).powi(2)).sqrt();
        assert!(early < later * 0.6, "grain burst off: {early} vs {later}");
        assert!(size2 < particle.size && alpha2 > 0. && alpha2 < 1.);
        let (_, _, _, alpha_end) = particle_at(&particle, 1.);
        assert_eq!(alpha_end, 0.);
    }

    #[test]
    fn grains_take_card_colours() {
        let palette = CardPalette {
            card: Hsla {
                h: 0.58,
                s: 0.8,
                l: 0.5,
                a: 1.,
            },
            surface: Hsla {
                h: 0.6,
                s: 0.1,
                l: 0.95,
                a: 1.,
            },
            ink: Hsla {
                h: 0.6,
                s: 0.3,
                l: 0.12,
                a: 1.,
            },
        };
        // Surface grains stay light, card grains keep the hue,
        // ink specks stay dark; nothing becomes generic white.
        assert!(grain_color(&palette, 0.2).l > 0.7);
        let card = grain_color(&palette, 0.72);
        assert!((card.h - 0.58).abs() < 0.01 && card.s > 0.6);
        assert!(grain_color(&palette, 0.95).l < 0.35);
    }

    #[test]
    fn per_burst_count_respects_total_cap() {
        assert_eq!(per_burst_count(1), PER_BURST);
        assert!(per_burst_count(10) * 10 <= MAX_PARTICLES + 10 * 90);
        assert_eq!(per_burst_count(0), 0);
    }
}
