//! The app's own sound effects, made of short notes.

use std::sync::LazyLock;

use crate::Sound;

const RATE: u32 = 22_050;

/// Samples until a note reaches its volume. Without it the speaker pops.
const FADE_IN: f32 = 40.;

/// A tone that glides between two pitches, in Hz, and dies away.
struct Note {
    from: f32,
    to: f32,
    ms: u32,
    volume: f32,
}

const fn note(from: f32, to: f32, ms: u32, volume: f32) -> Note {
    Note { from, to, ms, volume }
}

const CUES: [(Sound, &[Note]); 7] = [
    (Sound::Click, &[note(880., 660., 45, 0.3)]),
    (Sound::Toggle, &[note(523., 523., 35, 0.3), note(784., 784., 60, 0.3)]),
    (Sound::Open, &[note(392., 392., 45, 0.3), note(523., 523., 45, 0.3), note(659., 659., 110, 0.3)]),
    (Sound::Close, &[note(659., 659., 45, 0.3), note(523., 523., 45, 0.3), note(392., 392., 110, 0.3)]),
    (
        Sound::Done,
        &[note(523., 523., 80, 0.3), note(659., 659., 80, 0.3), note(784., 784., 80, 0.3), note(1047., 1047., 320, 0.3)],
    ),
    (Sound::Removed, &[note(587., 165., 180, 0.35)]),
    (Sound::Error, &[note(233., 220., 120, 0.4), note(175., 165., 240, 0.4)]),
];

/// WAV files. Never freed, because Windows still reads them after `play` returns.
static WAVES: LazyLock<Vec<(Sound, Vec<u8>)>> =
    LazyLock::new(|| CUES.iter().map(|(sound, notes)| (*sound, wave(notes))).collect());

/// The notes one after the other, as a 16-bit mono WAV file.
fn wave(notes: &[Note]) -> Vec<u8> {
    let mut samples = Vec::<u8>::new();
    for &Note { from, to, ms, volume } in notes {
        let count = RATE * ms / 1000;
        let mut phase = 0f32;
        for i in 0..count {
            let done = i as f32 / count as f32;
            phase = (phase + (from + (to - from) * done) / RATE as f32).fract();
            let triangle = 1. - 4. * (phase - 0.5).abs();
            let envelope = (i as f32 / FADE_IN).min(1.) * (1. - done).powi(2);
            samples.extend(((triangle * envelope * volume * i16::MAX as f32) as i16).to_le_bytes());
        }
    }
    let size = samples.len() as u32;
    let mut wav = Vec::<u8>::with_capacity(44 + samples.len());
    wav.extend(b"RIFF");
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    // PCM, one channel.
    wav.extend([1u16, 1].iter().flat_map(|v| v.to_le_bytes()));
    // Samples and bytes per second.
    wav.extend([RATE, 2 * RATE].iter().flat_map(|v| v.to_le_bytes()));
    // Bytes and bits per sample.
    wav.extend([2u16, 16].iter().flat_map(|v| v.to_le_bytes()));
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.extend(samples);
    wav
}

/// Cuts off the sound before it.
pub fn play(sound: Sound) {
    let wave = WAVES.iter().find(|(s, _)| *s == sound).map(|(_, wave)| wave);
    #[cfg(windows)]
    if let Some(wave) = wave {
        #[link(name = "winmm")]
        unsafe extern "system" {
            fn PlaySoundW(sound: *const u8, module: *mut std::ffi::c_void, flags: u32) -> i32;
        }
        const SND_ASYNC: u32 = 0x1;
        const SND_NODEFAULT: u32 = 0x2;
        const SND_MEMORY: u32 = 0x4;
        // SAFETY: `wave` is a whole WAV file that lives as long as the process.
        unsafe { PlaySoundW(wave.as_ptr(), std::ptr::null_mut(), SND_ASYNC | SND_NODEFAULT | SND_MEMORY) };
    }
    #[cfg(not(windows))]
    let _ = wave;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cue_is_a_whole_wav_file_that_starts_and_ends_quiet() {
        for (sound, wav) in WAVES.iter() {
            let size = |at: usize| u32::from_le_bytes(wav[at..at + 4].try_into().unwrap()) as usize;
            assert_eq!((size(4), size(40)), (wav.len() - 8, wav.len() - 44), "{sound:?}");
            let level = |at: usize| i16::from_le_bytes([wav[at], wav[at + 1]]).unsigned_abs();
            assert!(level(44) < 300 && level(wav.len() - 2) < 300, "{sound:?} pops");
        }
    }
}
