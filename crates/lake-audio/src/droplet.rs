//! Droplet clips: the device stores one 16 kHz mono Opus packet per
//! microphone every 20 ms (no container). This decodes both microphones and
//! writes them as one two-channel FLAC (left = MIC1 top, right = MIC2 bottom),
//! the same file the Stage 0 bridge made with ffmpeg.
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};

pub const RATE: u32 = 16_000;
/// Every clip starts mid-stream: a fresh decoder needs ~80 ms to converge
/// (droplet_sync.py PRESKIP_HEAD), so that much is dropped from the head.
pub const SKIP_SAMPLES: usize = 1_280;
/// The microphones are recorded low; droplet_sync.py writes +18 dB into the
/// OpusHead output gain, applied here instead.
pub const GAIN_DB: f32 = 18.0;

/// One microphone's packets to 16 kHz PCM, gain applied, head skipped.
pub fn decode_packets(packets: &[Vec<u8>]) -> Result<Vec<i16>> {
    let mut dec =
        opus::Decoder::new(RATE, opus::Channels::Mono).map_err(|e| anyhow!("libopus: {e}"))?;
    let gain = 10f32.powf(GAIN_DB / 20.0);
    let mut out = Vec::with_capacity(packets.len() * 320);
    let mut buf = vec![0f32; 5760];
    for p in packets {
        let n = match dec.decode_float(p, &mut buf, false) {
            Ok(n) => n,
            // a damaged packet: conceal it so the two channels stay aligned
            Err(_) => dec.decode_float(&[], &mut buf, false).unwrap_or(320),
        };
        out.extend(
            buf[..n]
                .iter()
                .map(|v| (v * gain * 32767.0).clamp(-32768.0, 32767.0) as i16),
        );
    }
    out.drain(..SKIP_SAMPLES.min(out.len()));
    Ok(out)
}

/// Writes interleaved 16-bit FLAC; channels must be the same length.
pub fn write_flac(path: &Path, rate: u32, channels: &[Vec<i16>]) -> Result<()> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    let n = channels.first().map(|c| c.len()).unwrap_or(0);
    if channels.iter().any(|c| c.len() != n) {
        bail!("channels differ in length");
    }
    let mut inter = Vec::with_capacity(n * channels.len());
    for i in 0..n {
        for c in channels {
            inter.push(c[i] as i32);
        }
    }
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|e| anyhow!("flac config: {e:?}"))?;
    let src = flacenc::source::MemSource::from_samples(&inter, channels.len(), 16, rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, src, config.block_size)
        .map_err(|e| anyhow!("flac encode: {e:?}"))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| anyhow!("flac write: {e:?}"))?;
    let mut bytes = sink.as_slice().to_vec();
    // flacenc records the short last block as STREAMINFO's minimum block size;
    // the spec leaves the last block out, and Symphonia then finds no frame.
    if bytes.len() > 12 && &bytes[..4] == b"fLaC" {
        bytes.copy_within(10..12, 8);
    }
    let frames: Vec<usize> = (0..stream.frame_count())
        .filter_map(|i| stream.frame(i))
        .map(|f| f.count_bits() / 8)
        .collect();
    let bytes = with_seek_table(
        bytes,
        &frames,
        config.block_size as u64,
        n as u64,
        rate as u64,
    )?;
    let tmp = path.with_extension("flac.tmp");
    std::fs::write(&tmp, &bytes).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Adds a SEEKTABLE (a point about every second) after the last metadata
/// block. Without one, macOS's player (WebKit/AVFoundation) guesses where a
/// time is from the average bitrate, lands up to a second or so off, and the
/// transcript's word highlight then runs ahead of or behind what is heard.
/// `frames` are the byte sizes of the audio frames, each `block` samples
/// (the last one shorter) of `samples` in all.
fn with_seek_table(
    bytes: Vec<u8>,
    frames: &[usize],
    block: u64,
    samples: u64,
    rate: u64,
) -> Result<Vec<u8>> {
    if bytes.len() < 8 || &bytes[..4] != b"fLaC" {
        bail!("not a FLAC stream");
    }
    // walk the metadata blocks to the last one
    let mut pos = 4;
    let last = loop {
        let hdr = bytes.get(pos..pos + 4).context("truncated FLAC metadata")?;
        let len = u32::from_be_bytes([0, hdr[1], hdr[2], hdr[3]]) as usize;
        if hdr[0] & 0x80 != 0 {
            break pos;
        }
        pos += 4 + len;
    };
    let len = u32::from_be_bytes([0, bytes[last + 1], bytes[last + 2], bytes[last + 3]]) as usize;
    let audio_start = last + 4 + len;
    if audio_start + frames.iter().sum::<usize>() != bytes.len() {
        bail!("FLAC frame sizes do not add up");
    }
    let every = (rate / block.max(1)).max(1) as usize;
    let mut points = Vec::new();
    let mut offset = 0u64;
    for (i, size) in frames.iter().enumerate() {
        if i % every == 0 {
            let first = i as u64 * block;
            points.push((first, offset, block.min(samples - first) as u16));
        }
        offset += *size as u64;
    }
    let mut out = Vec::with_capacity(bytes.len() + 4 + points.len() * 18);
    out.extend_from_slice(&bytes[..audio_start]);
    out[last] &= 0x7F;
    let body = points.len() * 18;
    out.push(0x80 | 3);
    out.extend_from_slice(&(body as u32).to_be_bytes()[1..]);
    for (sample, off, n) in points {
        out.extend_from_slice(&sample.to_be_bytes());
        out.extend_from_slice(&off.to_be_bytes());
        out.extend_from_slice(&n.to_be_bytes());
    }
    out.extend_from_slice(&bytes[audio_start..]);
    Ok(out)
}

