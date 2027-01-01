//! Ambient sound （氛围音）: rain, fireplace, wind and typing clicks.
//!
//! These are **program-synthesized** (filtered noise + shaped
//! impulses), not recordings: no suitable CC0 loops were bundled
//! this round, and the settings UI and `docs/audio-licenses.md`
//! say so plainly instead of dressing synthesis up as sampling.
//! The guide page-turn remains a real CC0 recording (see lib.rs).
//! If real CC0 loops are added later they replace [`synth_loop`]
//! behind the same player.
//!
//! Playback: one looping sink for rain/fireplace/wind with live
//! volume control; typing is per-keystroke clicks
//! ([`play_key_click`]) so it follows the user's actual typing
//! instead of looping fake typing at them. Any audio failure is
//! silent, same rule as the page turn.

use std::sync::{Arc, Mutex};

use rodio::Source as _;

/// Sample rate for synthesized ambient audio.
pub const SAMPLE_RATE: u32 = 22_050;
/// Loop length; long enough that repetition is not obvious, short
/// enough to synthesize instantly.
pub const LOOP_SECONDS: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmbientKind {
    Rain,
    Fireplace,
    Wind,
    /// Per-keystroke clicks; no loop.
    Typing,
}

impl AmbientKind {
    pub const ALL: [AmbientKind; 4] = [
        AmbientKind::Rain,
        AmbientKind::Fireplace,
        AmbientKind::Wind,
        AmbientKind::Typing,
    ];

    pub fn id(self) -> &'static str {
        match self {
            AmbientKind::Rain => "rain",
            AmbientKind::Fireplace => "fireplace",
            AmbientKind::Wind => "wind",
            AmbientKind::Typing => "typing",
        }
    }

    /// Unknown ids (hand-edited settings) fall back to rain.
    pub fn from_id(id: &str) -> Self {
        match id {
            "fireplace" => AmbientKind::Fireplace,
            "wind" => AmbientKind::Wind,
            "typing" => AmbientKind::Typing,
            _ => AmbientKind::Rain,
        }
    }

    pub fn is_loop(self) -> bool {
        !matches!(self, AmbientKind::Typing)
    }
}

/// Deterministic xorshift64* noise source: synthesis must be
/// reproducible for tests and identical across machines.
struct Noise(u64);

impl Noise {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    /// White noise in -1..1.
    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        let value = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((value >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }

    /// 0..1 for impulse placement.
    fn unit(&mut self) -> f32 {
        (self.next() + 1.0) / 2.0
    }
}

/// One-pole lowpass state.
struct LowPass {
    state: f32,
    alpha: f32,
}

impl LowPass {
    fn new(cutoff_hz: f32, sample_rate: u32) -> Self {
        let alpha = 1.0 - (-2.0 * std::f32::consts::PI * cutoff_hz / sample_rate as f32).exp();
        Self { state: 0.0, alpha }
    }

