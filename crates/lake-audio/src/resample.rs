//! Polyphase windowed-sinc resampler for rational ratios (what audio files
//! have: 8, 11.025, 16, 22.05, 24, 32, 44.1, 48, 88.2, 96 kHz to 16 kHz).
//! Quality is set by the Blackman window and 24 zero crossings per side at
//! the lower of the two rates, enough for speech recognition.

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    }
}

/// Resample `input` from `from` Hz to `to` Hz.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let g = gcd(from, to);
    let up = (to / g) as usize; // L
    let down = (from / g) as usize; // M
    let ratio = to as f64 / from as f64;
    // cutoff as a fraction of the input sample rate; keep 5 % guard band
    let cutoff = 0.5 * ratio.min(1.0) * 0.95;
    let zero_crossings = 24.0;
    let half = (zero_crossings / ratio.min(1.0)).ceil() as isize; // taps per side in input samples
    let taps = (2 * half + 1) as usize;
    let out_len = (input.len() as f64 * ratio).floor() as usize;

    // Phase table: for output i, input position = i * M / L; the fractional
    // part cycles through L values when L is small enough to tabulate.
    let tabulate = up <= 4096;
    let make_filter = |frac: f64| -> Vec<f32> {
        let mut h = Vec::with_capacity(taps);
        let mut sum = 0.0f64;
        for k in -half..=half {
            let x = k as f64 - frac; // distance from the ideal sample point
            let w = if x.abs() > half as f64 {
                0.0
            } else {
                let t = x / half as f64;
                0.42 + 0.5 * (std::f64::consts::PI * t).cos()
                    + 0.08 * (2.0 * std::f64::consts::PI * t).cos()
            };
            let v = 2.0 * cutoff * sinc(2.0 * cutoff * x) * w;
            sum += v;
            h.push(v);
        }
        let norm = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
        h.into_iter().map(|v| (v * norm) as f32).collect()
    };
    let table: Vec<Vec<f32>> = if tabulate {
        (0..up).map(|p| make_filter(p as f64 / up as f64)).collect()
    } else {
        Vec::new()
    };

    let n = input.len() as isize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let num = i * down; // position = num / up input samples
        let base = (num / up) as isize;
        let phase = num % up;
        let filter;
        let h: &[f32] = if tabulate {
            &table[phase]
        } else {
            filter = make_filter(phase as f64 / up as f64);
            &filter
        };
        let mut acc = 0.0f32;
        let start = base - half;
        for (j, &c) in h.iter().enumerate() {
            let idx = start + j as isize;
            if idx >= 0 && idx < n {
                acc += input[idx as usize] * c;
            }
        }
        out.push(acc);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_survives_48k_to_16k() {
        let from = 48_000;
        let n = from as usize; // 1 s
        let input: Vec<f32> = (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * 440.0 * i as f64 / from as f64).sin() as f32)
            .collect();
        let out = resample(&input, from, 16_000);
        assert_eq!(out.len(), 16_000);
        // amplitude kept within 5 % away from the edges
        let peak = out[2000..14_000].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 1.0).abs() < 0.05, "peak {peak}");
        // zero crossings of a 440 Hz tone over 0.75 s: about 660
        let zc = out[2000..14_000]
            .windows(2)
            .filter(|w| (w[0] >= 0.0) != (w[1] >= 0.0))
            .count();
        assert!((zc as i64 - 660).abs() < 6, "zero crossings {zc}");
    }

    #[test]
    fn upsample_length() {
        let input = vec![0.5f32; 8000];
        let out = resample(&input, 8000, 16_000);
        assert_eq!(out.len(), 16_000);
        assert!((out[8000] - 0.5).abs() < 0.01);
    }
}