/// Whether a FLAC file's metadata holds a SEEKTABLE.
fn has_seek_table(bytes: &[u8]) -> bool {
    let mut pos = 4;
    while let Some(hdr) = bytes.get(pos..pos + 4) {
        if hdr[0] & 0x7F == 3 {
            return true;
        }
        if hdr[0] & 0x80 != 0 {
            break;
        }
        pos += 4 + u32::from_be_bytes([0, hdr[1], hdr[2], hdr[3]]) as usize;
    }
    false
}

/// Rewrites a 16-bit FLAC that has no seek table (clips synced before Lake
/// added one) with one, sample for sample. Returns whether it changed.
pub fn add_seek_table(path: &Path) -> Result<bool> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    if bytes.len() < 4 || &bytes[..4] != b"fLaC" || has_seek_table(&bytes) {
        return Ok(false);
    }
    // STREAMINFO bits per sample: 5 bits spanning bytes 20-21 (after the
    // 4-byte marker and 4-byte block header), stored minus one
    let bps = bytes
        .get(20..22)
        .map(|b| (((b[0] & 1) << 4) | (b[1] >> 4)) + 1)
        .unwrap_or(0);
    if bps != 16 {
        return Ok(false);
    }
    let a = crate::decode::decode_file(path)?;
    let pcm: Vec<Vec<i16>> = a
        .channels
        .iter()
        .map(|c| {
            c.iter()
                .map(|v| (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16)
                .collect()
        })
        .collect();
    write_flac(path, a.sample_rate, &pcm)?;
    Ok(true)
}

/// Both microphones to `path` (stereo FLAC). Returns the frames written,
/// after reading the file back and checking it decodes to that many.
pub fn write_clip(path: &Path, left: &[Vec<u8>], right: &[Vec<u8>]) -> Result<usize> {
    let l = decode_packets(left)?;
    let r = decode_packets(right)?;
    let n = l.len().min(r.len());
    write_flac(path, RATE, &[l[..n].to_vec(), r[..n].to_vec()])?;
    let back = crate::decode::decode_file(path).context("read back the written clip")?;
    if back.channels.len() != 2 || back.frames() != n || back.sample_rate != RATE {
        bail!(
            "{}: read back {} ch x {} frames at {} Hz, wrote 2 x {} at {}",
            path.display(),
            back.channels.len(),
            back.frames(),
            back.sample_rate,
            n,
            RATE
        );
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_round_trip_to_stereo_flac() {
        // 1 s of a 440 Hz tone, encoded the way the Droplet does (16 kHz mono, 20 ms)
        let mut enc =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let mut pk = Vec::new();
        for f in 0..250 {
            let pcm: Vec<i16> = (0..320)
                .map(|i| {
                    ((((f * 320 + i) as f32) * 440.0 * std::f32::consts::TAU / RATE as f32).sin()
                        * 2000.0) as i16
                })
                .collect();
            pk.push(enc.encode_vec(&pcm, 400).unwrap());
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.flac");
        let n = write_clip(&path, &pk, &pk).unwrap();
        assert_eq!(n, 250 * 320 - SKIP_SAMPLES);
        let a = crate::decode::decode_file(&path).unwrap();
        let rms = (a.channels[0].iter().map(|v| v * v).sum::<f32>() / a.frames() as f32).sqrt();
        // 2000/32767 peak -> rms 0.043, +18 dB -> ~0.34
        assert!(rms > 0.2 && rms < 0.5, "rms {rms}");
    }

    #[test]
    fn seek_table_is_added_once_and_keeps_every_sample() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.flac");
        let n = 16_000 * 5 + 123;
        let l: Vec<i16> = (0..n).map(|i| ((i * 37) % 20000) as i16 - 10000).collect();
        let r: Vec<i16> = l.iter().map(|v| v / 2).collect();
        write_flac(&path, RATE, &[l.clone(), r.clone()]).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(has_seek_table(&bytes));
        assert!(!add_seek_table(&path).unwrap());
        // strip it the hard way: an old-style file has STREAMINFO only
        let si_len = 4 + 34;
        let st_len = 4 + u32::from_be_bytes([
            0,
            bytes[4 + si_len + 1],
            bytes[4 + si_len + 2],
            bytes[4 + si_len + 3],
        ]) as usize;
        let mut old = bytes[..4 + si_len].to_vec();
        old[4] |= 0x80;
        old.extend_from_slice(&bytes[4 + si_len + st_len..]);
        std::fs::write(&path, &old).unwrap();
        assert!(!has_seek_table(&old));
        assert!(add_seek_table(&path).unwrap());
        let back = crate::decode::decode_file(&path).unwrap();
        let back_l: Vec<i16> = back.channels[0]
            .iter()
            .map(|v| (v * 32768.0).round() as i16)
            .collect();
        assert_eq!(back_l, l);
        assert!(has_seek_table(&std::fs::read(&path).unwrap()));
    }
}
