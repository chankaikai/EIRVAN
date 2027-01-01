//! Playback synthesis and spectrum analysis.
//!
//! Synthesis is a small piano-like additive voice (harmonics
//! with exponential decay, soft attack) — honest synthesis, not
//! a sampled instrument. Spectrum bands use Goertzel filters on
//! a Hann window over log-spaced frequencies, shared by the
//! score player and the ambient-music spectrum strip.

use super::Score;
use super::interchange::merged_notes;

/// Renders the whole score (repeats expanded, ties merged) to
/// mono f32 samples at `sample_rate`. Capped at 15 minutes so a
/// pathological block cannot allocate unbounded memory.
pub fn synth_samples(score: &Score, sample_rate: u32) -> Vec<f32> {
    let seconds_per_beat = 60.0 / score.tempo_bpm.max(1.0);
    let events = score.playback_events();
    let total_beats = events.iter().map(|e| e.end()).fold(0.0, f64::max);
    let total_seconds = (total_beats * seconds_per_beat + 0.35).min(900.0);
    let len = (total_seconds * f64::from(sample_rate)) as usize;
    let mut samples = vec![0.0f32; len];
    for (start, dur, pitch, voice) in merged_notes(&events) {
        let start_sample = (start * seconds_per_beat * f64::from(sample_rate)) as usize;
        if start_sample >= len {
            continue;
        }
        let note_seconds = (dur * seconds_per_beat).max(0.08);
        // Let the tail ring a little past the written length.
        let render_seconds = note_seconds + 0.25;
        let render_len =
            ((render_seconds * f64::from(sample_rate)) as usize).min(len - start_sample);
        let frequency = pitch.frequency();
        let velocity = if voice == 0 { 0.5 } else { 0.36 };
        // Lower notes ring longer than high ones.
        let decay = (2.6 - (pitch.midi as f64 - 40.0) * 0.018).clamp(1.1, 2.6);
        for i in 0..render_len {
            let t = i as f64 / f64::from(sample_rate);
            let attack = (t / 0.006).min(1.0);
            let release = if t > note_seconds {
                (-(t - note_seconds) * 14.0).exp()
            } else {
                1.0
            };
            let envelope = attack * (-t * decay).exp() * release;
            let mut value = 0.0f64;
            for (harmonic, gain) in [
                (1.0, 1.0),
                (2.0, 0.45),
                (3.0, 0.22),
                (4.0, 0.10),
                (5.0, 0.05),
            ] {
                value += gain
                    * (std::f64::consts::TAU * frequency * harmonic * t).sin()
                    * (-t * decay * harmonic * 0.7).exp();
            }
            samples[start_sample + i] += (value * envelope * velocity) as f32;
        }
    }
    // Soft-normalize so dense chords do not clip.
    let peak = samples.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
    if peak > 0.88 {
        let gain = 0.88 / peak;
        for sample in samples.iter_mut() {
            *sample *= gain;
        }
    }
    samples
}

/// Spectrum magnitudes in `bands` log-spaced bands
/// (55 Hz .. 8 kHz), each 0..=1. `window` is a slice of mono
/// samples (any length; 1024-4096 works well). Silence gives
/// all-zero bands.
pub fn spectrum_bands(window: &[f32], bands: usize, sample_rate: u32) -> Vec<f32> {
    if bands == 0 {
        return Vec::new();
    }
    if window.is_empty() || sample_rate == 0 {
        return vec![0.0; bands];
    }
    let n = window.len() as f64;
    // Hann window.
    let windowed: Vec<f64> = window
        .iter()
        .enumerate()
        .map(|(i, sample)| {
            let hann = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (n - 1.0).max(1.0)).cos();
            f64::from(*sample) * hann
        })
        .collect();
    let min_freq = 55.0f64;
    let max_freq = 8_000.0f64.min(f64::from(sample_rate) / 2.0);
    (0..bands)
        .map(|band| {
            let fraction = if bands == 1 {
                0.0
            } else {
                band as f64 / (bands - 1) as f64
            };
            let frequency = min_freq * (max_freq / min_freq).powf(fraction);
            // Goertzel.
            let omega = std::f64::consts::TAU * frequency / f64::from(sample_rate);
            let coefficient = 2.0 * omega.cos();
            let (mut s1, mut s2) = (0.0f64, 0.0f64);
            for sample in &windowed {
                let s0 = sample + coefficient * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = s1 * s1 + s2 * s2 - coefficient * s1 * s2;
            let magnitude = power.max(0.0).sqrt() / (n / 2.0);
            // Perceptual-ish compression into 0..=1.
            (magnitude.sqrt() * 1.6).clamp(0.0, 1.0) as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{ScoreKind, parse_score};
    use super::*;

    #[test]
    fn synth_produces_audible_bounded_samples() {
        let score = parse_score(ScoreKind::Abc, "K:C\nL:1/4\nQ:1/4=120\nC E G c |\n");
        let samples = synth_samples(&score, 22_050);
        // 4 beats at 120bpm = 2s + tail.
        assert!(samples.len() > 22_050 * 2);
        assert!(samples.iter().all(|s| s.abs() <= 1.0));
        let peak = samples.iter().fold(0.0f32, |a, s| a.max(s.abs()));
        assert!(peak > 0.15, "peak {peak}");
    }

    #[test]
    fn spectrum_bands_peak_near_the_note() {
        let score = parse_score(ScoreKind::Abc, "K:C\nL:1/1\nA |\n");
        let samples = synth_samples(&score, 22_050);
        let bands = spectrum_bands(&samples[2_000..6_096], 32, 22_050);
        assert_eq!(bands.len(), 32);
        let peak_band = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap();
        // A4 = 440 Hz; log bands 55..8000: fraction
        // ln(440/55)/ln(8000/55) ≈ 0.42 -> band ≈ 13.
        assert!((10..=17).contains(&peak_band), "peak band {peak_band}");
        assert!(
            spectrum_bands(&[0.0; 1024], 16, 22_050)
                .iter()
                .all(|b| *b == 0.0)
        );
    }
}
