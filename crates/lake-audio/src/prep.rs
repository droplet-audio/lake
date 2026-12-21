//! Speech preparation before recognition: one clean 16 kHz track.
//!
//! Steps, in order, each measured on the test bench in `docs/AUDIO-PREP.md`:
//!
//! 1. **Resample** every channel to 16 kHz.
//! 2. **Hum lines out.** Steady tones (a lamp driver at 345 Hz, mains at
//!    50/60 Hz and their harmonics, a fan's blade tone) are found from a
//!    long-window spectrum: a line must stand 8 dB above its ±12 Hz
//!    neighbourhood and be there in 70 % of the clip. Each one gets a 4 Hz
//!    wide zero-phase notch. Speech loses nothing it needs; a clip without
//!    hum is left alone.
//! 3. **High-pass** at 70 Hz (zero phase): rumble, handling and wind below
//!    speech, which otherwise set the level the recogniser hears.
//! 4. **Two mics into one** (Droplet clips only): the second mic is time
//!    aligned to the first by the dominant source's delay (GCC-PHAT, re-
//!    estimated every second), the pair is summed with weights from each
//!    mic's own noise floor, and in any time-frequency cell where one mic
//!    is more than 9 dB louder than the other (cloth rubbing a port, a
//!    finger, wind, and in single cells also plain room reflections: 10 to
//!    16 % of the loud cells of real clips) the quieter mic is used.
//! 5. **Stationary noise reduction**: a Wiener gain on the STFT with a
//!    decision-directed SNR and a noise floor tracked as a low percentile
//!    over a 4 s window. The gain never drops below -12 dB, so the
//!    recogniser never sees holes or musical noise.
//!
//! Nothing here adds delay: output sample `i` is input sample `i`, so word
//! times still match the source file.
use std::sync::Arc;

use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

use crate::resample::resample;
use crate::{Audio, ASR_RATE};

const R: f32 = ASR_RATE as f32;

/// What to do. `Default` is what Lake uses.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PrepOptions {
    /// Remove steady tones (hum, whine).
    pub dehum: bool,
    /// High-pass corner in Hz; 0 turns it off.
    pub highpass_hz: f32,
    /// Treat a stereo source as two matched mics (a Droplet): align,
    /// weight and reject one-mic disturbances. Off: plain average, which is
    /// right for an ordinary stereo recording (panned voices, music).
    pub two_mic: bool,
    /// Stationary noise reduction.
    pub denoise: bool,
    /// Deepest cut of the noise reduction, in dB (negative).
    pub denoise_floor_db: f32,
}

impl Default for PrepOptions {
    fn default() -> Self {
        PrepOptions {
            dehum: true,
            highpass_hz: 70.0,
            two_mic: false,
            denoise: true,
            denoise_floor_db: -12.0,
        }
    }
}

impl PrepOptions {
    /// Every step off: the plain average at 16 kHz Lake used before.
    pub fn off() -> Self {
        PrepOptions {
            dehum: false,
            highpass_hz: 0.0,
            two_mic: false,
            denoise: false,
            denoise_floor_db: 0.0,
        }
    }
}

/// A steady tone that was removed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HumLine {
    pub hz: f32,
    /// How far it stood above its neighbourhood, dB.
    pub prominence_db: f32,
}

/// What preparation found and did, for the memory's provenance and for
/// anyone tuning it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrepReport {
    pub hum: Vec<HumLine>,
    /// Two-mic merge ran.
    pub two_mic: bool,
    /// Median delay of the second mic behind the first, in samples at 16 kHz.
    pub mic_delay_samples: Option<f32>,
    /// Gain applied to the second mic to match the first, dB (positive: the
    /// second mic was quieter and is raised).
    pub mic_gain_db: Option<f32>,
    /// Share of time-frequency cells, among those 10 dB over the noise
    /// floor, where one mic was rejected (rubbing, touch, wind).
    pub one_mic_share: Option<f32>,
    pub denoised: bool,
    /// Wall time, milliseconds.
    pub millis: u64,
}

/// One 16 kHz mono track plus what was done to it.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub pcm_16k: Vec<f32>,
    pub report: PrepReport,
}

