//! Score playback: synthesized samples (from
//! `eirvan_score::synth_samples`) on a rodio sink with
//! pause/resume, seek-by-restart-from-offset (exact for a
//! sample buffer), progress snapshot and live spectrum bands
//! computed from the samples at the playhead.

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::music::PlaybackStatus;
use super::spectrum::{SPECTRUM_BANDS, SpectrumSnapshot, SpectrumTap};

#[derive(Clone, Debug, Default)]
pub struct ScoreSnapshot {
    pub status: PlaybackStatus,
    /// Caller-chosen id of the playing block (0 = none).
    pub block_key: u64,
    pub position: f32,
    pub duration: f32,
    pub error: Option<String>,
    /// Bumped when playback ends on its own.
    pub finished_generation: u64,
}

enum Command {
    Play {
        block_key: u64,
        samples: Arc<Vec<f32>>,
        sample_rate: u32,
        duration: f32,
        start: f32,
    },
    Pause,
    Resume,
    Stop,
    Seek(f32),
}

/// One score player per app; cheap to clone.
#[derive(Clone)]
pub struct ScorePlayer {
    commands: mpsc::Sender<Command>,
    snapshot: Arc<Mutex<ScoreSnapshot>>,
    spectrum: SpectrumTap,
}

impl Default for ScorePlayer {
    fn default() -> ScorePlayer {
        ScorePlayer::new()
    }
}

impl ScorePlayer {
    pub fn new() -> ScorePlayer {
        let (sender, receiver) = mpsc::channel::<Command>();
        let snapshot = Arc::new(Mutex::new(ScoreSnapshot::default()));
        let spectrum = SpectrumTap::new();
        let shared = snapshot.clone();
        let tap = spectrum.clone();
        std::thread::spawn(move || engine(receiver, shared, tap));
        ScorePlayer {
            commands: sender,
            snapshot,
            spectrum,
        }
    }

    pub fn snapshot(&self) -> ScoreSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn spectrum(&self) -> SpectrumSnapshot {
        self.spectrum.snapshot()
    }

    pub fn play(&self, block_key: u64, samples: Vec<f32>, sample_rate: u32, duration: f32) {
        self.play_from(block_key, samples, sample_rate, duration, 0.0);
    }

    /// Plays from `start` seconds (seek-while-stopped offset).
    pub fn play_from(
        &self,
        block_key: u64,
        samples: Vec<f32>,
        sample_rate: u32,
        duration: f32,
        start: f32,
    ) {
        let _ = self.commands.send(Command::Play {
            block_key,
            samples: Arc::new(samples),
            sample_rate,
            duration,
            start: start.clamp(0.0, duration.max(0.0)),
        });
    }

    pub fn pause(&self) {
        let _ = self.commands.send(Command::Pause);
    }

    pub fn resume(&self) {
        let _ = self.commands.send(Command::Resume);
    }

    pub fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }

    /// Seeks to `seconds` (clamped to the score length).
    pub fn seek(&self, seconds: f32) {
        let _ = self.commands.send(Command::Seek(seconds.max(0.0)));
    }
}

struct Engine {
    stream: Option<rodio::OutputStream>,
    sink: Option<rodio::Sink>,
    samples: Arc<Vec<f32>>,
    sample_rate: u32,
    duration: f32,
    /// Playhead position when `started` was stamped.
    base_position: f32,
    started: Option<Instant>,
    status: PlaybackStatus,
}

impl Engine {
    fn position(&self) -> f32 {
        match (self.status, self.started) {
            (PlaybackStatus::Playing, Some(started)) => {
                (self.base_position + started.elapsed().as_secs_f32()).min(self.duration)
            }
            _ => self.base_position.min(self.duration),
        }
    }

    fn start_sink(&mut self, from_seconds: f32, snapshot: &Arc<Mutex<ScoreSnapshot>>) -> bool {
        if self.stream.is_none() {
            match rodio::OutputStreamBuilder::open_default_stream() {
                Ok(stream) => self.stream = Some(stream),
                Err(error) => {
                    let mut held = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    held.status = PlaybackStatus::Stopped;
                    held.error = Some(error.to_string());
                    self.status = PlaybackStatus::Stopped;
                    return false;
                }
            }
        }
        let offset = ((from_seconds * self.sample_rate as f32) as usize).min(self.samples.len());
        let slice: Vec<f32> = self.samples[offset..].to_vec();
        let sink = rodio::Sink::connect_new(self.stream.as_ref().unwrap().mixer());
        sink.append(rodio::buffer::SamplesBuffer::new(
            1,
            self.sample_rate,
            slice,
        ));
        if self.status == PlaybackStatus::Paused {
            sink.pause();
        }
        if let Some(old) = self.sink.replace(sink) {
            old.stop();
        }
        self.base_position = from_seconds.min(self.duration);
        self.started = Some(Instant::now());
        true
    }
}