    fn next(&mut self, input: f32) -> f32 {
        self.state += self.alpha * (input - self.state);
        self.state
    }
}

fn normalize(samples: &mut [f32], peak: f32) {
    let max = samples.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
    if max > 0.0 {
        let gain = peak / max;
        for sample in samples.iter_mut() {
            *sample *= gain;
        }
    }
}

/// Crossfades the tail into the head so the loop point is seamless
/// (filtered noise otherwise clicks once per loop).
fn make_seamless(samples: &mut [f32], fade: usize) {
    let len = samples.len();
    if fade == 0 || len < fade * 2 {
        return;
    }
    for i in 0..fade {
        let t = i as f32 / fade as f32;
        let head = samples[i];
        let tail = samples[len - fade + i];
        samples[i] = head * t + tail * (1.0 - t);
    }
    // The faded tail region is now duplicated into the head; the
    // player loops the whole buffer, so also ramp the last `fade`
    // samples toward the first sample value.
    let first = samples[0];
    for i in 0..fade {
        let t = i as f32 / fade as f32;
        let index = len - fade + i;
        samples[index] = samples[index] * (1.0 - t) + first * t;
    }
}

/// Synthesizes one seamless ambient loop (mono, [`SAMPLE_RATE`]).
/// Typing has no loop and returns an empty buffer.
pub fn synth_loop(kind: AmbientKind) -> Vec<f32> {
    if !kind.is_loop() {
        return Vec::new();
    }
    let len = (SAMPLE_RATE * LOOP_SECONDS) as usize;
    let mut noise = Noise::new(match kind {
        AmbientKind::Rain => 0x9e37_79b9_7f4a_7c15,
        AmbientKind::Fireplace => 0xc2b2_ae3d_27d4_eb4f,
        AmbientKind::Wind => 0x1656_67b1_9e37_79f9,
        AmbientKind::Typing => 1,
    });
    let mut samples = vec![0.0f32; len];
    match kind {
        AmbientKind::Rain => {
            // Broad filtered-noise wash + sparse droplet patter.
            let mut wash = LowPass::new(1_400.0, SAMPLE_RATE);
            let mut patter = LowPass::new(4_500.0, SAMPLE_RATE);
            let mut drop = 0.0f32;
            for sample in samples.iter_mut() {
                let white = noise.next();
                if noise.unit() < 0.0016 {
                    drop = 0.7 + noise.unit() * 0.6;
                }
                drop *= 0.94;
                *sample = wash.next(white) * 1.6 + patter.next(white * drop) * 0.8;
            }
            normalize(&mut samples, 0.5);
        }
        AmbientKind::Fireplace => {
            // Low brown-ish rumble + random crackle pops.
            let mut rumble = LowPass::new(320.0, SAMPLE_RATE);
            let mut crackle_filter = LowPass::new(2_800.0, SAMPLE_RATE);
            let mut crackle = 0.0f32;
            for sample in samples.iter_mut() {
                let white = noise.next();
                if noise.unit() < 0.00045 {
                    crackle = 0.8 + noise.unit();
                }
                crackle *= 0.90;
                *sample = rumble.next(white) * 2.4 + crackle_filter.next(white * crackle) * 1.1;
            }
            normalize(&mut samples, 0.55);
        }
        AmbientKind::Wind => {
            // Filtered noise breathing on a slow, irregular LFO.
            let mut body = LowPass::new(650.0, SAMPLE_RATE);
            let mut whistle = LowPass::new(1_900.0, SAMPLE_RATE);
            for (index, sample) in samples.iter_mut().enumerate() {
                let t = index as f32 / SAMPLE_RATE as f32;
                let gust = 0.55
                    + 0.30 * (t * 0.23 * std::f32::consts::TAU).sin()
                    + 0.15 * (t * 0.071 * std::f32::consts::TAU + 1.7).sin();
                let white = noise.next();
                *sample = (body.next(white) * 1.9 + whistle.next(white) * 0.35) * gust.max(0.08);
            }
            normalize(&mut samples, 0.5);
        }
        AmbientKind::Typing => unreachable!("loop kinds only"),
    }
    make_seamless(&mut samples, SAMPLE_RATE as usize / 2);
    samples
}

/// One typing click: a short filtered burst with a low thock,
/// varied by `seed` so consecutive keys do not sound identical.
pub fn synth_key_click(seed: u64) -> Vec<f32> {
    let len = (SAMPLE_RATE as f32 * 0.055) as usize;
    let mut noise = Noise::new(0x85eb_ca6b ^ seed.wrapping_mul(0x27d4_eb2f));
    let brightness = 2_600.0 + (seed % 5) as f32 * 350.0;
    let mut filter = LowPass::new(brightness, SAMPLE_RATE);
    let thock_hz = 150.0 + (seed % 4) as f32 * 22.0;
    let mut samples = Vec::with_capacity(len);
    for index in 0..len {
        let t = index as f32 / SAMPLE_RATE as f32;
        let decay = (-t * 95.0).exp();
        let burst = filter.next(noise.next()) * decay;
        let thock = (t * thock_hz * std::f32::consts::TAU).sin() * (-t * 70.0).exp() * 0.35;
        samples.push(burst * 1.5 + thock);
    }
    normalize(&mut samples, 0.6);
    samples
}

/// Plays one typing click on a detached thread. Silent on any
/// audio failure; `volume` is clamped 0..=1.
pub fn play_key_click(volume: f32, seed: u64) {
    let volume = volume.clamp(0.0, 1.0);
    if volume <= 0.0 {
        return;
    }
    let samples = synth_key_click(seed);
    std::thread::spawn(move || {
        let Ok(stream) = rodio::OutputStreamBuilder::open_default_stream() else {
            return;
        };
        let sink = rodio::Sink::connect_new(stream.mixer());
        sink.set_volume(volume);
        sink.append(rodio::buffer::SamplesBuffer::new(1, SAMPLE_RATE, samples));
        sink.sleep_until_end();
    });
}

/// The looping ambient player. Cheap to clone (shared control
/// state); starting a new kind replaces the old loop, volume
/// applies live. rodio's `Sink` is not cloneable in 0.21, so the
/// playback thread owns the sink and polls this control state.
#[derive(Clone, Default)]
pub struct AmbientPlayer {
    control: Arc<Mutex<AmbientControl>>,
}

#[derive(Default)]
struct AmbientControl {
    kind: Option<AmbientKind>,
    volume: f32,
    /// Loop samples + start stamp, for spectrum bands computed
    /// from the exact samples being looped.
    loop_samples: Option<(std::sync::Arc<Vec<f32>>, std::time::Instant)>,
    /// Generation counter: a playback thread exits when its
    /// generation is no longer current (stop / kind switch).
    generation: u64,
}

impl AmbientPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current_kind(&self) -> Option<AmbientKind> {
        self.control.lock().unwrap_or_else(|e| e.into_inner()).kind
    }

