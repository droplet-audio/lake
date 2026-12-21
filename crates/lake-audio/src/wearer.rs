//! What the Droplet's two microphones say about where a sound came from.
//!
//! The Droplet hangs on the chest with MIC1 in its point (left channel) and
//! MIC2 37.7 mm lower (right channel). The wearer's mouth is a hand's width
//! above MIC1, almost on the line through both microphones, so the wearer's
//! voice reaches MIC1 up to ~110 µs before MIC2, is ~1.4 dB louder there
//! (near field, 1/r), and is far louder than anyone across the table. A
//! person or a TV a metre or more away arrives at both microphones almost
//! together and at the same level.
//!
//! `frames` measures, every 16 ms, the delay between the two microphones
//! (GCC-PHAT with 1/8-sample resolution), their level difference and the
//! level of the sum, over the speech band (200 Hz to 4 kHz, which also keeps
//! mains hum and room lights out).
use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

pub const RATE: u32 = 16_000;
/// Frame length and hop, samples (32 ms, 16 ms).
pub const FRAME: usize = 512;
pub const HOP: usize = 256;
/// Interpolation of the cross-correlation (1/8 sample = 7.8 µs).
const UP: usize = 8;
/// Largest physical delay is 37.7 mm / 343 m/s = 110 µs = 1.76 samples;
/// search a little wider so the peak is never clipped at the edge.
const MAX_LAG: f32 = 3.0;
const BAND_LO_HZ: f32 = 200.0;
const BAND_HI_HZ: f32 = 4_000.0;
/// Microphone spacing, metres (docs/review/audio.md in droplet-device).
pub const MIC_SPACING_M: f32 = 0.0377;

/// One 16 ms step.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Frame {
    /// Start of the frame, samples.
    pub start: usize,
    /// How much earlier MIC1 (top, left channel) hears it than MIC2, µs.
    pub lead_us: f32,
    /// MIC1 level over MIC2, dB (speech band).
    pub top_over_bottom_db: f32,
    /// Level of both microphones together, dBFS (speech band).
    pub level_db: f32,
    /// Height of the correlation peak, 0..1: low means no single direction.
    pub coherence: f32,
}

struct Plan {
    fwd: Arc<dyn Fft<f32>>,
    inv: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    lo: usize,
    hi: usize,
}

impl Plan {
    fn new() -> Plan {
        let mut p = FftPlanner::new();
        let window = (0..FRAME)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FRAME as f32).cos())
            .collect();
        let bin = RATE as f32 / FRAME as f32;
        Plan {
            fwd: p.plan_fft_forward(FRAME),
            inv: p.plan_fft_inverse(FRAME * UP),
            window,
            lo: (BAND_LO_HZ / bin).ceil() as usize,
            hi: (BAND_HI_HZ / bin).floor() as usize,
        }
    }
}

/// Measures every frame of a two-microphone recording at 16 kHz.
pub fn frames(top: &[f32], bottom: &[f32]) -> Vec<Frame> {
    let n = top.len().min(bottom.len());
    if n < FRAME {
        return Vec::new();
    }
    let plan = Plan::new();
    let mut a = vec![Complex32::default(); FRAME];
    let mut b = vec![Complex32::default(); FRAME];
    let mut cross = vec![Complex32::default(); FRAME * UP];
    let max_lag = (MAX_LAG * UP as f32).ceil() as usize;
    let mut out = Vec::with_capacity(n / HOP);
    let mut start = 0;
    while start + FRAME <= n {
        for i in 0..FRAME {
            let w = plan.window[i];
            a[i] = Complex32::new(top[start + i] * w, 0.0);
            b[i] = Complex32::new(bottom[start + i] * w, 0.0);
        }
        plan.fwd.process(&mut a);
        plan.fwd.process(&mut b);
        let (mut ea, mut eb) = (0f32, 0f32);
        cross.fill(Complex32::default());
        for k in plan.lo..=plan.hi {
            ea += a[k].norm_sqr();
            eb += b[k].norm_sqr();
            // B·A*: its inverse peaks at lag +d when MIC2 hears it d later
            let c = b[k] * a[k].conj();
            let m = c.norm();
            if m > 1e-12 {
                // positive and negative frequency, so the inverse is real
                cross[k] = c / m;
                cross[FRAME * UP - k] = (c / m).conj();
            }
        }
        plan.inv.process(&mut cross);
        // peak within ±MAX_LAG samples; lag > 0 means MIC1 leads
        let len = FRAME * UP;
        let bins = (plan.hi + 1 - plan.lo) as f32 * 2.0;
        let (mut best, mut best_v) = (0i64, f32::NEG_INFINITY);
        for l in -(max_lag as i64)..=(max_lag as i64) {
            let v = cross[l.rem_euclid(len as i64) as usize].re;
            if v > best_v {
                best_v = v;
                best = l;
            }
        }
        let lead_us = best as f32 / UP as f32 / RATE as f32 * 1e6;
        let db = |e: f32| 10.0 * (e.max(1e-20)).log10();
        // levels: normalise by the frame's window energy and FFT size so a
        // full-scale sine in band reads about 0 dBFS
        let norm = (FRAME as f32 * FRAME as f32) * 0.375 / 4.0;
        out.push(Frame {
            start,
            lead_us,
            top_over_bottom_db: db(ea) - db(eb),
            level_db: db((ea + eb) / 2.0 / norm),
            coherence: (best_v / bins).clamp(0.0, 1.0),
        });
        start += HOP;
    }
    out
}

