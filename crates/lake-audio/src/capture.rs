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
        Self::start_to(input, path, None)
    }

    /// Start recording into the caller's own writer, not a file the
    /// recorder makes: `path` is only the name the take goes by. Its WAV
    /// header says zero for the sizes until [`close_streamed`] sets them.
    pub fn start_into(
        input: PreparedInput,
        path: &Path,
        sink: Box<dyn TakeSink>,
    ) -> Result<Recorder> {
        Self::start_to(input, path, Some(sink))
    }

    fn start_to(
        input: PreparedInput,
        path: &Path,
        sink: Option<Box<dyn TakeSink>>,
    ) -> Result<Recorder> {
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
                let r = run(&path, sink, input, shared2, ready_tx, stop_rx);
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
    sink: Option<Box<dyn TakeSink>>,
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
    let made = match sink {
        Some(sink) => WavWriter::into_sink(sink, rate),
        None => WavWriter::create(path, rate),
    };
    let mut wav = match made {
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

/// Where a take goes when not straight into a file: the caller's own
/// writer (a protected library locks the bytes on their way to the disk).
/// It is written in order and never gone back in, so the WAV header's sizes
/// stay zero until the caller sets them with [`close_streamed`].
pub trait TakeSink: Write + Send {
    /// Everything was written: close what is behind the writer.
    fn finish(self: Box<Self>) -> std::io::Result<()>;
}

enum Out {
    File(BufWriter<File>),
    Sink(Box<dyn TakeSink>),
}

/// The length of the header [`WavWriter`] writes.
const HEADER: usize = 44;

/// A streaming 16-bit mono WAV writer. The header's sizes are patched by
/// `finish`; until then they read as zero.
pub struct WavWriter {
    w: Out,
    frames: u64,
}

impl WavWriter {
    pub fn create(path: &Path, sample_rate: u32) -> Result<WavWriter> {
        let file = File::create(path).with_context(|| format!("create {}", path.display()))?;
        let mut w = BufWriter::new(file);
        Self::header(&mut w, sample_rate)?;
        Ok(WavWriter {
            w: Out::File(w),
            frames: 0,
        })
    }

    /// Writes into `sink`, which cannot be gone back in: `finish` leaves
    /// the header's sizes at zero, for [`close_streamed`] to set.
    pub fn into_sink(mut sink: Box<dyn TakeSink>, sample_rate: u32) -> Result<WavWriter> {
        Self::header(&mut sink, sample_rate)?;
        Ok(WavWriter {
            w: Out::Sink(sink),
            frames: 0,
        })
    }

    fn header(w: &mut dyn Write, sample_rate: u32) -> Result<()> {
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
        Ok(())
    }

    pub fn write(&mut self, samples: &[i16]) -> Result<()> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        match &mut self.w {
            Out::File(w) => w.write_all(&bytes)?,
            Out::Sink(w) => w.write_all(&bytes)?,
        }
        self.frames += samples.len() as u64;
        Ok(())
    }

    /// Patch the sizes (in a file) and flush. Returns the number of frames
    /// written.
    pub fn finish(self) -> Result<u64> {
        match self.w {
            Out::File(mut w) => {
                let data = wav_data_size(self.frames * 2);
                w.flush()?;
                w.seek(SeekFrom::Start(4))?;
                w.write_all(&(36 + data).to_le_bytes())?;
                w.seek(SeekFrom::Start(40))?;
                w.write_all(&data.to_le_bytes())?;
                w.flush()?;
            }
            Out::Sink(w) => w.finish()?,
        }
        Ok(self.frames)
    }
}

/// The size a WAV header gives for `bytes` of samples: it has 32 bits.
fn wav_data_size(bytes: u64) -> u32 {
    bytes.min(u32::MAX as u64) as u32
}

/// Ends a take that went through a [`TakeSink`]: `wav` is what was written
/// (all of it, or after a crash as much as could be read back). Half a
/// frame at the end is cut off and the header's sizes are set, which makes
/// it the file [`WavWriter::create`] would have written. Returns the frames
/// it holds and whether `wav` was changed. Fails for bytes [`WavWriter`]
/// did not write.
pub fn close_streamed(wav: &mut Vec<u8>) -> Result<(u64, bool)> {
    if wav.len() < HEADER || &wav[..4] != b"RIFF" || &wav[8..16] != b"WAVEfmt " {
        bail!("not a take of Lake's recorder");
    }
    let before = (wav.len(), wav[4..8].to_vec(), wav[40..44].to_vec());
    let samples = (wav.len() - HEADER) / 2 * 2;
    wav.truncate(HEADER + samples);
    let data = wav_data_size(samples as u64);
    wav[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    wav[40..44].copy_from_slice(&data.to_le_bytes());
    let changed = before != (wav.len(), wav[4..8].to_vec(), wav[40..44].to_vec());
    Ok((samples as u64 / 2, changed))
}

#[cfg(test)]
mod tests {
    use super::{close_streamed, TakeSink, WavWriter};
    use std::sync::{Arc, Mutex};

    /// A sink that keeps what it is given, and whether it was finished.
    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<(Vec<u8>, bool)>>);
    impl std::io::Write for Kept {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl TakeSink for Kept {
        fn finish(self: Box<Self>) -> std::io::Result<()> {
            self.0.lock().unwrap().1 = true;
            Ok(())
        }
    }

    #[test]
    fn a_take_written_into_a_sink_is_closed_into_the_file_the_recorder_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("take.wav");
        let samples: Vec<i16> = (0..30_000).map(|i| (i % 2000 - 1000) as i16).collect();
        let mut file = WavWriter::create(&path, 48_000).unwrap();
        let kept = Kept::default();
        let mut sink = WavWriter::into_sink(Box::new(kept.clone()), 48_000).unwrap();
        for part in samples.chunks(7000) {
            file.write(part).unwrap();
            sink.write(part).unwrap();
        }
        assert_eq!(file.finish().unwrap(), 30_000);
        assert_eq!(sink.finish().unwrap(), 30_000);
        let (mut streamed, finished) = kept.0.lock().unwrap().clone();
        assert!(finished);
        let written = std::fs::read(&path).unwrap();
        // the sizes are not known while it is written
        assert_ne!(streamed, written);
        assert_eq!(streamed[4..8], [0; 4]);
        assert_eq!(close_streamed(&mut streamed).unwrap(), (30_000, true));
        assert!(streamed == written);
        // closing it again changes nothing
        assert_eq!(close_streamed(&mut streamed).unwrap(), (30_000, false));

        // cut off in the middle of a frame, as a crash leaves it: whole frames stay
        let mut cut = written[..44 + 1001].to_vec();
        assert_eq!(close_streamed(&mut cut).unwrap(), (500, true));
        assert_eq!(cut.len(), 44 + 1000);
        assert_eq!(cut[44..], written[44..1044]);
        std::fs::write(&path, &cut).unwrap();
        assert_eq!(crate::decode_file(&path).unwrap().frames(), 500);
        // the header alone is a take with nothing in it
        let mut empty = written[..44].to_vec();
        assert_eq!(close_streamed(&mut empty).unwrap().0, 0);
        // and other bytes are not touched
        for not in [
            &b"RIFF"[..],
            &[0u8; 64][..],
            &b"fLaC and then some more bytes to make it longer than a header"[..],
        ] {
            let mut bytes = not.to_vec();
            assert!(close_streamed(&mut bytes).is_err());
            assert_eq!(bytes, not);
        }
    }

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