    /// Starts (or restarts) the loop for `kind`. Typing has no
    /// loop: starting it just stops any loop.
    pub fn start(&self, kind: AmbientKind, volume: f32) {
        let generation = {
            let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
            control.generation += 1;
            control.kind = Some(kind);
            control.volume = volume.clamp(0.0, 1.0);
            control.generation
        };
        if !kind.is_loop() {
            return;
        }
        let samples = synth_loop(kind);
        {
            let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
            control.loop_samples = Some((
                std::sync::Arc::new(samples.clone()),
                std::time::Instant::now(),
            ));
        }
        let control = self.control.clone();
        std::thread::spawn(move || {
            let Ok(stream) = rodio::OutputStreamBuilder::open_default_stream() else {
                return;
            };
            let sink = rodio::Sink::connect_new(stream.mixer());
            sink.append(
                rodio::buffer::SamplesBuffer::new(1, SAMPLE_RATE, samples).repeat_infinite(),
            );
            loop {
                let (current, volume) = {
                    let control = control.lock().unwrap_or_else(|e| e.into_inner());
                    (control.generation, control.volume)
                };
                if current != generation {
                    sink.stop();
                    break;
                }
                sink.set_volume(volume);
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
            drop(stream);
        });
    }

    pub fn set_volume(&self, volume: f32) {
        self.control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .volume = volume.clamp(0.0, 1.0);
    }

    pub fn stop(&self) {
        let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        control.generation += 1;
        control.kind = None;
        control.loop_samples = None;
    }

    /// Spectrum bands of the looping ambient sound at the
    /// current loop position (inactive when nothing loops).
    pub fn spectrum(&self) -> super::spectrum::SpectrumSnapshot {
        let control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        let Some((samples, started)) = &control.loop_samples else {
            return super::spectrum::SpectrumSnapshot::default();
        };
        if samples.is_empty() {
            return super::spectrum::SpectrumSnapshot::default();
        }
        let at = (started.elapsed().as_secs_f32() * SAMPLE_RATE as f32) as usize % samples.len();
        let window: Vec<f32> = (0..2048)
            .map(|i| samples[(at + i) % samples.len()] * control.volume)
            .collect();
        super::spectrum::SpectrumSnapshot {
            bands: eirvan_score::spectrum_bands(
                &window,
                super::spectrum::SPECTRUM_BANDS,
                SAMPLE_RATE,
            ),
            active: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn loops_are_audible_bounded_deterministic_and_seamless() {
        for kind in [AmbientKind::Rain, AmbientKind::Fireplace, AmbientKind::Wind] {
            let samples = synth_loop(kind);
            assert_eq!(samples.len(), (SAMPLE_RATE * LOOP_SECONDS) as usize);
            assert!(samples.iter().all(|s| s.abs() <= 0.6), "{kind:?} peak");
            assert!(
                rms(&samples) > 0.02,
                "{kind:?} too quiet: {}",
                rms(&samples)
            );
            // Deterministic: same kind, same samples.
            assert_eq!(samples, synth_loop(kind));
            // Loop point does not click.
            let jump = (samples[0] - samples[samples.len() - 1]).abs();
            assert!(jump < 0.05, "{kind:?} loop jump {jump}");
        }
        assert!(synth_loop(AmbientKind::Typing).is_empty());
    }

    #[test]
    fn kinds_have_distinct_character() {
        let rain = synth_loop(AmbientKind::Rain);
        let fire = synth_loop(AmbientKind::Fireplace);
        let wind = synth_loop(AmbientKind::Wind);
        assert_ne!(rain, fire);
        assert_ne!(rain, wind);
        assert_ne!(fire, wind);
    }

    #[test]
    fn key_click_is_short_decaying_and_varies() {
        let click = synth_key_click(3);
        assert!(click.len() < SAMPLE_RATE as usize / 10);
        assert!(click.iter().all(|s| s.abs() <= 0.65));
        let head = rms(&click[..click.len() / 4]);
        let tail = rms(&click[click.len() * 3 / 4..]);
        assert!(head > tail * 2.0, "head {head} tail {tail}");
        assert_ne!(synth_key_click(1), synth_key_click(2));
        assert_eq!(synth_key_click(5), synth_key_click(5));
    }

    #[test]
    fn kind_ids_round_trip_with_rain_fallback() {
        for kind in AmbientKind::ALL {
            assert_eq!(AmbientKind::from_id(kind.id()), kind);
        }
        assert_eq!(AmbientKind::from_id("bogus"), AmbientKind::Rain);
    }
}
