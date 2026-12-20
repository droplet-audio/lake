//! Recording from a microphone into a WAV file: 16-bit PCM, mono, at the
//! device's own sample rate (the pipeline resamples). The cpal stream lives
//! on its own thread, so a `Recorder` can be kept in any state object; the
//! callback hands sample chunks to that thread over a channel and they are
//! written as they arrive, so a crash leaves the audio on disk.
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};

/// A finished recording.
#[derive(Debug, Clone)]
pub struct Recording {
    pub path: PathBuf,
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub device: String,
}

struct Shared {
    frames: AtomicU64,
    /// RMS of the last callback buffer, as f32 bits.
    level: AtomicU32,
    /// Highest RMS since `take_peak`, as f32 bits.
    peak: AtomicU32,
    sample_rate: AtomicU32,
    error: Mutex<Option<String>>,
}

/// An input device looked up and its format negotiated, but not opened:
/// nothing is captured and no microphone indicator lights. Preparing takes
/// most of the time a recording needs to start, so do it ahead of the click.
pub struct PreparedInput {
    device: cpal::Device,
    config: cpal::SupportedStreamConfig,
    label: String,
}

impl PreparedInput {
    /// The named input device, or the default one.
    pub fn open(device: Option<&str>) -> Result<PreparedInput> {
        let (device, label) = open_device(device)?;
        let config = device
            .default_input_config()
            .map_err(|e| anyhow!("{label}: {e}"))?;
        Ok(PreparedInput {
            device,
            config,
            label,
        })
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

/// A recording in progress. Dropping it stops the recording and closes the
/// file; `stop` does the same and returns what was recorded.
pub struct Recorder {
    shared: Arc<Shared>,
    stop: Sender<()>,
    done: Receiver<Result<Recording>>,
    device: String,
}

/// Names of the input devices cpal can see, the default first.
pub fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let default = host
        .default_input_device()
        .and_then(|d| d.description().ok())
        .map(|d| d.name().to_string());
    let mut names: Vec<String> = host
        .input_devices()
        .map(|it| {
            it.filter_map(|d| d.description().ok())
                .map(|d| d.name().to_string())
                .collect()
        })
        .unwrap_or_default();
    if let Some(d) = default {
        names.retain(|n| n != &d);
        names.insert(0, d);
    }
    names
}

impl Recorder {
    /// Start recording into `path` (created or truncated) from the named
    /// input device, or the default one. Returns once audio is flowing.
    pub fn start(path: &Path, device: Option<&str>) -> Result<Recorder> {
        Self::start_with(PreparedInput::open(device)?, path)
    }

