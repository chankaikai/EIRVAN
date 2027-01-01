//! Live spectrum tap: wraps a rodio source, mixes frames to
//! mono and periodically publishes log-spaced spectrum bands
//! (computed by `eirvan_score::spectrum_bands`) for the
//! ambient spectrum strip. The tap never alters the audio.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Bands published by every tap / player (UI resamples).
pub const SPECTRUM_BANDS: usize = 48;

#[derive(Clone, Debug)]
pub struct SpectrumSnapshot {
    pub bands: Vec<f32>,
    /// True while samples arrived recently (< 400 ms).
    pub active: bool,
}

impl Default for SpectrumSnapshot {
    fn default() -> SpectrumSnapshot {
        SpectrumSnapshot {
            bands: vec![0.0; SPECTRUM_BANDS],
            active: false,
        }
    }
}

struct SpectrumState {
    bands: Vec<f32>,
    updated: Option<Instant>,
}

/// Shared spectrum state between an audio thread and the UI.
#[derive(Clone)]
pub struct SpectrumTap {
    state: Arc<Mutex<SpectrumState>>,
}

impl Default for SpectrumTap {
    fn default() -> SpectrumTap {
        SpectrumTap::new()
    }
}

impl SpectrumTap {
    pub fn new() -> SpectrumTap {
        SpectrumTap {
            state: Arc::new(Mutex::new(SpectrumState {
                bands: vec![0.0; SPECTRUM_BANDS],
                updated: None,
            })),
        }
    }

    pub fn snapshot(&self) -> SpectrumSnapshot {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        SpectrumSnapshot {
            bands: state.bands.clone(),
            active: state
                .updated
                .is_some_and(|at| at.elapsed() < Duration::from_millis(400)),
        }
    }

    /// Publishes bands from a mono window (score player and
    /// ambient loop call this directly; the source tap calls it
    /// as samples flow).
    pub fn publish_window(&self, window: &[f32], sample_rate: u32) {
        let bands = eirvan_score::spectrum_bands(window, SPECTRUM_BANDS, sample_rate);
        self.publish_bands(bands);
    }

    pub fn publish_bands(&self, bands: Vec<f32>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // Attack fast, release slow: bars jump up with the music
        // and fall smoothly instead of flickering.
        for (slot, next) in state.bands.iter_mut().zip(bands.iter()) {
            *slot = if *next > *slot {
                *next
            } else {
                *slot * 0.72 + *next * 0.28
            };
        }
        state.updated = Some(Instant::now());
    }

    pub fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.bands.iter_mut().for_each(|band| *band = 0.0);
        state.updated = None;
    }
}

/// Rodio source wrapper feeding a [`SpectrumTap`].
pub struct TapSource<S> {
    inner: S,
    tap: SpectrumTap,
    channels: usize,
    channel_cursor: usize,
    frame_sum: f32,
    window: Vec<f32>,
}

impl<S> TapSource<S>
where
    S: rodio::Source,
{
    pub fn new(inner: S, tap: SpectrumTap) -> TapSource<S> {
        let channels = usize::from(inner.channels()).max(1);
        TapSource {
            inner,
            tap,
            channels,
            channel_cursor: 0,
            frame_sum: 0.0,
            window: Vec::with_capacity(2048),
        }
    }
}

impl<S> Iterator for TapSource<S>
where
    S: rodio::Source,
{
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let sample = self.inner.next()?;
        self.frame_sum += sample;
        self.channel_cursor += 1;
        if self.channel_cursor >= self.channels {
            self.window.push(self.frame_sum / self.channels as f32);
            self.frame_sum = 0.0;
            self.channel_cursor = 0;
            if self.window.len() >= 2048 {
                let rate = self.inner.sample_rate();
                self.tap.publish_window(&self.window, rate);
                // 50% overlap keeps the strip fluid.
                self.window.drain(..1024);
            }
        }
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S> rodio::Source for TapSource<S>
where
    S: rodio::Source,
{
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.window.clear();
        self.inner.try_seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_publishes_bands_without_altering_audio() {
        let tap = SpectrumTap::new();
        let samples: Vec<f32> = (0..8192)
            .map(|i| (i as f32 / 22_050.0 * 440.0 * std::f32::consts::TAU).sin() * 0.6)
            .collect();
        let source = rodio::buffer::SamplesBuffer::new(1, 22_050, samples.clone());
        let tapped: Vec<f32> = TapSource::new(source, tap.clone()).collect();
        assert_eq!(tapped.len(), samples.len());
        assert!(
            tapped
                .iter()
                .zip(samples.iter())
                .all(|(a, b)| (a - b).abs() < 0.001)
        );
        let snapshot = tap.snapshot();
        assert!(snapshot.active);
        assert!(snapshot.bands.iter().any(|band| *band > 0.2));
    }
}
