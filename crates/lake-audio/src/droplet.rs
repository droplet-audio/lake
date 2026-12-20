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
    let tmp = path.with_extension("flac.tmp");
    std::fs::write(&tmp, &bytes).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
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
}
