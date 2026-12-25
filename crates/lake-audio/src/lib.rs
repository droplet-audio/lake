//! Audio for Lake: decode any file to PCM, resample to 16 kHz, peaks for the
//! waveform, level normalisation for the recogniser.
pub mod capture;
pub mod decode;
pub mod droplet;
pub mod peaks;
pub mod playback;
pub mod prep;
pub mod resample;
pub mod wearer;

pub use decode::{decode_file, decode_source, Audio, Source};
pub use prep::{prepare, PrepOptions, PrepReport, Prepared};

/// Sample rate every engine in Lake works at.
pub const ASR_RATE: u32 = 16_000;

/// Most gain `normalize_rms` applies (+40 dB): enough for a Droplet partner
/// at -60 dBFS, not so much that a silent take turns into loud hiss.
pub const MAX_NORMALIZE_GAIN_DB: f32 = 40.0;

/// Gain so that the RMS of `pcm` reaches `target_dbfs` (at most
/// `MAX_NORMALIZE_GAIN_DB`), then a soft limiter so nothing exceeds 1.0.
/// Returns the gain applied (linear).
///
/// The gain is not capped by the clip's peak: one knock on the case (a few
/// samples at full scale) used to hold a whole 5-minute recording at its
/// recorded level (~-38 dBFS for a Droplet), and the VAD then dropped most
/// of the quieter speech. Limiting those few samples costs the recogniser
/// nothing; leaving the rest 18 dB too quiet costs it a third of the words.
pub fn normalize_rms(pcm: &mut [f32], target_dbfs: f32) -> f32 {
    if pcm.is_empty() {
        return 1.0;
    }
    let sum: f64 = pcm.iter().map(|&x| (x as f64) * (x as f64)).sum();
    let rms = (sum / pcm.len() as f64).sqrt() as f32;
    if rms < 1e-6 {
        return 1.0;
    }
    let target = 10f32.powf(target_dbfs / 20.0);
    let gain = (target / rms).min(10f32.powf(MAX_NORMALIZE_GAIN_DB / 20.0));
    if (gain - 1.0).abs() > 1e-3 {
        for x in pcm.iter_mut() {
            *x = soft_limit(*x * gain);
        }
    }
    gain
}

/// Identity up to |x| = 0.9, then a tanh knee, held below 1.0.
fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.9;
    let a = x.abs();
    if a <= KNEE {
        return x;
    }
    let room = 1.0 - KNEE;
    (KNEE + room * ((a - KNEE) / room).tanh())
        .min(0.999)
        .copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_loud_click_does_not_hold_the_whole_clip_down() {
        // quiet speech-like tone at -40 dBFS RMS with one full-scale click
        let mut pcm: Vec<f32> = (0..160_000)
            .map(|i| 0.01414 * (i as f32 * 0.2).sin())
            .collect();
        pcm[50_000] = 1.0;
        let g = normalize_rms(&mut pcm, -20.0);
        assert!(20.0 * g.log10() > 19.0, "gain {} dB", 20.0 * g.log10());
        assert!(pcm.iter().all(|x| x.abs() < 1.0));
        let rms = (pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len() as f32).sqrt();
        assert!((20.0 * rms.log10() + 20.0).abs() < 0.5);
    }

    #[test]
    fn silence_is_not_boosted_past_the_cap() {
        let mut pcm = vec![1e-5f32; 16_000];
        let g = normalize_rms(&mut pcm, -20.0);
        assert!((20.0 * g.log10() - MAX_NORMALIZE_GAIN_DB).abs() < 0.01);
    }

    #[test]
    fn limiter_is_monotonic_and_bounded() {
        let mut last = 0.0;
        for i in 0..400 {
            let y = soft_limit(i as f32 * 0.01);
            assert!(y >= last && y < 1.0);
            last = y;
        }
        assert_eq!(soft_limit(0.5), 0.5);
        assert_eq!(soft_limit(-3.0), -soft_limit(3.0));
    }
}
