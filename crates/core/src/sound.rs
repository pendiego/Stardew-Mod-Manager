//! Just enough XACT to read the game's sound effects.

use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use crate::{Error, Result};

/// Bounds the allocation for a corrupt bank. Most music is larger.
const MAX_SIZE: usize = 1 << 20;

const ADPCM: usize = 2;

/// The predictors every MS-ADPCM file declares.
const COEFFICIENTS: [i16; 14] = [256, 0, 512, -256, 0, 0, 192, 64, 240, 0, 460, -208, 392, -232];

fn bad(why: &str) -> Error {
    Error::new("bad_archive", format!("XACT: {why}"))
}

fn bytes(data: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    data.get(at..).and_then(|rest| rest.get(..len)).ok_or_else(|| bad("truncated"))
}

fn u8_at(data: &[u8], at: usize) -> Result<usize> {
    Ok(bytes(data, at, 1)?[0] as usize)
}

fn u16_at(data: &[u8], at: usize) -> Result<usize> {
    let b = bytes(data, at, 2)?;
    Ok(u16::from_le_bytes([b[0], b[1]]) as usize)
}

fn u32_at(data: &[u8], at: usize) -> Result<usize> {
    let b = bytes(data, at, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

/// The wave of `cue` as a WAV file, without the cue's volume, pitch and effects. Fails for cues with
/// events or variations.
pub fn read(game_dir: &Path, cue: &str) -> Result<Vec<u8>> {
    let dir = game_dir.join("Content").join("XACT");
    let (bank, track) = find(&fs::read(dir.join("Sound Bank.xsb"))?, cue)?;
    wave(&mut File::open(dir.join(format!("{bank}.xwb")))?, track)
}

fn find(bank: &[u8], cue: &str) -> Result<(String, usize)> {
    if bytes(bank, 0, 4)? != b"SDBK" || u16_at(bank, 6)? != 43 {
        return Err(bad("not a sound bank"));
    }
    let simple = u16_at(bank, 19)?;
    let names = bytes(bank, u32_at(bank, 42)?, u16_at(bank, 30)?)?;
    let index = names.split(|b| *b == 0).position(|name| name == cue.as_bytes());
    let index = index.ok_or_else(|| bad(&format!("no cue {cue}")))?;
    // The names of the simple cues come first.
    let entry = match index.checked_sub(simple) {
        None => u32_at(bank, 34)? + 5 * index,
        Some(complex) => {
            let entry = u32_at(bank, 38)? + 15 * complex;
            if u8_at(bank, entry)? & 4 == 0 {
                return Err(bad(&format!("{cue} has variations")));
            }
            entry
        }
    };
    let sound = u32_at(bank, entry + 1)?;
    if u8_at(bank, sound)? & 1 != 0 {
        return Err(bad(&format!("{cue} has events")));
    }
    let name = bytes(bank, u32_at(bank, 58)? + 64 * u8_at(bank, sound + 11)?, 64)?;
    let name = name.split(|b| *b == 0).next().unwrap_or_default();
    Ok((String::from_utf8_lossy(name).into_owned(), u16_at(bank, sound + 9)?))
}

fn wave(bank: &mut (impl Read + Seek), track: usize) -> Result<Vec<u8>> {
    let mut read = |at: usize, len: usize| -> Result<Vec<u8>> {
        let mut data = vec![0; len];
        bank.seek(SeekFrom::Start(at as u64))?;
        bank.read_exact(&mut data)?;
        Ok(data)
    };
    let header = read(0, 52)?;
    if !header.starts_with(b"WBND") {
        return Err(bad("not a wave bank"));
    }
    let entry = read(u32_at(&header, 20)? + 24 * track, 24)?;
    let (format, start, len) = (u32_at(&entry, 4)?, u32_at(&entry, 8)?, u32_at(&entry, 12)?);
    let channels = format >> 2 & 7;
    if format & 3 != ADPCM || channels == 0 || len > MAX_SIZE {
        return Err(bad("unsupported wave"));
    }
    let rate = format >> 5 & 0x3ffff;
    let block = (format >> 23 & 0xff) + 22;
    let samples = (block - 7) * 2 + 2;
    let data = read(u32_at(&header, 44)? + start, len)?;

    let mut wav = Vec::with_capacity(78 + len);
    let u16s = |wav: &mut Vec<u8>, values: &[usize]| values.iter().for_each(|v| wav.extend((*v as u16).to_le_bytes()));
    let u32s = |wav: &mut Vec<u8>, values: &[usize]| values.iter().for_each(|v| wav.extend((*v as u32).to_le_bytes()));
    wav.extend(b"RIFF");
    u32s(&mut wav, &[70 + len]);
    wav.extend(b"WAVEfmt ");
    u32s(&mut wav, &[50]);
    u16s(&mut wav, &[ADPCM, channels]);
    u32s(&mut wav, &[rate, rate * block * channels / samples]);
    // Block align, bits per sample, size of the extension, samples per block, number of predictors.
    u16s(&mut wav, &[block * channels, 4, 32, samples, COEFFICIENTS.len() / 2]);
    wav.extend(COEFFICIENTS.iter().flat_map(|c| c.to_le_bytes()));
    wav.extend(b"data");
    u32s(&mut wav, &[len]);
    wav.extend(data);
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn put(data: &mut Vec<u8>, at: usize, value: &[u8]) {
        data.resize(data.len().max(at + value.len()), 0);
        data[at..at + value.len()].copy_from_slice(value);
    }

    fn sound_bank() -> Vec<u8> {
        let mut b = Vec::new();
        put(&mut b, 0, b"SDBK");
        put(&mut b, 6, &[43]);
        put(&mut b, 19, &[1]);
        put(&mut b, 30, &[22]);
        for (at, offset) in [(34, 100u32), (38, 110), (42, 200), (58, 300)] {
            put(&mut b, at, &offset.to_le_bytes());
        }
        put(&mut b, 101, &150u32.to_le_bytes());
        put(&mut b, 110, &[4]);
        put(&mut b, 111, &170u32.to_le_bytes());
        put(&mut b, 125, &[0; 15]);
        put(&mut b, 159, &[7, 0, 1]);
        put(&mut b, 179, &[3, 0, 0]);
        put(&mut b, 200, b"simple\0complex\0varied\0");
        put(&mut b, 300, b"Wave Bank");
        put(&mut b, 364, b"Wave Bank(1.4)");
        put(&mut b, 427, &[0]);
        b
    }

    #[test]
    fn finds_the_wave_of_a_cue() {
        let bank = sound_bank();
        assert_eq!(find(&bank, "simple").unwrap(), ("Wave Bank(1.4)".to_owned(), 7));
        assert_eq!(find(&bank, "complex").unwrap(), ("Wave Bank".to_owned(), 3));
        assert!(find(&bank, "varied").is_err());
        assert!(find(&bank, "missing").is_err());
        assert!((0..bank.len()).all(|len| find(&bank[..len], "simple").is_err()));
    }

    const STEREO: u32 = 48 << 23 | 44100 << 5 | 2 << 2 | 2;

    /// Its only wave is number 7.
    fn wave_bank(format: u32, len: u32) -> Vec<u8> {
        let mut b = Vec::new();
        put(&mut b, 0, b"WBND");
        put(&mut b, 20, &52u32.to_le_bytes());
        put(&mut b, 44, &300u32.to_le_bytes());
        put(&mut b, 224, &format.to_le_bytes());
        put(&mut b, 228, &4u32.to_le_bytes());
        put(&mut b, 232, &len.to_le_bytes());
        put(&mut b, 304, b"abcd");
        b
    }

    #[test]
    fn reads_a_bank_with_a_dot_in_its_name() {
        let game = tempfile::tempdir().unwrap();
        let dir = game.path().join("Content/XACT");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Sound Bank.xsb"), sound_bank()).unwrap();
        fs::write(dir.join("Wave Bank(1.4).xwb"), wave_bank(STEREO, 4)).unwrap();
        assert!(read(game.path(), "simple").unwrap().ends_with(b"abcd"));
    }

    #[test]
    fn writes_a_wav_and_refuses_what_it_cannot_read() {
        let read = |format, len| wave(&mut Cursor::new(wave_bank(format, len)), 7);
        let wav = read(STEREO, 4).unwrap();
        assert_eq!(u32_at(&wav, 4).unwrap(), wav.len() - 8);
        assert_eq!((u16_at(&wav, 22).unwrap(), u32_at(&wav, 24).unwrap()), (2, 44100));
        assert_eq!((u16_at(&wav, 32).unwrap(), u16_at(&wav, 38).unwrap()), (140, 128));
        assert_eq!(wav[70..], *b"data\x04\0\0\0abcd");
        assert!(read(STEREO & !3, 4).is_err(), "PCM");
        assert!(read(STEREO, 5).is_err(), "truncated");
        assert!(read(STEREO, u32::MAX).is_err(), "too large");
    }
}