/// Turn decoded audio into one clean 16 kHz mono track for recognition and
/// anything else that listens to speech (VAD, diarisation). The length is
/// the source's length at 16 kHz.
pub fn prepare(a: &Audio, opts: &PrepOptions) -> Prepared {
    let started = std::time::Instant::now();
    let mut report = PrepReport::default();
    let mut chans: Vec<Vec<f32>> = a
        .channels
        .iter()
        .map(|c| resample(c, a.sample_rate, ASR_RATE))
        .collect();
    if chans.is_empty() {
        return Prepared {
            pcm_16k: Vec::new(),
            report,
        };
    }
    let n = chans[0].len();
    let two_mic = opts.two_mic && chans.len() == 2 && n >= 16_000;

    if opts.dehum {
        report.hum = if chans.len() == 1 {
            find_hum_lines(&chans[0])
        } else {
            find_hum_lines(&average(&chans))
        };
        for c in chans.iter_mut() {
            for l in &report.hum {
                filtfilt(c, &Biquad::notch(l.hz, HUM_NOTCH_BW_HZ));
            }
        }
    }
    if opts.highpass_hz > 0.0 {
        let hp = Biquad::highpass(opts.highpass_hz);
        for c in chans.iter_mut() {
            filtfilt(c, &hp);
        }
    }

    let stft = Stft::new();
    let pcm = if two_mic {
        // A Droplet clip is minutes long, so its two spectrograms are held
        // whole: the merge needs statistics of the entire clip.
        let x1 = stft.forward(&chans[0]);
        let x2 = stft.forward(&chans[1]);
        drop(chans);
        let (mut spec, m) = merge_two_mics(&x1, &x2);
        drop((x1, x2));
        report.two_mic = true;
        report.mic_delay_samples = Some(m.delay);
        report.mic_gain_db = Some(m.gain_db);
        report.one_mic_share = Some(m.one_mic_share);
        if opts.denoise {
            denoise(&mut spec, opts.denoise_floor_db);
            report.denoised = true;
        }
        stft.inverse(&spec, n)
    } else {
        let mono = if chans.len() == 1 {
            chans.pop().unwrap_or_default()
        } else {
            average(&chans)
        };
        if opts.denoise {
            report.denoised = true;
            // block by block: an imported recording can be hours long
            denoise_long(&stft, &mono, opts.denoise_floor_db)
        } else {
            mono
        }
    };
    report.millis = started.elapsed().as_millis() as u64;
    Prepared {
        pcm_16k: pcm,
        report,
    }
}

/// Write a 16 kHz mono 16-bit WAV (for listening to what the recogniser hears).
pub fn write_wav(path: &std::path::Path, pcm: &[f32]) -> std::io::Result<()> {
    let data_len = (pcm.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + pcm.len() * 2);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&ASR_RATE.to_le_bytes());
    b.extend_from_slice(&(ASR_RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for v in pcm {
        let s = (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        b.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, b)
}

fn average(chans: &[Vec<f32>]) -> Vec<f32> {
    if chans.len() == 1 {
        return chans[0].clone();
    }
    let n = chans.iter().map(|c| c.len()).min().unwrap_or(0);
    let k = 1.0 / chans.len() as f32;
    (0..n)
        .map(|i| chans.iter().map(|c| c[i]).sum::<f32>() * k)
        .collect()
}

// ---------------------------------------------------------------- filters

const HUM_NOTCH_BW_HZ: f32 = 4.0;

/// Direct form I biquad (RBJ cookbook), coefficients normalised by a0.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    /// Notch at `f0` with -3 dB width `bw` Hz.
    fn notch(f0: f32, bw: f32) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * f0 as f64 / R as f64;
        let q = f0 as f64 / bw as f64;
        let alpha = w0.sin() / (2.0 * q);
        let c = w0.cos();
        let a0 = 1.0 + alpha;
        Biquad {
            b: [1.0 / a0, -2.0 * c / a0, 1.0 / a0],
            a: [-2.0 * c / a0, (1.0 - alpha) / a0],
        }
    }

    /// Second-order Butterworth high-pass.
    fn highpass(fc: f32) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * fc as f64 / R as f64;
        let alpha = w0.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let c = w0.cos();
        let a0 = 1.0 + alpha;
        Biquad {
            b: [(1.0 + c) / 2.0 / a0, -(1.0 + c) / a0, (1.0 + c) / 2.0 / a0],
            a: [-2.0 * c / a0, (1.0 - alpha) / a0],
        }
    }
}

