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

/// The loudest a written sample gets, of full scale (-1 dBFS): room for the
/// player's resampler to overshoot without clipping.
pub const CEILING: f32 = 0.891;
/// How far ahead the limiter looks, samples (5 ms): the gain is already down
/// when a peak arrives, so nothing is clipped and no click is added.
const LOOKAHEAD: usize = 80;
/// The limiter lets go with this time constant, samples (80 ms).
const RELEASE: f32 = 1_280.0;
/// One Opus packet from the Droplet: 20 ms at 16 kHz.
const FRAME: usize = 320;

/// One microphone's packets to 16 kHz PCM as decoded (no gain), head skipped.
pub fn decode_packets(packets: &[Vec<u8>]) -> Result<Vec<f32>> {
    let mut dec =
        opus::Decoder::new(RATE, opus::Channels::Mono).map_err(|e| anyhow!("libopus: {e}"))?;
    let mut out = Vec::with_capacity(packets.len() * FRAME);
    let mut buf = vec![0f32; 5760];
    for p in packets {
        match dec.decode_float(p, &mut buf, false) {
            Ok(n) => out.extend_from_slice(&buf[..n]),
            // a damaged packet: conceal exactly its 20 ms, so the two
            // channels stay aligned (libopus conceals as much as the buffer
            // holds, so it gets a 20 ms buffer)
            Err(_) => match dec.decode_float(&[], &mut buf[..FRAME], false) {
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => out.extend(std::iter::repeat_n(0.0, FRAME)),
            },
        }
    }
    out.drain(..SKIP_SAMPLES.min(out.len()));
    Ok(out)
}

/// Applies `gain_db` to every channel and holds the result under [`CEILING`]
/// with a look-ahead limiter instead of clipping: a knock on the case or the
/// button's click, far louder than speech, comes out with its shape intact,
/// and speech below the ceiling is not touched at all (gain exactly
/// `gain_db`). One gain for all channels, so the level difference between the
/// microphones (what tells the wearer from others) is kept.
pub fn gain_limited(channels: &[Vec<f32>], gain_db: f32) -> Vec<Vec<i16>> {
    let n = channels.iter().map(|c| c.len()).min().unwrap_or(0);
    let gain = 10f32.powf(gain_db / 20.0);
    // the gain each sample needs on its own
    let need: Vec<f32> = (0..n)
        .map(|i| {
            let peak = channels.iter().fold(0f32, |m, c| m.max(c[i].abs())) * gain;
            if peak > CEILING {
                CEILING / peak
            } else {
                1.0
            }
        })
        .collect();
    // lowest need over the next LOOKAHEAD samples (sliding minimum)
    let mut ahead = vec![1f32; n];
    let mut dq: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    let mut j = 0;
    for (i, a) in ahead.iter_mut().enumerate() {
        while j < n && j < i + LOOKAHEAD {
            while dq.back().is_some_and(|&b| need[b] >= need[j]) {
                dq.pop_back();
            }
            dq.push_back(j);
            j += 1;
        }
        while dq.front().is_some_and(|&f| f < i) {
            dq.pop_front();
        }
        *a = dq.front().map_or(1.0, |&f| need[f]);
    }
    // down at once, back up slowly; then a moving average over the look-ahead
    // turns the step down into a ramp that ends before the peak. Every value
    // averaged for sample i is at most need[i], so the result never exceeds it.
    let k = 1.0 / RELEASE;
    let mut env = 1f32;
    for a in ahead.iter_mut() {
        env = a.min(env + (1.0 - env) * k);
        *a = env;
    }
    let mut out: Vec<Vec<i16>> = channels.iter().map(|_| Vec::with_capacity(n)).collect();
    let mut sum = 0f64;
    for i in 0..n {
        sum += ahead[i] as f64;
        if i >= LOOKAHEAD {
            sum -= ahead[i - LOOKAHEAD] as f64;
        }
        let g = if i + 1 >= LOOKAHEAD {
            (sum / LOOKAHEAD as f64) as f32
        } else {
            // the first samples have no history: the envelope itself
            ahead[..=i].iter().fold(1f32, |m, v| m.min(*v))
        };
        for (o, c) in out.iter_mut().zip(channels) {
            let v = c[i] * gain * g.min(need[i]);
            o.push((v * 32767.0).round().clamp(-32767.0, 32767.0) as i16);
        }
    }
    out
}

