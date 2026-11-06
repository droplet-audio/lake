//! Waveform peaks for the UI: (min, max) per bucket.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Peaks {
    pub buckets: usize,
    pub duration_ms: u64,
    /// `[min, max]` per bucket, in -1..1 rounded to 3 decimals.
    pub values: Vec<[f32; 2]>,
}

pub fn peaks(mono: &[f32], sample_rate: u32, buckets: usize) -> Peaks {
    let buckets = buckets.max(1);
    let mut values = Vec::with_capacity(buckets);
    if mono.is_empty() {
        return Peaks {
            buckets,
            duration_ms: 0,
            values,
        };
    }
    let per = (mono.len() as f64 / buckets as f64).max(1.0);
    for b in 0..buckets {
        let start = (b as f64 * per) as usize;
        let end = (((b + 1) as f64 * per) as usize).min(mono.len());
        if start >= end {
            values.push([0.0, 0.0]);
            continue;
        }
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for &v in &mono[start..end] {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        values.push([
            (lo * 1000.0).round() / 1000.0,
            (hi * 1000.0).round() / 1000.0,
        ]);
    }
    let duration_ms = if sample_rate > 0 {
        mono.len() as u64 * 1000 / sample_rate as u64
    } else {
        0
    };
    Peaks {
        buckets,
        duration_ms,
        values,
    }
}
