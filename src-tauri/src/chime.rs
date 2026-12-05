//! The achievement chimes: short bell tones made here, in code, when first needed (no
//! sound files ship with the app), and played through Windows' own `PlaySound`, so
//! they sound even while the web view is hidden or has never been clicked.

use std::sync::OnceLock;

use crate::app::achievements::Chime;

const RATE: u32 = 44_100;
/// The loudest sample, as a share of full scale (about -8 dBFS): noticeable over a
/// game without being a jolt.
const PEAK: f32 = 0.4;

/// One struck note: when it starts (seconds), its pitch (Hz) and how loud it is.
struct Note(f32, f32, f32);

/// A warm bell: the note, a soft octave below for body, and a few overtones that die
/// away faster than the note itself.
fn bell(t: f32, freq: f32) -> f32 {
    const PARTIALS: [(f32, f32, f32); 5] = [
        // (multiple of the pitch, level, how fast it fades)
        (0.5, 0.22, 3.4),
        (1.0, 1.0, 2.6),
        (2.0, 0.32, 4.4),
        (3.01, 0.12, 6.5),
        (4.17, 0.05, 9.0),
    ];
    let attack = (t / 0.006).min(1.0);
    PARTIALS.iter().map(|(mul, level, fade)| level * (-t * fade).exp() * (std::f32::consts::TAU * freq * mul * t).sin()).sum::<f32>() * attack
}

/// A whole chime as a 16-bit mono WAV file in memory.
fn render(notes: &[Note], seconds: f32) -> Vec<u8> {
    let count = (seconds * RATE as f32) as usize;
    let mut samples = vec![0f32; count];
    for Note(start, freq, gain) in notes {
        let first = (start * RATE as f32) as usize;
        for (i, sample) in samples.iter_mut().enumerate().skip(first) {
            *sample += gain * bell((i - first) as f32 / RATE as f32, *freq);
        }
    }
    let loudest = samples.iter().fold(0f32, |m, s| m.max(s.abs())).max(f32::EPSILON);
    let fade = (0.08 * RATE as f32) as usize;
    let mut pcm = Vec::with_capacity(count * 2);
    for (i, s) in samples.iter().enumerate() {
        // The last moment fades to silence, so the end never clicks.
        let tail = ((count - i) as f32 / fade as f32).min(1.0);
        let v = (s / loudest * PEAK * tail).clamp(-1.0, 1.0);
        pcm.extend_from_slice(&((v * i16::MAX as f32) as i16).to_le_bytes());
    }
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

fn wav(chime: Chime) -> &'static [u8] {
    static UNLOCK: OnceLock<Vec<u8>> = OnceLock::new();
    static RARE: OnceLock<Vec<u8>> = OnceLock::new();
    static COMPLETE: OnceLock<Vec<u8>> = OnceLock::new();
    // G5 then D6: a rising fifth. The rare one climbs on to G6; finishing a game is
    // a full rising C major arpeggio that rings out.
    match chime {
        Chime::Unlock => UNLOCK.get_or_init(|| render(&[Note(0.0, 783.99, 0.8), Note(0.085, 1174.66, 1.0)], 1.3)),
        Chime::Rare => RARE.get_or_init(|| render(&[Note(0.0, 783.99, 0.75), Note(0.085, 1174.66, 0.9), Note(0.17, 1567.98, 1.0)], 1.6)),
        Chime::Complete => COMPLETE.get_or_init(|| {
            render(&[Note(0.0, 523.25, 0.7), Note(0.11, 659.25, 0.75), Note(0.22, 783.99, 0.8), Note(0.33, 1046.5, 0.9), Note(0.48, 1318.51, 1.0), Note(0.48, 1046.5, 0.5)], 2.4)
        }),
    }
}

/// Play a chime and return at once. A chime already playing is cut short by it.
pub fn play(chime: Chime) {
    let sound = wav(chime);
    std::thread::spawn(move || {
        use windows::core::PCWSTR;
        use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
        // SAFETY: with SND_MEMORY the "name" is a pointer to a whole WAV file in memory.
        // It is a `'static` buffer, so it outlives the asynchronous playback.
        unsafe {
            let _ = PlaySoundW(PCWSTR(sound.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chimes_are_valid_wav_files_at_a_sensible_level() {
        for chime in [Chime::Unlock, Chime::Rare, Chime::Complete] {
            let wav = wav(chime);
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(&wav[8..16], b"WAVEfmt ");
            let data = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
            assert_eq!(wav.len(), 44 + data);
            let samples: Vec<i16> = wav[44..].as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c)).collect();
            let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap() as f32 / i16::MAX as f32;
            assert!((PEAK - 0.01..=PEAK + 0.01).contains(&peak), "peak {peak}");
            assert!(samples.last().unwrap().unsigned_abs() < 50, "ends in silence");
            let seconds = samples.len() as f32 / RATE as f32;
            assert!((1.0..=2.5).contains(&seconds), "{seconds}s");
        }
    }
}