    /// Start recording from an input prepared earlier.
    pub fn start_with(input: PreparedInput, path: &Path) -> Result<Recorder> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        let shared = Arc::new(Shared {
            frames: AtomicU64::new(0),
            level: AtomicU32::new(0f32.to_bits()),
            peak: AtomicU32::new(0f32.to_bits()),
            sample_rate: AtomicU32::new(0),
            error: Mutex::new(None),
        });
        let (ready_tx, ready_rx) = channel::<Result<String>>();
        let (stop_tx, stop_rx) = channel::<()>();
        let (done_tx, done_rx) = channel::<Result<Recording>>();
        let path = path.to_path_buf();
        let shared2 = shared.clone();
        std::thread::Builder::new()
            .name("lake-record".into())
            .spawn(move || {
                let r = run(&path, input, shared2, ready_tx, stop_rx);
                let _ = done_tx.send(r);
            })
            .context("start the recording thread")?;
        match ready_rx.recv() {
            Ok(Ok(device)) => Ok(Recorder {
                shared,
                stop: stop_tx,
                done: done_rx,
                device,
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(anyhow!("the recording thread stopped before it started")),
        }
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn sample_rate(&self) -> u32 {
        self.shared.sample_rate.load(Ordering::Relaxed)
    }

    /// Audio recorded so far.
    pub fn elapsed_ms(&self) -> u64 {
        let rate = self.sample_rate().max(1) as u64;
        self.shared.frames.load(Ordering::Relaxed) * 1000 / rate
    }

    /// RMS level of the latest audio, 0..1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }

    /// The loudest RMS level since the last call, 0..1; for a meter that is
    /// read less often than the audio arrives.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.shared.peak.swap(0f32.to_bits(), Ordering::Relaxed))
    }

    /// Stop, close the file and return the recording.
    pub fn stop(self) -> Result<Recording> {
        let _ = self.stop.send(());
        let r = self
            .done
            .recv()
            .map_err(|_| anyhow!("the recording thread went away"))??;
        if r.duration_ms == 0 {
            if let Some(e) = self.shared.error.lock().unwrap().clone() {
                bail!("no audio was captured: {e}");
            }
        }
        Ok(r)
    }
}

fn open_device(name: Option<&str>) -> Result<(cpal::Device, String)> {
    let host = cpal::default_host();
    let device = match name {
        Some(wanted) => host
            .input_devices()
            .context("list input devices")?
            .find(|d| {
                d.description()
                    .map(|desc| desc.name() == wanted)
                    .unwrap_or(false)
            })
            .ok_or_else(|| anyhow!("no input device called '{wanted}'"))?,
        None => host
            .default_input_device()
            .ok_or_else(|| anyhow!("no microphone is available"))?,
    };
    let label = device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "microphone".into());
    Ok((device, label))
}

fn run(
    path: &Path,
    input: PreparedInput,
    shared: Arc<Shared>,
    ready: Sender<Result<String>>,
    stop: Receiver<()>,
) -> Result<Recording> {
    let PreparedInput {
        device,
        config: supported,
        label,
    } = input;
    let rate = supported.sample_rate();
    let channels = supported.channels().max(1) as usize;
    let config: StreamConfig = supported.config();
    shared.sample_rate.store(rate, Ordering::Relaxed);
    let (data_tx, data_rx) = channel::<Vec<i16>>();
    let stream = match build_stream(
        &device,
        config,
        supported.sample_format(),
        channels,
        shared.clone(),
        data_tx,
    ) {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(anyhow!("{label}: {e:#}")));
            bail!("no stream");
        }
    };
    if let Err(e) = stream.play() {
        let _ = ready.send(Err(anyhow!("{label}: {e}")));
        bail!("cannot start");
    }
    let mut wav = match WavWriter::create(path, rate) {
        Ok(w) => w,
        Err(e) => {
            let _ = ready.send(Err(e));
            bail!("cannot write");
        }
    };
    let _ = ready.send(Ok(label.clone()));
    loop {
        match stop.try_recv() {
            Ok(()) | Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {}
        }
        match data_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(chunk) => wav.write(&chunk)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(stream);
    while let Ok(chunk) = data_rx.try_recv() {
        wav.write(&chunk)?;
    }
    let frames = wav.finish()?;
    Ok(Recording {
        path: path.to_path_buf(),
        duration_ms: frames * 1000 / rate.max(1) as u64,
        sample_rate: rate,
        device: label,
    })
}

fn build_stream(
    device: &cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
    channels: usize,
    shared: Arc<Shared>,
    tx: Sender<Vec<i16>>,
) -> Result<cpal::Stream> {
    let err_shared = shared.clone();
    let on_error = move |e: cpal::Error| {
        *err_shared.error.lock().unwrap() = Some(e.to_string());
    };
    macro_rules! stream {
        ($t:ty, $to_f32:expr) => {{
            let f: fn($t) -> f32 = $to_f32;
            device.build_input_stream(
                config,
                move |data: &[$t], _: &cpal::InputCallbackInfo| {
                    push(data, f, channels, &shared, &tx)
                },
                on_error,
                None,
            )?
        }};
    }
    let stream = match format {
        SampleFormat::F32 => stream!(f32, |x| x),
        SampleFormat::F64 => stream!(f64, |x| x as f32),
        SampleFormat::I16 => stream!(i16, |x| x as f32 / 32768.0),
        SampleFormat::I32 => stream!(i32, |x| x as f32 / 2_147_483_648.0),
        SampleFormat::U16 => stream!(u16, |x| (x as f32 - 32768.0) / 32768.0),
        SampleFormat::U8 => stream!(u8, |x| (x as f32 - 128.0) / 128.0),
        other => bail!("unsupported sample format {other:?}"),
    };
    Ok(stream)
}