#[derive(Default)]
struct BiquadState {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl BiquadState {
    fn step(&mut self, f: &Biquad, x0: f64) -> f64 {
        let y0 =
            f.b[0] * x0 + f.b[1] * self.x1 + f.b[2] * self.x2 - f.a[0] * self.y1 - f.a[1] * self.y2;
        self.x2 = self.x1;
        self.x1 = x0;
        self.y2 = self.y1;
        self.y1 = y0;
        y0
    }
}

/// Zero-phase filtering: forward, then backward. The ends are padded with
/// an odd reflection (as scipy's filtfilt) so the filter starts settled.
/// Works in place with f64 filter state, so an hours-long track needs no
/// second copy; only the padding is held apart.
fn filtfilt(x: &mut [f32], f: &Biquad) {
    let n = x.len();
    if n < 4 {
        return;
    }
    let pad = (n - 1).min(8_000); // 0.5 s: a 4 Hz notch rings for ~0.25 s
    let (first, last) = (x[0] as f64, x[n - 1] as f64);
    // the reflections are of the unfiltered signal: take the tail's before
    // the forward pass overwrites it
    let mut post: Vec<f64> = (1..=pad)
        .map(|i| 2.0 * last - x[n - 1 - i] as f64)
        .collect();
    let mut st = BiquadState::default();
    for i in (1..=pad).rev() {
        st.step(f, 2.0 * first - x[i] as f64);
    }
    for v in x.iter_mut() {
        *v = st.step(f, *v as f64) as f32;
    }
    for v in post.iter_mut() {
        *v = st.step(f, *v);
    }
    let mut st = BiquadState::default();
    for v in post.iter().rev() {
        st.step(f, *v);
    }
    for v in x.iter_mut().rev() {
        *v = st.step(f, *v as f64) as f32;
    }
}

// ---------------------------------------------------------------- hum

const HUM_NFFT: usize = 16_384; // 0.98 Hz bins
const HUM_MIN_HZ: f32 = 40.0;
const HUM_MAX_HZ: f32 = 4_000.0;
const HUM_PROMINENCE_DB: f32 = 8.0;
const HUM_PRESENCE: f32 = 0.7;
const HUM_MAX_LINES: usize = 16;
const HUM_NEIGHBOURHOOD_HZ: f32 = 25.0;
/// Most segments the hum finder looks at (67 MB of spectra).
const HUM_MAX_SEGMENTS: usize = 2_048;

/// Steady narrow lines in `x` (16 kHz), strongest first.
pub fn find_hum_lines(x: &[f32]) -> Vec<HumLine> {
    let hop = HUM_NFFT / 2;
    if x.len() < HUM_NFFT + 2 * hop {
        return Vec::new(); // under ~2 s: too short to call anything steady
    }
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(HUM_NFFT);
    let win = hann(HUM_NFFT);
    let bins = HUM_NFFT / 2 + 1;
    let mut segs: Vec<Vec<f32>> = Vec::new();
    let mut inp = fft.make_input_vec();
    let mut out = fft.make_output_vec();
    // every segment of a clip up to 17 minutes; of a longer one, evenly
    // spaced segments, so hours of audio do not mean gigabytes of spectra
    let all = (x.len() - HUM_NFFT) / hop + 1;
    let stride = all.div_ceil(HUM_MAX_SEGMENTS);
    let mut pos = 0;
    while pos + HUM_NFFT <= x.len() {
        for (i, v) in inp.iter_mut().enumerate() {
            *v = x[pos + i] * win[i];
        }
        fft.process(&mut inp, &mut out).expect("fft");
        segs.push(out.iter().map(|c| c.norm_sqr() + 1e-20).collect());
        pos += hop * stride;
    }
    let df = R / HUM_NFFT as f32;
    let half = ((HUM_NEIGHBOURHOOD_HZ / df) as usize) / 2; // ±12 bins
    let ns = segs.len();
    // median over segments, per bin
    let mut med = vec![0f32; bins];
    let mut col = vec![0f32; ns];
    for k in 0..bins {
        for (s, seg) in segs.iter().enumerate() {
            col[s] = seg[k];
        }
        med[k] = median(&mut col);
    }
    let local = median_filter(&med, half);
    let kmin = (HUM_MIN_HZ / df).ceil() as usize;
    let kmax = ((HUM_MAX_HZ / df) as usize).min(bins - 2);
    let mut lines = Vec::new();
    for k in kmin.max(1)..=kmax {
        let prom = 10.0 * (med[k] / local[k]).log10();
        if prom < HUM_PROMINENCE_DB || med[k] < med[k - 1] || med[k] < med[k + 1] {
            continue;
        }
        // present in most of the clip: per segment, the bin stands out too
        let lo = k.saturating_sub(half);
        let hi = (k + half + 1).min(bins);
        let mut present = 0;
        let mut nb = Vec::with_capacity(hi - lo);
        for seg in &segs {
            nb.clear();
            nb.extend_from_slice(&seg[lo..hi]);
            let m = median(&mut nb);
            if 10.0 * (seg[k] / m).log10() > HUM_PROMINENCE_DB - 2.0 {
                present += 1;
            }
        }
        if (present as f32) < HUM_PRESENCE * ns as f32 {
            continue;
        }
        // parabolic peak on log power
        let (a, b, c) = (med[k - 1].ln(), med[k].ln(), med[k + 1].ln());
        let den = a - 2.0 * b + c;
        let d = if den.abs() > 1e-12 {
            0.5 * (a - c) / den
        } else {
            0.0
        };
        lines.push(HumLine {
            hz: (k as f32 + d.clamp(-0.5, 0.5)) * df,
            prominence_db: prom,
        });
    }
    lines.sort_by(|a, b| b.prominence_db.total_cmp(&a.prominence_db));
    lines.truncate(HUM_MAX_LINES);
    lines
}

fn median(v: &mut [f32]) -> f32 {
    percentile(v, 50.0)
}

/// Linear-interpolated percentile (numpy's default), reorders `v`.
fn percentile(v: &mut [f32], p: f32) -> f32 {
    let n = v.len();
    if n == 0 {
        return 0.0;
    }
    let pos = (p / 100.0) * (n - 1) as f32;
    let lo = pos.floor() as usize;
    let frac = pos - lo as f32;
    let (_, &mut a, rest) = v.select_nth_unstable_by(lo, |x, y| x.total_cmp(y));
    if frac == 0.0 || rest.is_empty() {
        return a;
    }
    let b = rest.iter().copied().fold(f32::INFINITY, f32::min);
    a + frac * (b - a)
}

fn median_filter(x: &[f32], half: usize) -> Vec<f32> {
    let n = x.len();
    let mut out = vec![0f32; n];
    let mut buf = Vec::with_capacity(2 * half + 1);
    for (i, o) in out.iter_mut().enumerate() {
        buf.clear();
        for j in i as isize - half as isize..=i as isize + half as isize {
            let jj = j.clamp(0, n as isize - 1) as usize; // 'nearest' edges
            buf.push(x[jj]);
        }
        *o = median(&mut buf);
    }
    out
}

fn hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())
        .collect()
}

