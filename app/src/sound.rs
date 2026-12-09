//! Short procedurally generated move sounds.
//!
//! Each [`MoveSound`] is synthesized once into an in-memory PCM16 mono WAV and
//! played asynchronously. On Windows this uses `PlaySoundW(SND_MEMORY | SND_ASYNC)`
//! directly via FFI (no extra crate); on other platforms [`play`] is a no-op.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

static SOUND_ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(enabled: bool) {
    SOUND_ENABLED.store(enabled, Ordering::Relaxed);
}

#[allow(dead_code)]
pub fn is_enabled() -> bool {
    SOUND_ENABLED.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveSound {
    Move,
    Capture,
    Check,
    Illegal,
}

const SAMPLE_RATE: u32 = 22_050;
const WAV_HEADER_LEN: usize = 44;

/// Builds a canonical 44-byte-header PCM16 mono WAV around `samples`.
fn wav_from_samples(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(WAV_HEADER_LEN + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// One tone segment: `freq` Hz sine (plus optional noise) with exponential decay.
fn synth(duration_ms: u32, parts: &[(f32, f32)], noise: f32, decay: f32) -> Vec<i16> {
    let n = (SAMPLE_RATE * duration_ms / 1000) as usize;
    let mut seed: u32 = 0x1234_5678;
    (0..n)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let progress = i as f32 / n as f32;
            // Short linear attack (avoids a click), exponential decay.
            let attack = (i as f32 / 60.0).min(1.0);
            let env = attack * (-decay * progress).exp();
            let mut v = 0.0;
            for (freq, amp) in parts {
                v += amp * (2.0 * std::f32::consts::PI * freq * t).sin();
            }
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = (seed >> 16) as f32 / 32_768.0 - 1.0;
            v += noise * white;
            (v * env * 0.6 * f32::from(i16::MAX)) as i16
        })
        .collect()
}

fn build_wav(sound: MoveSound) -> Vec<u8> {
    let samples = match sound {
        // Soft wooden "tok".
        MoveSound::Move => synth(45, &[(420.0, 0.6), (840.0, 0.25)], 0.25, 7.0),
        // Heavier, noisier thud.
        MoveSound::Capture => synth(60, &[(260.0, 0.6), (520.0, 0.2)], 0.6, 6.0),
        // Bright two-tone alert.
        MoveSound::Check => {
            let mut a = synth(35, &[(880.0, 0.7)], 0.0, 4.0);
            a.extend(synth(55, &[(1175.0, 0.7)], 0.0, 5.0));
            a
        }
        // Low dull buzz.
        MoveSound::Illegal => synth(60, &[(150.0, 0.7), (155.0, 0.5)], 0.1, 3.0),
    };
    wav_from_samples(&samples)
}

fn wav_bytes(sound: MoveSound) -> &'static [u8] {
    static MOVE: OnceLock<Vec<u8>> = OnceLock::new();
    static CAPTURE: OnceLock<Vec<u8>> = OnceLock::new();
    static CHECK: OnceLock<Vec<u8>> = OnceLock::new();
    static ILLEGAL: OnceLock<Vec<u8>> = OnceLock::new();
    let cell = match sound {
        MoveSound::Move => &MOVE,
        MoveSound::Capture => &CAPTURE,
        MoveSound::Check => &CHECK,
        MoveSound::Illegal => &ILLEGAL,
    };
    cell.get_or_init(|| build_wav(sound)).as_slice()
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    pub const SND_ASYNC: u32 = 0x0001;
    pub const SND_NODEFAULT: u32 = 0x0002;
    pub const SND_MEMORY: u32 = 0x0004;

    #[link(name = "winmm")]
    extern "system" {
        pub fn PlaySoundW(psz_sound: *const c_void, hmod: *mut c_void, fdw_sound: u32) -> i32;
    }
}

/// Plays `sound` asynchronously; never blocks and never panics. Silent no-op on
/// non-Windows platforms or when disabled via Game Settings.
pub fn play(sound: MoveSound) {
    if !SOUND_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    #[cfg(windows)]
    {
        let bytes = wav_bytes(sound);
        // SAFETY: `bytes` points into a `static OnceLock<Vec<u8>>`, which is never
        // freed or mutated after initialization, so the buffer outlives the
        // asynchronous playback that `SND_MEMORY | SND_ASYNC` requires. The WAV is
        // a well-formed PCM16 file built by `wav_from_samples`; `hmod` may be null
        // with SND_MEMORY, and `PlaySoundW` only reads from the buffer.
        unsafe {
            win::PlaySoundW(
                bytes.as_ptr().cast(),
                std::ptr::null_mut(),
                win::SND_MEMORY | win::SND_ASYNC | win::SND_NODEFAULT,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = wav_bytes(sound);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [MoveSound; 4] = [
        MoveSound::Move,
        MoveSound::Capture,
        MoveSound::Check,
        MoveSound::Illegal,
    ];

    fn le32(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
    }

    #[test]
    fn wav_header_and_sizes_are_consistent() {
        for sound in ALL {
            let wav = wav_bytes(sound);
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[12..16], b"fmt ");
            assert_eq!(&wav[36..40], b"data");
            let data_len = le32(wav, 40) as usize;
            assert_eq!(wav.len(), WAV_HEADER_LEN + data_len);
            assert_eq!(le32(wav, 4) as usize, wav.len() - 8);
            assert_eq!(data_len % 2, 0);
            assert_eq!(le32(wav, 24), SAMPLE_RATE);
            assert_eq!(le32(wav, 28), SAMPLE_RATE * 2);
        }
    }

    #[test]
    fn durations_are_short_and_sounds_distinct() {
        let mut seen = Vec::new();
        for sound in ALL {
            let wav = wav_bytes(sound);
            let ms = (wav.len() - WAV_HEADER_LEN) / 2 * 1000 / SAMPLE_RATE as usize;
            assert!((30..=120).contains(&ms), "{sound:?} lasts {ms} ms");
            assert!(
                wav[WAV_HEADER_LEN..].iter().any(|b| *b != 0),
                "{sound:?} is silent"
            );
            assert!(
                !seen.contains(&wav.to_vec()),
                "{sound:?} duplicates another sound"
            );
            seen.push(wav.to_vec());
        }
    }

    #[test]
    fn wav_from_samples_math() {
        let wav = wav_from_samples(&[0, 1, -1]);
        assert_eq!(wav.len(), WAV_HEADER_LEN + 6);
        assert_eq!(le32(&wav, 40), 6);
        assert_eq!(le32(&wav, 4), 36 + 6);
    }
}
