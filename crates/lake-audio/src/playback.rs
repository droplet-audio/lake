//! The audio the player plays. A webview finds a time in a compressed file
//! by guessing from its bitrate. On macOS a 5-minute Droplet FLAC played
//! about 20 s behind the time the player reported, seek table or not, so the
//! transcript's highlight ran ahead of the sound: the clip opens on a quiet
//! room (small frames), and a guess from that opening lands 11 to 26 s early
//! in the louder second half. In uncompressed WAV every second is the same
//! number of bytes and there is nothing to guess, so the player gets a WAV
//! copy, kept outside the library.
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// Whether `source` needs a copy to be played in step with its transcript.
/// A WAV file is played as it is.
pub fn needs_copy(source: &Path) -> bool {
    !source
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
}

/// `audio` as a 16-bit PCM WAV file, same rate and channels, sample for
/// sample: what the player is given to play.
pub fn wav_bytes(audio: &crate::Audio) -> Result<Vec<u8>> {
    let channels = audio.channels.len();
    let frames = audio.frames();
    let data = frames as u64 * channels as u64 * 2;
    if channels == 0 || channels > u16::MAX as usize || data > (u32::MAX - 36) as u64 {
        bail!("the audio does not fit in a WAV file");
    }
    let align = channels as u16 * 2;
    let mut bytes = Vec::with_capacity(44 + data as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&(channels as u16).to_le_bytes());
    bytes.extend_from_slice(&audio.sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(audio.sample_rate * align as u32).to_le_bytes());
    bytes.extend_from_slice(&align.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data as u32).to_le_bytes());
    for i in 0..frames {
        for c in &audio.channels {
            let v = (c[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
    }
    Ok(bytes)
}

/// Writes `source` as 16-bit PCM WAV at `dest`, same rate and channels,
/// sample for sample. `source` is only read.
pub fn write_copy(source: &Path, dest: &Path) -> Result<()> {
    let bytes =
        wav_bytes(&crate::decode_file(source)?).with_context(|| format!("{}", source.display()))?;
    // written beside it, then renamed: the player never opens half a file
    let tmp = dest.with_extension("wav.tmp");
    std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(&bytes))
        .with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, dest).with_context(|| format!("rename to {}", dest.display()))?;
    Ok(())
}

/// The file to play for the memory `id` whose audio is `source`: `source`
/// itself when it is WAV, otherwise a copy in `cache`, made on first use and
/// again when `source` is newer. The other copies in `cache` are then trimmed,
/// least recently made first, until the folder holds at most `keep_bytes`.
pub fn playable(source: &Path, id: &str, cache: &Path, keep_bytes: u64) -> Result<PathBuf> {
    if !needs_copy(source) {
        return Ok(source.to_path_buf());
    }
    std::fs::create_dir_all(cache).with_context(|| format!("create {}", cache.display()))?;
    let dest = cache.join(format!("{id}.wav"));
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let fresh = match (modified(&dest), modified(source)) {
        (Some(copy), Some(src)) => copy >= src,
        _ => false,
    };
    if !fresh {
        write_copy(source, &dest)?;
        trim(cache, &dest, keep_bytes);
    }
    Ok(dest)
}

/// Deletes copies in `cache`, oldest first, until it holds at most
/// `keep_bytes`. `keep` stays whatever its size.
fn trim(cache: &Path, keep: &Path, keep_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    let mut copies: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "wav"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    copies.sort();
    let mut total: u64 = copies.iter().map(|c| c.1).sum();
    for (_, len, path) in copies {
        if total <= keep_bytes {
            break;
        }
        if path != keep && std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip like the one that showed the bug: near silence, then loud
    /// noise, so the FLAC's bytes per second differ several times over.
    fn uneven_clip(rate: u32, seconds: usize) -> Vec<i16> {
        let mut seed = 1u32;
        (0..rate as usize * seconds)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 16) as i16;
                if i < rate as usize * seconds / 2 {
                    noise / 2048
                } else {
                    noise / 2
                }
            })
            .collect()
    }

    #[test]
    fn every_moment_of_the_copy_is_at_a_fixed_byte() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.flac");
        let (rate, seconds) = (16_000u32, 20usize);
        let left = uneven_clip(rate, seconds);
        let right: Vec<i16> = left.iter().map(|v| v / 2).collect();
        crate::droplet::write_flac(&source, rate, &[left.clone(), right.clone()]).unwrap();

        // the FLAC itself is what a bitrate guess gets wrong: its second
        // half takes far more bytes than its first
        let flac = std::fs::metadata(&source).unwrap().len() as f64;
        let before = std::fs::read(&source).unwrap();

        let cache = dir.path().join("cache");
        let copy = playable(&source, "01ABC", &cache, u64::MAX).unwrap();
        assert_eq!(copy, cache.join("01ABC.wav"));
        let wav = std::fs::read(&copy).unwrap();
        assert!((wav.len() as f64) > flac, "the copy is not compressed");
        assert_eq!(wav.len(), 44 + left.len() * 4);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), rate);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 2);
        // any time t is at byte 44 + t * rate * 4, and holds the source's samples
        for frame in [0, 1, 7_999, 160_000, 250_123, left.len() - 1] {
            let at = 44 + frame * 4;
            let l = i16::from_le_bytes(wav[at..at + 2].try_into().unwrap());
            let r = i16::from_le_bytes(wav[at + 2..at + 4].try_into().unwrap());
            assert_eq!((l, r), (left[frame], right[frame]), "frame {frame}");
        }
        // the source is untouched
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    #[test]
    fn a_copy_is_made_once_and_wav_is_played_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.flac");
        crate::droplet::write_flac(&source, 16_000, &[uneven_clip(16_000, 1)]).unwrap();
        let cache = dir.path().join("cache");
        let copy = playable(&source, "a", &cache, u64::MAX).unwrap();
        let made = std::fs::metadata(&copy).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(playable(&source, "a", &cache, u64::MAX).unwrap(), copy);
        assert_eq!(std::fs::metadata(&copy).unwrap().modified().unwrap(), made);

        // a WAV source needs no copy, whatever the case of its extension
        let wav = dir.path().join("Take.WAV");
        std::fs::copy(&copy, &wav).unwrap();
        assert_eq!(playable(&wav, "b", &cache, u64::MAX).unwrap(), wav);
        assert!(!cache.join("b.wav").exists());
    }

    #[test]
    fn old_copies_make_room_for_the_one_being_played() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.flac");
        crate::droplet::write_flac(&source, 16_000, &[uneven_clip(16_000, 1)]).unwrap();
        let cache = dir.path().join("cache");
        let first = playable(&source, "first", &cache, u64::MAX).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        // room for one copy only: the older one goes, the new one stays
        let one = std::fs::metadata(&first).unwrap().len();
        let second = playable(&source, "second", &cache, one).unwrap();
        assert!(!first.exists());
        assert!(second.exists());
        // too small even for the copy in use: it still stays
        let third = playable(&source, "third", &cache, 1).unwrap();
        assert!(third.exists() && !second.exists());
    }
}