// ---------------------------------------------------------------- STFT

const N: usize = 512; // 32 ms
const H: usize = 128; // 8 ms
const BINS: usize = N / 2 + 1;

/// Spectrogram: `frames[t][k]`.
type Spec = Vec<Vec<Complex32>>;

struct Stft {
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    win: Vec<f32>,
}

impl Stft {
    fn new() -> Self {
        let mut p = RealFftPlanner::<f32>::new();
        Stft {
            fwd: p.plan_fft_forward(N),
            inv: p.plan_fft_inverse(N),
            win: hann(N),
        }
    }

    /// How many frames cover `n` samples.
    fn frames(n: usize) -> usize {
        (n + N / 2).div_ceil(H) + 1
    }

    /// Frames centred every H samples from -N/2, so every input sample is
    /// covered by the same number of windows.
    fn forward(&self, x: &[f32]) -> Spec {
        self.forward_range(x, 0, Self::frames(x.len()))
    }

    /// Frames `lo..hi` of `forward(x)`.
    fn forward_range(&self, x: &[f32], lo: usize, hi: usize) -> Spec {
        let n = x.len();
        let mut inp = self.fwd.make_input_vec();
        let mut out = self.fwd.make_output_vec();
        let mut spec = Vec::with_capacity(hi.saturating_sub(lo));
        for t in lo..hi {
            let start = t as isize * H as isize - (N / 2) as isize;
            for (i, v) in inp.iter_mut().enumerate() {
                let j = start + i as isize;
                *v = if j >= 0 && (j as usize) < n {
                    x[j as usize] * self.win[i]
                } else {
                    0.0
                };
            }
            self.fwd.process(&mut inp, &mut out).expect("fft");
            spec.push(out.clone());
        }
        spec
    }

    /// Weighted overlap-add with the same window, divided by the summed
    /// squared window, so `inverse(forward(x)) == x`.
    fn inverse(&self, spec: &Spec, n: usize) -> Vec<f32> {
        let mut ola = OverlapAdd::new(n);
        ola.add(self, spec, 0);
        ola.finish(self)
    }
}

/// The inverse STFT, fed frames in order, a block at a time. Every frame of
/// the clip must be added once.
struct OverlapAdd {
    /// Output sample `i` is at `i + N/2`.
    acc: Vec<f32>,
    n: usize,
}

impl OverlapAdd {
    fn new(n: usize) -> Self {
        OverlapAdd {
            acc: vec![0f32; n + N],
            n,
        }
    }

    /// Adds `frames`, the first of which is frame number `first`.
    fn add(&mut self, stft: &Stft, frames: &[Vec<Complex32>], first: usize) {
        let mut buf = stft.inv.make_input_vec();
        let mut out = stft.inv.make_output_vec();
        let scale = 1.0 / N as f32;
        for (t, fr) in frames.iter().enumerate() {
            buf.copy_from_slice(fr);
            // a real signal's DC and Nyquist bins are real
            buf[0].im = 0.0;
            buf[BINS - 1].im = 0.0;
            stft.inv.process(&mut buf, &mut out).expect("ifft");
            // frame t starts at t*H - N/2; acc is shifted by N/2
            let base = (first + t) * H;
            for (i, (&o, &w)) in out.iter().zip(&stft.win).enumerate() {
                if let Some(a) = self.acc.get_mut(base + i) {
                    *a += o * scale * w;
                }
            }
        }
    }

    /// Divides by the summed squared windows over each sample (those of the
    /// frames `0..Stft::frames(n)` that cover it) and returns the track.
    fn finish(mut self, stft: &Stft) -> Vec<f32> {
        let frames = Stft::frames(self.n);
        let w2: Vec<f32> = stft.win.iter().map(|w| w * w).collect();
        for i in 0..self.n {
            let k = i + N / 2;
            // frames t with t*H <= k < t*H + N
            let last = (k / H).min(frames - 1);
            let first = (k + 1).saturating_sub(N).div_ceil(H);
            let norm: f32 = (first..=last).map(|t| w2[k - t * H]).sum();
            self.acc[i] = if norm > 1e-6 { self.acc[k] / norm } else { 0.0 };
        }
        self.acc.truncate(self.n);
        self.acc.shrink_to_fit();
        self.acc
    }
}

fn bin_hz(k: usize) -> f32 {
    k as f32 * R / N as f32
}

// ---------------------------------------------------------------- two mics

/// Most delay between the ports that is searched, samples at 16 kHz. The
/// Droplet's ports are 37.7 mm apart: 1.76 samples end-fire.
const MAX_DELAY: f32 = 2.5;
const DELAY_STEPS: usize = 51;
/// One mic this much louder than the other in a cell = not a sound in the
/// room but something on that port.
const ONE_MIC_DB: f32 = 9.0;
const ONE_MIC_RAMP_DB: f32 = 6.0;

struct MergeInfo {
    delay: f32,
    gain_db: f32,
    one_mic_share: f32,
}