fn engine(
    receiver: mpsc::Receiver<Command>,
    snapshot: Arc<Mutex<ScoreSnapshot>>,
    spectrum: SpectrumTap,
) {
    let mut state = Engine {
        stream: None,
        sink: None,
        samples: Arc::new(Vec::new()),
        sample_rate: 22_050,
        duration: 0.0,
        base_position: 0.0,
        started: None,
        status: PlaybackStatus::Stopped,
    };
    loop {
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(Command::Play {
                block_key,
                samples,
                sample_rate,
                duration,
                start,
            }) => {
                state.samples = samples;
                state.sample_rate = sample_rate;
                state.duration = duration.max(0.0);
                state.status = PlaybackStatus::Playing;
                if state.start_sink(start, &snapshot) {
                    let mut held = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    held.status = PlaybackStatus::Playing;
                    held.block_key = block_key;
                    held.position = start;
                    held.duration = state.duration;
                    held.error = None;
                }
            }
            Ok(Command::Pause) => {
                if state.status == PlaybackStatus::Playing {
                    state.base_position = state.position();
                    state.status = PlaybackStatus::Paused;
                    if let Some(sink) = &state.sink {
                        sink.pause();
                    }
                }
            }
            Ok(Command::Resume) => {
                if state.status == PlaybackStatus::Paused {
                    state.status = PlaybackStatus::Playing;
                    state.started = Some(Instant::now());
                    if let Some(sink) = &state.sink {
                        sink.play();
                    }
                }
            }
            Ok(Command::Stop) => {
                if let Some(sink) = state.sink.take() {
                    sink.stop();
                }
                state.status = PlaybackStatus::Stopped;
                state.base_position = 0.0;
                state.started = None;
                spectrum.clear();
                let mut held = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                held.status = PlaybackStatus::Stopped;
                held.block_key = 0;
                held.position = 0.0;
            }
            Ok(Command::Seek(seconds)) => {
                if state.status != PlaybackStatus::Stopped && state.duration > 0.0 {
                    let target = seconds.min(state.duration);
                    state.start_sink(target, &snapshot);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // Publish position + spectrum; notice natural end.
        if state.status == PlaybackStatus::Playing {
            let position = state.position();
            let ended = position >= state.duration - 0.02
                && state.sink.as_ref().is_some_and(|sink| sink.empty());
            if ended {
                state.status = PlaybackStatus::Stopped;
                state.base_position = state.duration;
                state.started = None;
                spectrum.clear();
                let mut held = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                held.status = PlaybackStatus::Stopped;
                held.position = state.duration;
                held.finished_generation += 1;
                continue;
            }
            let at = (position * state.sample_rate as f32) as usize;
            let window_end = (at + 2048).min(state.samples.len());
            if at < window_end {
                spectrum.publish_window(&state.samples[at..window_end], state.sample_rate);
            }
        }
        if state.status != PlaybackStatus::Stopped {
            let mut held = snapshot.lock().unwrap_or_else(|e| e.into_inner());
            held.status = state.status;
            held.position = state.position();
            held.duration = state.duration;
        }
    }
}

/// Bands helper for the UI when no player is active.
pub fn silent_bands() -> Vec<f32> {
    vec![0.0; SPECTRUM_BANDS]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_reports_state_without_a_device() {
        // Headless CI may have no output device: play must land
        // in either Playing or Stopped-with-error, never panic,
        // and stop must always reset.
        let player = ScorePlayer::new();
        player.play(7, vec![0.1; 22_050], 22_050, 1.0);
        std::thread::sleep(Duration::from_millis(150));
        let snapshot = player.snapshot();
        assert!(
            snapshot.status == PlaybackStatus::Playing || snapshot.error.is_some(),
            "{snapshot:?}"
        );
        player.pause();
        player.seek(0.5);
        player.stop();
        std::thread::sleep(Duration::from_millis(120));
        let snapshot = player.snapshot();
        assert_eq!(snapshot.status, PlaybackStatus::Stopped);
        assert_eq!(snapshot.block_key, 0);
    }
}