/// Flushes a directory, so a new or renamed file in it survives a power cut.
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    // Windows cannot open a directory this way; the rename is journalled there
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Writes interleaved 16-bit FLAC; channels must be the same length.
pub fn write_flac(path: &Path, rate: u32, channels: &[Vec<i16>]) -> Result<()> {
    let bytes = flac_bytes(rate, channels)?;
    // written beside it, flushed to the disk, then renamed: a crash or power
    // cut leaves the old file or the new one, never half of either
    let tmp = path.with_extension("flac.tmp");
    {
        use std::io::Write;
        let mut f =
            std::fs::File::create(&tmp).with_context(|| format!("write {}", tmp.display()))?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .with_context(|| format!("write {}", tmp.display()))?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    if let Some(dir) = path.parent() {
        sync_dir(dir).with_context(|| format!("flush {}", dir.display()))?;
    }
    Ok(())
}

/// A 16-bit FLAC file's bytes; channels must be the same length.
pub fn flac_bytes(rate: u32, channels: &[Vec<i16>]) -> Result<Vec<u8>> {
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
    with_seek_table(
        bytes,
        &frames,
        config.block_size as u64,
        n as u64,
        rate as u64,
    )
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
    // STREAMINFO total samples: 36 bits from the low half of byte 21
    let total = bytes.get(21..26).map(|b| {
        ((b[0] & 0x0F) as u64) << 32 | u32::from_be_bytes([b[1], b[2], b[3], b[4]]) as u64
    });
    let a = crate::decode::decode_file(path)?;
    // The file is about to be replaced by what was decoded. A damaged file
    // decodes short (bad frames are skipped): leave that one exactly as it is.
    if total != Some(a.frames() as u64) || a.frames() == 0 {
        bail!(
            "{}: decodes to {} of {} frames, left untouched",
            path.display(),
            a.frames(),
            total.unwrap_or(0)
        );
    }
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

/// Both microphones to `path` (stereo FLAC, +18 dB under a limiter). Returns
/// the frames written, after reading the file back from the disk and checking
/// that every sample of both channels is the one that was encoded.
pub fn write_clip(path: &Path, left: &[Vec<u8>], right: &[Vec<u8>]) -> Result<usize> {
    let pcm = clip_samples(left, right)?;
    write_flac(path, RATE, &pcm)?;
    let back = crate::decode::decode_file(path).context("read back the written clip")?;
    same_clip(path, &back, &pcm)?;
    Ok(pcm[0].len())
}

/// The two channels [`write_clip`] writes, for a caller that writes the
/// file its own way: [`flac_bytes`] at [`RATE`] makes the file of them, and
/// [`same_clip`] checks what was read back.
pub fn clip_samples(left: &[Vec<u8>], right: &[Vec<u8>]) -> Result<Vec<Vec<i16>>> {
    let l = decode_packets(left)?;
    let r = decode_packets(right)?;
    let n = l.len().min(r.len());
    Ok(gain_limited(&[l[..n].to_vec(), r[..n].to_vec()], GAIN_DB))
}

/// Checks that `back`, decoded from the clip written at `path`, holds every
/// sample of both channels of `pcm` and nothing else.
pub fn same_clip(path: &Path, back: &crate::Audio, pcm: &[Vec<i16>]) -> Result<()> {
    let n = pcm.first().map(|c| c.len()).unwrap_or(0);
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
    for (want, got) in pcm.iter().zip(&back.channels) {
        let same = want
            .iter()
            .zip(got)
            .all(|(w, g)| *w == (g * 32768.0).round() as i16);
        if !same {
            bail!(
                "{}: the samples read back differ from those written",
                path.display()
            );
        }
    }
    Ok(())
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
        assert!(!path.with_extension("flac.tmp").exists());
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

    fn tone(n: usize, hz: f32, amp: f32) -> Vec<f32> {
        (0..n)
            .map(|i| (i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin() * amp)
            .collect()
    }

    #[test]
    fn quiet_audio_gets_the_plain_gain() {
        // peak 0.05 -> 0.397 after +18 dB: under the ceiling, so untouched
        let x = tone(16_000, 300.0, 0.05);
        let out = gain_limited(std::slice::from_ref(&x), GAIN_DB);
        let g = 10f32.powf(GAIN_DB / 20.0);
        for (o, v) in out[0].iter().zip(&x) {
            assert_eq!(*o, (v * g * 32767.0).round() as i16);
        }
    }

    #[test]
    fn a_knock_is_limited_not_clipped() {
        // speech-level tone with a 3 ms knock at full scale in the middle:
        // +18 dB would put the knock 18 dB over full scale
        let mut l = tone(32_000, 300.0, 0.04);
        for (i, v) in l.iter_mut().enumerate().skip(16_000).take(48) {
            *v = if i % 2 == 0 { 1.0 } else { -1.0 } * (1.0 - (i - 16_000) as f32 / 48.0);
        }
        let r: Vec<f32> = l.iter().map(|v| v * 0.5).collect();
        let out = gain_limited(&[l.clone(), r.clone()], GAIN_DB);
        let ceil = (CEILING * 32767.0).round() as i16;
        let peak = out[0].iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!(peak <= ceil as u16, "peak {peak}");
        // no run of samples stuck at one value: the knock keeps its shape
        let stuck = out[0]
            .windows(3)
            .filter(|w| w[0] == w[1] && w[1] == w[2])
            .count();
        assert_eq!(stuck, 0);
        // the knock's own samples keep their ratio to each other (same gain
        // within 1 %), where a clamp flattens them
        let g = |i: usize| out[0][i] as f32 / (l[i] * 32767.0);
        assert!((g(16_000) / g(16_002) - 1.0).abs() < 0.02);
        // the two microphones keep their level difference through the knock
        for i in (15_900..16_100).step_by(7) {
            if out[0][i].abs() > 200 {
                let ratio = out[1][i] as f32 / out[0][i] as f32;
                assert!((ratio - 0.5).abs() < 0.02, "ratio {ratio} at {i}");
            }
        }
        // half a second later the gain is back: plain +18 dB
        let full = 10f32.powf(GAIN_DB / 20.0);
        assert!((g(16_000 + 8_000 + 13) / full - 1.0).abs() < 0.01);
        // and it was already down before the knock arrived (no step at it)
        assert!(g(15_999 - 12) < full * 0.5);
    }

    #[test]
    fn limiter_never_exceeds_the_ceiling_on_noise() {
        // xorshift noise at full scale, bursts and silences
        let mut s = 0x2545_F491u32;
        let x: Vec<f32> = (0..48_000)
            .map(|i| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let v = (s as f32 / u32::MAX as f32) * 2.0 - 1.0;
                if (i / 2_000) % 3 == 0 {
                    v
                } else {
                    v * 0.01
                }
            })
            .collect();
        let out = gain_limited(&[x], GAIN_DB);
        let ceil = (CEILING * 32767.0).round() as u16;
        assert!(out[0].iter().all(|v| v.unsigned_abs() <= ceil));
    }

    #[test]
    fn a_damaged_packet_costs_exactly_its_20_ms() {
        let mut enc =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let pcm: Vec<i16> = tone(320, 440.0, 0.1)
            .iter()
            .map(|v| (v * 32767.0) as i16)
            .collect();
        let mut pk: Vec<Vec<u8>> = (0..50)
            .map(|_| enc.encode_vec(&pcm, 400).unwrap())
            .collect();
        let whole = decode_packets(&pk).unwrap().len();
        pk[20] = vec![0xFF; 7]; // not an Opus packet
        assert_eq!(decode_packets(&pk).unwrap().len(), whole);
        assert_eq!(whole, 50 * 320 - SKIP_SAMPLES);
    }

    #[test]
    fn a_damaged_flac_is_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.flac");
        let l: Vec<i16> = (0..40_000)
            .map(|i| ((i * 37) % 20000) as i16 - 10000)
            .collect();
        write_flac(&path, RATE, &[l.clone(), l]).unwrap();
        // an old-style file (no seek table) that lost its second half
        let bytes = std::fs::read(&path).unwrap();
        let st = 4 + 38;
        let st_len =
            4 + u32::from_be_bytes([0, bytes[st + 1], bytes[st + 2], bytes[st + 3]]) as usize;
        let mut old = bytes[..st].to_vec();
        old[4] |= 0x80;
        old.extend_from_slice(&bytes[st + st_len..]);
        old.truncate(old.len() / 2);
        std::fs::write(&path, &old).unwrap();
        assert!(add_seek_table(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), old);
    }
}