fn merge_two_mics(x1: &Spec, x2: &Spec) -> (Spec, MergeInfo) {
    let t_n = x1.len().min(x2.len());
    let p = |c: &Complex32| c.norm_sqr();
    let speech: Vec<usize> = (0..BINS)
        .filter(|&k| (300.0..3000.0).contains(&bin_hz(k)))
        .collect();

    // loud frames: top 30 % of speech-band energy
    let e: Vec<f32> = (0..t_n)
        .map(|t| speech.iter().map(|&k| p(&x1[t][k]) + p(&x2[t][k])).sum())
        .collect();
    let mut es = e.clone();
    let thr = percentile(&mut es, 70.0);
    let loud: Vec<bool> = e.iter().map(|&v| v > thr).collect();

    // gain match, ±3 dB: median level difference over the speech band of the
    // loud frames, leaving out cells where one port is disturbed (a rub on
    // one mic would otherwise set the gain)
    let mut diff_db: Vec<f32> = Vec::new();
    for t in (0..t_n).filter(|&t| loud[t]) {
        for &k in &speech {
            let r = 10.0 * ((p(&x1[t][k]) + 1e-20) / (p(&x2[t][k]) + 1e-20)).log10();
            if r.abs() < ONE_MIC_DB {
                diff_db.push(r);
            }
        }
    }
    let g = if diff_db.is_empty() {
        1.0
    } else {
        10f32.powf(median(&mut diff_db).clamp(-3.0, 3.0) / 20.0)
    };

    // GCC-PHAT score per candidate delay per frame, 200 Hz - 4 kHz
    let band: Vec<usize> = (0..BINS)
        .filter(|&k| (200.0..4000.0).contains(&bin_hz(k)))
        .collect();
    let taus: Vec<f32> = (0..DELAY_STEPS)
        .map(|i| -MAX_DELAY + 2.0 * MAX_DELAY * i as f32 / (DELAY_STEPS - 1) as f32)
        .collect();
    let steer: Vec<Vec<Complex32>> = taus
        .iter()
        .map(|&tau| {
            band.iter()
                .map(|&k| {
                    let ph = -2.0 * std::f32::consts::PI * bin_hz(k) * tau / R;
                    Complex32::new(ph.cos(), ph.sin())
                })
                .collect()
        })
        .collect();
    let score = |t: usize| -> Vec<f32> {
        let c: Vec<Complex32> = band
            .iter()
            .map(|&k| {
                let v = x1[t][k] * x2[t][k].conj();
                v / (v.norm() + 1e-12)
            })
            .collect();
        steer
            .iter()
            .map(|s| s.iter().zip(&c).map(|(a, b)| (a * b).re).sum())
            .collect()
    };
    let fpb = (R / H as f32) as usize; // frames per 1 s block
    let mut global = vec![0f32; DELAY_STEPS];
    let mut blocks: Vec<Option<Vec<f32>>> = Vec::new();
    for b0 in (0..t_n).step_by(fpb) {
        let mut acc = vec![0f32; DELAY_STEPS];
        let mut count = 0;
        for t in (b0..(b0 + fpb).min(t_n)).filter(|&t| loud[t]) {
            for (a, s) in acc.iter_mut().zip(score(t)) {
                *a += s;
            }
            count += 1;
        }
        for (gl, a) in global.iter_mut().zip(&acc) {
            *gl += a;
        }
        blocks.push(if count >= 5 { Some(acc) } else { None });
    }
    let argmax = |v: &[f32]| {
        let i = v
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap_or(DELAY_STEPS / 2);
        taus[i]
    };
    let dglob = argmax(&global);
    let per_block: Vec<f32> = blocks
        .iter()
        .map(|b| b.as_ref().map(|s| argmax(s)).unwrap_or(dglob))
        .collect();
    // median over 3 blocks either side: one block's mistake doesn't steer
    let smooth: Vec<f32> = (0..per_block.len())
        .map(|i| {
            let lo = i.saturating_sub(3);
            let hi = (i + 4).min(per_block.len());
            let mut w = per_block[lo..hi].to_vec();
            median(&mut w)
        })
        .collect();

    // noise floor per mic per bin: 20th percentile of power over the clip
    let floor = |x: &Spec| -> Vec<f32> {
        (0..BINS)
            .map(|k| {
                let mut v: Vec<f32> = (0..t_n).map(|t| p(&x[t][k])).collect();
                percentile(&mut v, 20.0) + 1e-20
            })
            .collect()
    };
    let n1 = floor(x1);
    let n2: Vec<f32> = floor(x2).into_iter().map(|v| v * g * g).collect();

    let mut out: Spec = Vec::with_capacity(t_n);
    let mut rejected = 0usize;
    let mut loud_cells = 0usize;
    for t in 0..t_n {
        let d = smooth[(t / fpb).min(smooth.len() - 1)];
        let mut fr = vec![Complex32::new(0.0, 0.0); BINS];
        for k in 0..BINS {
            let ph = 2.0 * std::f32::consts::PI * bin_hz(k) * d / R;
            let a = x1[t][k];
            let b = x2[t][k] * g * Complex32::new(ph.cos(), ph.sin());
            let (p1, p2) = (a.norm_sqr() + 1e-20, b.norm_sqr() + 1e-20);
            let r = 10.0 * (p1 / p2).log10();
            let s1 = ((r - ONE_MIC_DB) / ONE_MIC_RAMP_DB).clamp(0.0, 1.0);
            let s2 = ((-r - ONE_MIC_DB) / ONE_MIC_RAMP_DB).clamp(0.0, 1.0);
            // counted only where there is sound: in near-silence two
            // independent noise floors differ by 9 dB often and it's harmless
            if p1.max(p2) > 10.0 * n1[k].max(n2[k]) {
                loud_cells += 1;
                if s1 > 0.5 || s2 > 0.5 {
                    rejected += 1;
                }
            }
            let w1 = (1.0 - s1) / n1[k];
            let w2 = (1.0 - s2) / n2[k];
            fr[k] = (a * w1 + b * w2) / (w1 + w2 + 1e-30);
        }
        out.push(fr);
    }
    let mut ds = per_block.clone();
    let info = MergeInfo {
        delay: median(&mut ds),
        gain_db: 20.0 * g.log10(),
        one_mic_share: rejected as f32 / loud_cells.max(1) as f32,
    };
    (out, info)
}

