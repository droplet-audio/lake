//! Audio for Lake: decode any file to PCM, resample to 16 kHz, peaks for the
//! waveform, level normalisation for the recogniser.
pub mod capture;
pub mod decode;
pub mod droplet;
pub mod peaks;
pub mod resample;

pub use decode::{decode_file, Audio};

/// Sample rate every engine in Lake works at.
pub const ASR_RATE: u32 = 16_000;

/// Gain so that the RMS of `pcm` reaches `target_dbfs`, limited so no sample
/// exceeds 0.99. Returns the gain applied (linear).
pub fn normalize_rms(pcm: &mut [f32], target_dbfs: f32) -> f32 {
    if pcm.is_empty() {
        return 1.0;
    }
    let (mut sum, mut peak) = (0.0f64, 0.0f32);
    for &x in pcm.iter() {
        sum += (x as f64) * (x as f64);
        peak = peak.max(x.abs());
    }
    let rms = (sum / pcm.len() as f64).sqrt() as f32;
    if rms < 1e-6 || peak < 1e-6 {
        return 1.0;
    }
    let target = 10f32.powf(target_dbfs / 20.0);
    let gain = (target / rms).min(0.99 / peak);
    if (gain - 1.0).abs() > 1e-3 {
        for x in pcm.iter_mut() {
            *x *= gain;
        }
    }
    gain
}