/// Downmix a callback buffer to mono i16, update the level, pass it on.
fn push<T: Copy>(
    data: &[T],
    to_f32: fn(T) -> f32,
    channels: usize,
    shared: &Shared,
    tx: &Sender<Vec<i16>>,
) {
    let mut out = Vec::with_capacity(data.len() / channels + 1);
    let mut sq = 0f32;
    for frame in data.chunks(channels) {
        let v = frame.iter().map(|&s| to_f32(s)).sum::<f32>() / channels as f32;
        sq += v * v;
        out.push((v.clamp(-1.0, 1.0) * 32767.0) as i16);
    }
    if out.is_empty() {
        return;
    }
    let rms = (sq / out.len() as f32).sqrt();
    shared.level.store(rms.to_bits(), Ordering::Relaxed);
    // A compare-exchange loop rather than `fetch_update`, which is deprecated
    // (renamed `try_update`) on current stable but newer than our MSRV.
    let mut old = shared.peak.load(Ordering::Relaxed);
    while rms > f32::from_bits(old) {
        match shared.peak.compare_exchange_weak(
            old,
            rms.to_bits(),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(now) => old = now,
        }
    }
    shared.frames.fetch_add(out.len() as u64, Ordering::Relaxed);
    let _ = tx.send(out);
}

/// A streaming 16-bit mono WAV writer. The header's sizes are patched by
/// `finish`; until then they read as zero.
pub struct WavWriter {
    w: BufWriter<File>,
    frames: u64,
}

impl WavWriter {
    pub fn create(path: &Path, sample_rate: u32) -> Result<WavWriter> {
        let file = File::create(path).with_context(|| format!("create {}", path.display()))?;
        let mut w = BufWriter::new(file);
        let block_align = 2u16;
        let byte_rate = sample_rate * block_align as u32;
        w.write_all(b"RIFF")?;
        w.write_all(&0u32.to_le_bytes())?;
        w.write_all(b"WAVE")?;
        w.write_all(b"fmt ")?;
        w.write_all(&16u32.to_le_bytes())?;
        w.write_all(&1u16.to_le_bytes())?; // PCM
        w.write_all(&1u16.to_le_bytes())?; // mono
        w.write_all(&sample_rate.to_le_bytes())?;
        w.write_all(&byte_rate.to_le_bytes())?;
        w.write_all(&block_align.to_le_bytes())?;
        w.write_all(&16u16.to_le_bytes())?;
        w.write_all(b"data")?;
        w.write_all(&0u32.to_le_bytes())?;
        Ok(WavWriter { w, frames: 0 })
    }

    pub fn write(&mut self, samples: &[i16]) -> Result<()> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        self.w.write_all(&bytes)?;
        self.frames += samples.len() as u64;
        Ok(())
    }

    /// Patch the sizes and flush. Returns the number of frames written.
    pub fn finish(mut self) -> Result<u64> {
        let data = (self.frames * 2).min(u32::MAX as u64) as u32;
        self.w.flush()?;
        self.w.seek(SeekFrom::Start(4))?;
        self.w.write_all(&(36 + data).to_le_bytes())?;
        self.w.seek(SeekFrom::Start(40))?;
        self.w.write_all(&data.to_le_bytes())?;
        self.w.flush()?;
        Ok(self.frames)
    }
}

#[cfg(test)]
mod tests {
    use super::WavWriter;

    #[test]
    fn wav_round_trips_through_the_decoder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        let rate = 16_000u32;
        let mut w = WavWriter::create(&path, rate).unwrap();
        let samples: Vec<i16> = (0..rate as usize)
            .map(|i| {
                ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 16000.0) as i16
            })
            .collect();
        w.write(&samples[..8000]).unwrap();
        w.write(&samples[8000..]).unwrap();
        assert_eq!(w.finish().unwrap(), rate as u64);
        let audio = crate::decode_file(&path).unwrap();
        assert_eq!(audio.sample_rate, rate);
        assert_eq!(audio.duration_ms(), 1000);
        let mono = audio.mono();
        let peak = mono.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((peak - 16000.0 / 32768.0).abs() < 0.01, "peak {peak}");
    }
}
