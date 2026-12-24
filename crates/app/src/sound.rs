//! Plays the game's own sound effects.

use std::{path::Path, sync::OnceLock};

use hub_core::{Result, sound};

use crate::Sound;

const CUES: [(Sound, &str); 7] = [
    (Sound::Click, "smallSelect"),
    (Sound::Toggle, "drumkit6"),
    (Sound::Open, "bigSelect"),
    (Sound::Close, "bigDeSelect"),
    (Sound::Done, "questcomplete"),
    (Sound::Removed, "shwip"),
    (Sound::Error, "cancel"),
];

/// WAV files. Never freed, because Windows still reads them after `play` returns.
static WAVES: OnceLock<Vec<(Sound, Vec<u8>)>> = OnceLock::new();

/// Reads the sounds once; call it off the UI thread. The app stays silent when it cannot.
pub fn load(game_dir: &Path) {
    if WAVES.get().is_some() {
        return;
    }
    let waves: Result<Vec<_>> = CUES.iter().map(|(sound, cue)| Ok((*sound, sound::read(game_dir, cue)?))).collect();
    if let Ok(waves) = waves {
        let _ = WAVES.set(waves);
    }
}

/// Cuts off the sound before it.
#[cfg(windows)]
pub fn play(sound: Sound) {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundW(sound: *const u8, module: *mut std::ffi::c_void, flags: u32) -> i32;
    }
    const SND_ASYNC: u32 = 0x1;
    const SND_NODEFAULT: u32 = 0x2;
    const SND_MEMORY: u32 = 0x4;
    if let Some((_, wave)) = WAVES.get().and_then(|waves| waves.iter().find(|(s, _)| *s == sound)) {
        // SAFETY: `wave` is a whole WAV file that lives as long as the process.
        unsafe { PlaySoundW(wave.as_ptr(), std::ptr::null_mut(), SND_ASYNC | SND_NODEFAULT | SND_MEMORY) };
    }
}

#[cfg(not(windows))]
pub fn play(_: Sound) {}