// ---------------------------------------------------------------- noise

const NOISE_WINDOW_S: f32 = 4.0;
const NOISE_STEP_S: f32 = 0.5;
const NOISE_PERCENTILE: f32 = 15.0;
/// A low percentile sits far under the mean noise power (0.16 of it for the
/// 15th percentile of a noise bin's power); this lifts it to 0.30 of the
/// mean, about 5 dB under, so the gain is gentler than the textbook's.
const NOISE_BIAS: f32 = 1.5 / (NOISE_PERCENTILE / 50.0 + 0.5);
const DD_ALPHA: f32 = 0.98;

/// Frames the noise estimate is refreshed at, and half its window.
fn noise_grid() -> (usize, usize) {
    let fps = R / H as f32;
    (
        ((NOISE_STEP_S * fps) as usize).max(1),
        (NOISE_WINDOW_S * fps / 2.0) as usize,
    )
}

/// Wiener gain with a decision-directed a-priori SNR, floored.
fn denoise(spec: &mut Spec, floor_db: f32) {
    let t_n = spec.len();
    let mut prev = vec![0f32; BINS];
    denoise_frames(spec, 0, 0, t_n, t_n, &mut prev, floor_db);
}

/// The same on a track of any length, a block of frames at a time: only the
/// block and the noise window around it are held as a spectrogram. The
/// result is the whole-clip one, sample for sample.
fn denoise_long(stft: &Stft, x: &[f32], floor_db: f32) -> Vec<f32> {
    const BLOCK: usize = 4_096; // 33 s
    let t_n = Stft::frames(x.len());
    let (step, half) = noise_grid();
    let mut ola = OverlapAdd::new(x.len());
    let mut prev = vec![0f32; BINS];
    for f0 in (0..t_n).step_by(BLOCK) {
        let f1 = (f0 + BLOCK).min(t_n);
        // the noise at f0..f1 comes from the estimates at the grid points
        // around them, each a window of `half` frames either side
        let lo = (f0 / step * step).saturating_sub(half);
        let hi = (((f1 - 1) / step + 1) * step + half + 1).min(t_n);
        let mut spec = stft.forward_range(x, lo, hi);
        denoise_frames(&mut spec, lo, f0, f1, t_n, &mut prev, floor_db);
        ola.add(stft, &spec[f0 - lo..f1 - lo], f0);
    }
    ola.finish(stft)
}

