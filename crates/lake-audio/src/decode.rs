//! Decoding. Symphonia covers wav, flac, mp3, aac/m4a, ogg vorbis, alac and
//! the mp4/mkv containers in-process; Ogg Opus goes through libopus directly
//! (Symphonia has no Opus decoder).
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Decoded audio: one `Vec<f32>` per channel, samples in -1..1.
#[derive(Debug, Clone)]
pub struct Audio {
    pub sample_rate: u32,
    pub channels: Vec<Vec<f32>>,
}

impl Audio {
    pub fn frames(&self) -> usize {
        self.channels.first().map(|c| c.len()).unwrap_or(0)
    }

    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        self.frames() as u64 * 1000 / self.sample_rate as u64
    }

    /// Average of all channels.
    pub fn mono(&self) -> Vec<f32> {
        match self.channels.len() {
            0 => Vec::new(),
            1 => self.channels[0].clone(),
            n => {
                let frames = self.frames();
                let scale = 1.0 / n as f32;
                (0..frames)
                    .map(|i| self.channels.iter().map(|c| c[i]).sum::<f32>() * scale)
                    .collect()
            }
        }
    }

    /// Mono at the recogniser rate (16 kHz).
    pub fn mono_16k(&self) -> Vec<f32> {
        crate::resample::resample(&self.mono(), self.sample_rate, crate::ASR_RATE)
    }
}

/// Extensions Lake accepts for import (lower case, no dot).
pub const IMPORT_EXTENSIONS: &[&str] = &[
    "wav", "flac", "mp3", "m4a", "aac", "mp4", "m4b", "ogg", "oga", "opus", "mka", "mkv", "webm",
    "caf", "aiff", "aif",
];

pub fn is_importable(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| IMPORT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Where a decoder reads a recording from: a file, or anything else that
/// yields the file's bytes and can jump around in them.
pub trait Source: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> Source for T {}

/// Decode a file to PCM at its native rate.
pub fn decode_file(path: &Path) -> Result<Audio> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    decode_source(Box::new(file), path)
}

/// Decode what `source` holds, which is the content of the file `path`
/// names. Only the name's ending and the name itself (in messages) are used:
/// nothing is read from `path`.
pub fn decode_source(mut source: Box<dyn Source>, path: &Path) -> Result<Audio> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "opus" || ((ext == "ogg" || ext == "oga") && is_ogg_opus(&mut source)?) {
        return decode_ogg_opus(source, path);
    }
    decode_symphonia(source, path)
}

fn is_ogg_opus(source: &mut dyn Source) -> Result<bool> {
    let mut head = [0u8; 64];
    let mut n = 0;
    while n < head.len() {
        match source.read(&mut head[n..])? {
            0 => break,
            got => n += got,
        }
    }
    source.seek(SeekFrom::Start(0))?;
    Ok(head[..n].windows(8).any(|w| w == b"OpusHead"))
}

/// A [`Source`] as Symphonia wants one: it asks for the length up front.
struct Media {
    source: Box<dyn Source>,
    len: Option<u64>,
}

impl Read for Media {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.source.read(buf)
    }
}

impl Seek for Media {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.source.seek(pos)
    }
}

impl symphonia::core::io::MediaSource for Media {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

fn decode_symphonia(mut source: Box<dyn Source>, path: &Path) -> Result<Audio> {
    let len = source.seek(SeekFrom::End(0)).ok();
    source
        .seek(SeekFrom::Start(0))
        .with_context(|| format!("read {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(Media { source, len }), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .with_context(|| format!("unsupported or damaged file: {}", path.display()))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("no audio track in {}", path.display()))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .with_context(|| format!("no decoder for the codec in {}", path.display()))?;
    let mut sample_rate = track.codec_params.sample_rate.unwrap_or(0);
    let mut channels: Vec<Vec<f32>> = Vec::new();
    let mut sbuf: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymError::DecodeError(_)) => continue, // skip a damaged frame
            Err(e) => return Err(e.into()),
        };
        let spec = *decoded.spec();
        if sample_rate == 0 {
            sample_rate = spec.rate;
        }
        let nch = spec.channels.count();
        if nch == 0 {
            continue;
        }
        if channels.is_empty() {
            channels = vec![Vec::new(); nch];
        }
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        let need = sbuf
            .as_ref()
            .map(|b| b.capacity() < frames * nch)
            .unwrap_or(true);
        if need {
            sbuf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        }
        let buf = sbuf.as_mut().unwrap();
        buf.copy_interleaved_ref(decoded);
        let s = buf.samples();
        let take = nch.min(channels.len());
        for frame in s.chunks_exact(nch) {
            for (c, v) in frame.iter().take(take).enumerate() {
                channels[c].push(*v);
            }
        }
    }
    if channels.is_empty() || sample_rate == 0 {
        bail!("no audio decoded from {}", path.display());
    }
    Ok(Audio {
        sample_rate,
        channels,
    })
}

fn decode_ogg_opus(source: Box<dyn Source>, path: &Path) -> Result<Audio> {
    let mut rdr = ogg::PacketReader::new(source);
    let head = rdr
        .read_packet_expected()
        .context("Ogg Opus: no first packet")?;
    if !head.data.starts_with(b"OpusHead") || head.data.len() < 19 {
        bail!("{}: not an Ogg Opus file", path.display());
    }
    let nch = head.data[9] as usize;
    let pre_skip = u16::from_le_bytes([head.data[10], head.data[11]]) as usize;
    let mapping_family = head.data[18];
    if mapping_family != 0 || !(1..=2).contains(&nch) {
        bail!(
            "{}: Opus channel mapping family {} with {} channels is not supported yet",
            path.display(),
            mapping_family,
            nch
        );
    }
    let _tags = rdr
        .read_packet_expected()
        .context("Ogg Opus: no tags packet")?;
    let ch = if nch == 2 {
        opus::Channels::Stereo
    } else {
        opus::Channels::Mono
    };
    let mut dec = opus::Decoder::new(48_000, ch).map_err(|e| anyhow!("libopus: {e}"))?;
    let mut channels: Vec<Vec<f32>> = vec![Vec::new(); nch];
    let mut out = vec![0f32; 5760 * nch];
    while let Some(pkt) = rdr.read_packet().context("Ogg read")? {
        if pkt.data.is_empty() {
            continue;
        }
        let got = match dec.decode_float(&pkt.data, &mut out, false) {
            Ok(n) => n,
            Err(_) => continue, // damaged packet: skip
        };
        for frame in out[..got * nch].chunks_exact(nch) {
            for (c, v) in frame.iter().enumerate() {
                channels[c].push(*v);
            }
        }
    }
    for c in channels.iter_mut() {
        if c.len() > pre_skip {
            c.drain(..pre_skip);
        } else {
            c.clear();
        }
    }
    Ok(Audio {
        sample_rate: 48_000,
        channels,
    })
}
