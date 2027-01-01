//! UI audio playback. The guide manual's page turn is a real
//! recording (CC0, see `docs/audio-licenses.md`), not synthesized
//! noise. The sample ships as base64 text
//! (`assets/page-turn.b64`, a mono 22.05 kHz 16-bit WAV of one page
//! turn) because the repo sync path only carries UTF-8 text; it is
//! decoded at runtime and handed to rodio's WAV decoder. Ambient
//! sound (`ambient` module) shares this layer: synthesized loops
//! and typing clicks, silent when no output device is available.

pub mod ambient;
pub mod music;
pub mod score_player;
pub mod spectrum;

use std::io::Cursor;
use std::sync::OnceLock;

use rodio::Source as _;

/// Base64 (standard alphabet, 76-column lines) of the page-turn WAV.
/// Source recording and licence: `docs/audio-licenses.md`.
const PAGE_TURN_B64: &str = include_str!("../assets/page-turn.b64");

/// Decodes standard base64, ignoring whitespace. Hand-written to
/// avoid a dependency for one small embedded asset; returns `None`
/// on any invalid character or malformed padding.
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some((byte - b'A') as u32),
            b'a'..=b'z' => Some((byte - b'a') as u32 + 26),
            b'0'..=b'9' => Some((byte - b'0') as u32 + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut chunk = [0u32; 4];
    let mut filled = 0usize;
    let mut padding = 0usize;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            padding += 1;
            chunk[filled] = 0;
            filled += 1;
        } else {
            if padding > 0 {
                return None;
            }
            chunk[filled] = value(byte)?;
            filled += 1;
        }
        if filled == 4 {
            let bits = (chunk[0] << 18) | (chunk[1] << 12) | (chunk[2] << 6) | chunk[3];
            out.push((bits >> 16) as u8);
            if padding < 2 {
                out.push((bits >> 8) as u8);
            }
            if padding < 1 {
                out.push(bits as u8);
            }
            filled = 0;
            if padding > 0 {
                // Padding only ends the input; anything after it is
                // caught by the `padding > 0` check above, except
                // further '=' which would overrun the chunk.
                if padding > 2 {
                    return None;
                }
            }
        }
    }
    if filled != 0 {
        return None;
    }
    Some(out)
}

/// The decoded page-turn WAV bytes, decoded once and cached.
pub fn page_turn_wav() -> Option<&'static [u8]> {
    static WAV: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    WAV.get_or_init(|| decode_base64(PAGE_TURN_B64)).as_deref()
}

/// Playback speed for one turn, derived from `seed`: consecutive
/// turns of the same recording vary slightly (0.96–1.04×) so they
/// do not sound mechanically identical.
fn turn_speed(seed: u64) -> f32 {
    0.96 + (seed % 9) as f32 * 0.01
}

/// Plays the real page-turn recording on the default output device,
/// on a detached thread. Any failure (no device, device busy,
/// undecodable asset) is silent: UI sound must never break the
/// editor. `seed` should differ per turn (see [`turn_speed`]).
pub fn play_page_turn(seed: u64) {
    let Some(wav) = page_turn_wav() else {
        return;
    };
    let wav = wav.to_vec();
    std::thread::spawn(move || {
        let Ok(stream) = rodio::OutputStreamBuilder::open_default_stream() else {
            return;
        };
        let Ok(decoder) = rodio::Decoder::new_wav(Cursor::new(wav)) else {
            return;
        };
        let sink = rodio::Sink::connect_new(stream.mixer());
        sink.append(decoder.speed(turn_speed(seed)));
        sink.sleep_until_end();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_and_rejects_garbage() {
        assert_eq!(decode_base64("TWFu"), Some(b"Man".to_vec()));
        assert_eq!(decode_base64("TWE="), Some(b"Ma".to_vec()));
        assert_eq!(decode_base64("TQ=="), Some(b"M".to_vec()));
        assert_eq!(decode_base64("TW\nFu\r\n"), Some(b"Man".to_vec()));
        assert_eq!(decode_base64("TW!u"), None);
        assert_eq!(decode_base64("TWF"), None);
        assert_eq!(decode_base64("TQ==TQ=="), None);
    }

    #[test]
    fn embedded_sample_is_a_short_mono_wav() {
        let wav = page_turn_wav().expect("embedded base64 decodes");
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        let channels = u16::from_le_bytes([wav[22], wav[23]]);
        let sample_rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
        let bits = u16::from_le_bytes([wav[34], wav[35]]);
        assert_eq!(channels, 1);
        assert_eq!(sample_rate, 22_050);
        assert_eq!(bits, 16);
        // One page turn: well under a second, and audible.
        let pcm = &wav[44..];
        let seconds = pcm.len() as f32 / 2.0 / sample_rate as f32;
        assert!((0.2..0.8).contains(&seconds), "{seconds}s");
        let peak = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes(*s).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(peak > 8_000, "peak {peak} too quiet");
    }

    #[test]
    fn rodio_decodes_the_embedded_sample() {
        let wav = page_turn_wav().expect("embedded base64 decodes");
        let decoder =
            rodio::Decoder::new_wav(Cursor::new(wav.to_vec())).expect("rodio WAV decoder");
        assert_eq!(decoder.channels(), 1);
        assert_eq!(decoder.sample_rate(), 22_050);
        let samples: Vec<f32> = decoder.collect();
        assert!(samples.len() > 4_000, "{} samples", samples.len());
        assert!(samples.iter().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn turn_speed_varies_within_bounds() {
        for seed in 0..64u64 {
            let speed = turn_speed(seed);
            assert!((0.96..=1.04).contains(&speed), "{speed}");
        }
        assert_ne!(turn_speed(1), turn_speed(2));
    }
}