/// Applies the gain to frames `f0..f1` of a clip of `t_n` frames. `spec`
/// holds the frames from `lo` on and must reach the noise windows of
/// `f0..f1`; `prev` carries each bin's last output power from frame `f0 - 1`.
fn denoise_frames(
    spec: &mut [Vec<Complex32>],
    lo: usize,
    f0: usize,
    f1: usize,
    t_n: usize,
    prev: &mut [f32],
    floor_db: f32,
) {
    if f0 >= f1 {
        return;
    }
    let (step, half) = noise_grid();
    let centres = t_n.div_ceil(step);
    let gmin = 10f32.powf(floor_db / 20.0);
    let (c0, c1) = (f0 / step, ((f1 - 1) / step + 1).min(centres - 1));
    let mut col = Vec::with_capacity(2 * half + 1);
    for (k, prev) in prev.iter_mut().enumerate() {
        let pw: Vec<f32> = spec.iter().map(|fr| fr[k].norm_sqr()).collect();
        // noise at the grid points c0..=c1
        let est: Vec<f32> = (c0..=c1)
            .map(|c| {
                let c = c * step;
                col.clear();
                col.extend_from_slice(
                    &pw[c.saturating_sub(half) - lo..(c + half + 1).min(t_n) - lo],
                );
                percentile(&mut col, NOISE_PERCENTILE) * NOISE_BIAS + 1e-20
            })
            .collect();
        for t in f0..f1 {
            // noise at frame t: linear between the two nearest grid points
            let i = t / step;
            let nz = if i + 1 < centres {
                let f = (t - i * step) as f32 / step as f32;
                est[i - c0] * (1.0 - f) + est[i + 1 - c0] * f
            } else {
                est[centres - 1 - c0]
            };
            let p = pw[t - lo];
            let post = p / nz;
            let prio = DD_ALPHA * *prev / nz + (1.0 - DD_ALPHA) * (post - 1.0).max(0.0);
            let g = (prio / (1.0 + prio)).max(gmin);
            spec[t - lo][k] *= g;
            *prev = g * g * p;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(f: f32, n: usize, amp: f32) -> Vec<f32> {
        (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * f * i as f32 / R).sin())
            .collect()
    }

    fn noise(n: usize, amp: f32, seed: u64) -> Vec<f32> {
        // xorshift: deterministic, no dependency
        let mut s = seed.max(1);
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                amp * ((s >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0)
            })
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    #[test]
    fn stft_round_trip_is_exact() {
        let x = noise(10_007, 0.3, 3);
        let s = Stft::new();
        let y = s.inverse(&s.forward(&x), x.len());
        let err = x
            .iter()
            .zip(&y)
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(err < 1e-5, "max error {err}");
    }

    #[test]
    fn finds_a_lamp_hum_and_its_harmonic_and_nothing_in_plain_noise() {
        let n = 16_000 * 20;
        let nz = noise(n, 0.01, 9);
        let x: Vec<f32> = tone(345.0, n, 0.004)
            .iter()
            .zip(tone(690.0, n, 0.003))
            .zip(&nz)
            .map(|((a, b), c)| a + b + c)
            .collect();
        let lines = find_hum_lines(&x);
        let hz: Vec<f32> = lines.iter().map(|l| l.hz).collect();
        assert_eq!(lines.len(), 2, "{hz:?}");
        assert!(hz.iter().any(|f| (f - 345.0).abs() < 0.3), "{hz:?}");
        assert!(hz.iter().any(|f| (f - 690.0).abs() < 0.3), "{hz:?}");
        assert!(find_hum_lines(&nz).is_empty());
    }

    #[test]
    fn a_short_burst_is_not_hum() {
        // a whistle for 3 s of a 20 s clip is not steady
        let n = 16_000 * 20;
        let mut x = noise(n, 0.01, 5);
        for (i, v) in tone(1000.0, 48_000, 0.05).into_iter().enumerate() {
            x[100_000 + i] += v;
        }
        assert!(find_hum_lines(&x).is_empty());
    }

    #[test]
    fn hum_is_removed_and_speech_band_tone_kept() {
        let n = 16_000 * 10;
        let mut a = Audio {
            sample_rate: 16_000,
            // the 1 kHz "voice" is on 2 s in every 8: not steady
            channels: vec![tone(345.0, n, 0.01)
                .iter()
                .zip(tone(1000.0, n, 0.01))
                .zip(noise(n, 0.002, 4))
                .enumerate()
                .map(|(i, ((a, b), c))| a + c + if (i / 16_000) % 8 < 2 { b } else { 0.0 })
                .collect()],
        };
        let o = PrepOptions {
            denoise: false,
            ..Default::default()
        };
        let p = prepare(&a, &o);
        assert_eq!(p.pcm_16k.len(), n);
        assert_eq!(p.report.hum.len(), 1);
        // amplitude at 345 Hz over the middle, and of the voice while it is on
        let mid = &p.pcm_16k[16_000..n - 16_000];
        let proj = |f: f32| {
            let (mut s, mut c) = (0f32, 0f32);
            for (i, v) in mid.iter().enumerate() {
                let ph = 2.0 * std::f32::consts::PI * f * (i + 16_000) as f32 / R;
                s += v * ph.sin();
                c += v * ph.cos();
            }
            2.0 * (s * s + c * c).sqrt() / mid.len() as f32
        };
        assert!(proj(345.0) < 0.01 * 0.05, "345 Hz left: {}", proj(345.0)); // >26 dB down
                                                                            // on 2 s of the 8 s window: a quarter of its amplitude
        assert!(
            (proj(1000.0) - 0.0025).abs() < 0.0002,
            "1 kHz: {}",
            proj(1000.0)
        );
        a.channels[0].truncate(100); // tiny input is passed through
        assert_eq!(prepare(&a, &o).pcm_16k.len(), 100);
    }

    #[test]
    fn two_mics_find_the_delay_and_reject_rub_on_one_port() {
        let n = 16_000 * 12;
        // "speech": noise bursts, mic 2 two samples late
        let src: Vec<f32> = noise(n, 0.1, 11)
            .iter()
            .enumerate()
            .map(|(i, v)| if (i / 8000) % 2 == 0 { *v } else { v * 0.05 })
            .collect();
        let mut m2 = vec![0f32; n];
        // ... and 2 dB quieter
        for (o, v) in m2[2..].iter_mut().zip(&src[..n - 2]) {
            *o = v * 0.794;
        }
        // rub: loud low-frequency thump on mic 1 only, 9-10 s
        let mut m1 = src.clone();
        for (i, v) in tone(150.0, 16_000, 0.5).into_iter().enumerate() {
            m1[9 * 16_000 + i] += v;
        }
        let a = Audio {
            sample_rate: 16_000,
            channels: vec![m1, m2],
        };
        let o = PrepOptions {
            two_mic: true,
            denoise: false,
            dehum: false,
            highpass_hz: 0.0,
            ..Default::default()
        };
        let p = prepare(&a, &o);
        let d = p.report.mic_delay_samples.unwrap();
        assert!((d - 2.0).abs() < 0.15, "delay {d}");
        // the correction is what was applied to mic 2: it is raised by 2 dB
        let g = p.report.mic_gain_db.unwrap();
        assert!((g - 2.0).abs() < 0.2, "gain {g}");
        // the rub is mostly gone: the merged second is near the plain source level
        let seg = |x: &[f32]| rms(&x[9 * 16_000 + 2000..10 * 16_000 - 2000]);
        let merged = seg(&p.pcm_16k);
        let plain = seg(&average(&a.channels));
        let clean = seg(&src);
        assert!(
            merged < 1.5 * clean,
            "merged {merged} clean {clean} plain {plain}"
        );
        assert!(plain > 3.0 * clean);
    }

    #[test]
    fn denoise_cuts_steady_noise_and_keeps_a_loud_tone() {
        let n = 16_000 * 10;
        let nz = noise(n, 0.01, 21);
        let x: Vec<f32> = nz
            .iter()
            .zip(tone(800.0, n, 0.2))
            .enumerate()
            .map(|(i, (a, b))| {
                if (4..6).contains(&(i / 16_000)) {
                    a + b
                } else {
                    *a
                }
            })
            .collect();
        let a = Audio {
            sample_rate: 16_000,
            channels: vec![x],
        };
        let o = PrepOptions {
            dehum: false,
            highpass_hz: 0.0,
            ..Default::default()
        };
        let p = prepare(&a, &o).pcm_16k;
        let quiet = rms(&p[16_000..3 * 16_000]) / rms(&nz[16_000..3 * 16_000]);
        let db = 20.0 * quiet.log10();
        // a Wiener gain on white noise settles a few dB above its floor
        assert!(db < -6.0 && db > -12.5, "noise cut {db} dB");
        let tone_kept = rms(&p[4 * 16_000 + 2000..6 * 16_000 - 2000]) / (0.2 / 2f32.sqrt());
        assert!((tone_kept - 1.0).abs() < 0.05, "tone {tone_kept}");
    }

    #[test]
    fn a_long_track_is_denoised_in_blocks_exactly_as_in_one_piece() {
        // 80 s: three blocks, the last one short; noise with a tone that comes and goes
        let n = 16_000 * 80 + 123;
        let x: Vec<f32> = noise(n, 0.02, 31)
            .iter()
            .zip(tone(700.0, n, 0.2))
            .enumerate()
            .map(|(i, (a, b))| if (i / 24_000) % 3 == 1 { a + b } else { *a })
            .collect();
        let s = Stft::new();
        let mut whole = s.forward(&x);
        denoise(&mut whole, -12.0);
        let whole = s.inverse(&whole, n);
        let blocks = denoise_long(&s, &x, -12.0);
        assert_eq!(blocks.len(), n);
        assert!(
            blocks == whole,
            "block-wise denoising differs from whole-clip"
        );
        // and a clip shorter than one noise window
        let short = &x[..3_000];
        let mut w = s.forward(short);
        denoise(&mut w, -12.0);
        assert!(denoise_long(&s, short, -12.0) == s.inverse(&w, short.len()));
        assert!(denoise_long(&s, &[], -12.0).is_empty());
    }

    #[test]
    fn filtering_in_place_matches_a_plain_two_pass_filter() {
        // reference: the padded signal in f64, forward and backward
        let x = noise(40_000, 0.2, 77);
        let f = Biquad::notch(345.0, HUM_NOTCH_BW_HZ);
        let pad = 8_000;
        let n = x.len();
        let mut buf: Vec<f64> = (1..=pad)
            .rev()
            .map(|i| 2.0 * x[0] as f64 - x[i] as f64)
            .collect();
        buf.extend(x.iter().map(|&v| v as f64));
        buf.extend((1..=pad).map(|i| 2.0 * x[n - 1] as f64 - x[n - 1 - i] as f64));
        for _ in 0..2 {
            let mut st = BiquadState::default();
            for v in buf.iter_mut() {
                *v = st.step(&f, *v);
            }
            buf.reverse();
        }
        let mut y = x.clone();
        filtfilt(&mut y, &f);
        let err = y
            .iter()
            .zip(&buf[pad..pad + n])
            .map(|(a, b)| (*a as f64 - b).abs())
            .fold(0.0, f64::max);
        assert!(err < 1e-6, "max difference {err}");
    }

    #[test]
    fn the_hum_finder_looks_at_a_bounded_number_of_segments() {
        // 40 minutes: more segments than the cap, the hum is still found
        let n = 16_000 * 60 * 40;
        let x: Vec<f32> = noise(n, 0.01, 13)
            .iter()
            .zip(tone(345.0, n, 0.004))
            .map(|(a, b)| a + b)
            .collect();
        let lines = find_hum_lines(&x);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!((lines[0].hz - 345.0).abs() < 0.3);
    }

    #[test]
    fn everything_off_is_the_old_average() {
        let a = Audio {
            sample_rate: 16_000,
            channels: vec![noise(32_000, 0.1, 1), noise(32_000, 0.1, 2)],
        };
        assert_eq!(prepare(&a, &PrepOptions::off()).pcm_16k, a.mono());
    }
}