/// Statistics of the frames of one voice.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Summary {
    pub lead_us: f32,
    pub top_over_bottom_db: f32,
    pub level_db: f32,
    pub frames: u32,
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        0.5 * (v[m - 1] + v[m])
    }
}

/// Medians over `frames` whose sample range lies inside one of `spans`
/// (start, end in samples), using only the loud, coherent frames: the top
/// 60 % by level among those within 25 dB of the loudest, so pauses between
/// words do not pull the medians towards the room.
pub fn summarise(frames: &[Frame], spans: &[(usize, usize)]) -> Summary {
    let inside: Vec<&Frame> = frames
        .iter()
        .filter(|f| {
            spans
                .iter()
                .any(|&(a, b)| f.start >= a && f.start + FRAME <= b)
        })
        .collect();
    if inside.is_empty() {
        return Summary::default();
    }
    let top = inside
        .iter()
        .map(|f| f.level_db)
        .fold(f32::NEG_INFINITY, f32::max);
    let mut loud: Vec<&Frame> = inside
        .into_iter()
        .filter(|f| f.level_db > top - 25.0 && f.coherence > 0.2)
        .collect();
    loud.sort_by(|a, b| b.level_db.total_cmp(&a.level_db));
    loud.truncate(((loud.len() as f32) * 0.6).ceil() as usize);
    if loud.is_empty() {
        return Summary::default();
    }
    let mut lead: Vec<f32> = loud.iter().map(|f| f.lead_us).collect();
    let mut ild: Vec<f32> = loud.iter().map(|f| f.top_over_bottom_db).collect();
    let mut lvl: Vec<f32> = loud.iter().map(|f| f.level_db).collect();
    Summary {
        lead_us: median(&mut lead),
        top_over_bottom_db: median(&mut ild),
        level_db: median(&mut lvl),
        frames: loud.len() as u32,
    }
}

/// Delay a signal by a fraction of a sample (windowed sinc), for tests and
/// for simulating a source position.
pub fn delay(x: &[f32], samples: f32) -> Vec<f32> {
    let taps = 32i64;
    let mut y = vec![0f32; x.len()];
    for (n, out) in y.iter_mut().enumerate() {
        let t = n as f32 - samples;
        let c = t.floor() as i64;
        let mut acc = 0f32;
        for k in (c - taps)..=(c + taps) {
            if k < 0 || k as usize >= x.len() {
                continue;
            }
            let d = t - k as f32;
            let sinc = if d.abs() < 1e-6 {
                1.0
            } else {
                (std::f32::consts::PI * d).sin() / (std::f32::consts::PI * d)
            };
            let w = 0.5 + 0.5 * (std::f32::consts::PI * d / (taps as f32 + 1.0)).cos();
            acc += x[k as usize] * sinc * w;
        }
        *out = acc;
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech-like noise: white noise through a gentle resonance.
    fn babble(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed.wrapping_mul(2_654_435_761).max(1);
        let mut y1 = 0f32;
        let mut y2 = 0f32;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let w = (s as f32 / u32::MAX as f32) - 0.5;
                let y = w + 1.6 * y1 - 0.8 * y2;
                y2 = y1;
                y1 = y;
                y * 0.05
            })
            .collect()
    }

    fn lead_of(samples_delay: f32, gain_db: f32) -> Summary {
        let src = babble(16_000, 7);
        let top = src.clone();
        let g = 10f32.powf(-gain_db / 20.0);
        let bottom: Vec<f32> = delay(&src, samples_delay).iter().map(|v| v * g).collect();
        let f = frames(&top, &bottom);
        summarise(&f, &[(0, 16_000)])
    }

    #[test]
    fn measures_the_wearer_delay_and_level() {
        // 1.6 samples = 100 µs, MIC1 1.4 dB louder
        let s = lead_of(1.6, 1.4);
        assert!((s.lead_us - 100.0).abs() < 10.0, "{s:?}");
        assert!((s.top_over_bottom_db - 1.4).abs() < 0.2, "{s:?}");
    }

    #[test]
    fn a_far_voice_arrives_together() {
        let s = lead_of(0.0, 0.0);
        assert!(s.lead_us.abs() < 10.0, "{s:?}");
        assert!(s.top_over_bottom_db.abs() < 0.2, "{s:?}");
    }

    #[test]
    fn a_voice_from_below_leads_on_the_bottom_mic() {
        let s = lead_of(-1.0, 0.0);
        assert!((s.lead_us + 62.5).abs() < 10.0, "{s:?}");
    }

    #[test]
    fn hum_does_not_steer_the_delay() {
        // a loud 345 Hz tone, identical in both mics, under a voice from above
        let n = 16_000;
        let src = babble(n, 3);
        let hum: Vec<f32> = (0..n)
            .map(|i| 0.01 * (i as f32 * 345.0 * std::f32::consts::TAU / 16_000.0).sin())
            .collect();
        let top: Vec<f32> = src.iter().zip(&hum).map(|(a, b)| a + b).collect();
        let bottom: Vec<f32> = delay(&src, 1.5)
            .iter()
            .zip(&hum)
            .map(|(a, b)| a + b)
            .collect();
        let s = summarise(&frames(&top, &bottom), &[(0, n)]);
        assert!((s.lead_us - 93.75).abs() < 15.0, "{s:?}");
    }

    #[test]
    fn level_reads_near_zero_dbfs_for_a_full_scale_tone() {
        let x: Vec<f32> = (0..4096)
            .map(|i| (i as f32 * 1000.0 * std::f32::consts::TAU / 16_000.0).sin())
            .collect();
        let f = frames(&x, &x);
        assert!((f[2].level_db).abs() < 1.5, "{:?}", f[2]);
    }
}
