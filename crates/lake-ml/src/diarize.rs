//! Speaker diarization: who speaks when.
//!
//! 1. pyannote segmentation 3.0 (MIT) looks at 10 s windows, one second
//!    apart, and marks for every 17 ms frame which of up to three local
//!    voices is speaking, overlaps included.
//! 2. WeSpeaker ResNet34-LM (CC-BY-4.0) turns each local voice of every
//!    second window into a voice print, from the frames where it speaks alone.
//! 3. Agglomerative clustering (centroid linkage) groups the prints into
//!    voices; tiny clusters are folded into the nearest big one.
//! 4. Each window's local voices are matched to the clusters (no two to the
//!    same one) and the windows are stacked back up, frame by frame, keeping
//!    as many voices active as the segmentation counted.
//!
//! This is the pyannote 3.1 recipe, measured in docs/SPEAKERS.md: 9.4 % DER
//! (no collar, overlap scored) on 171 min of AMI and VoxConverse audio.
//! sherpa-onnx's own diarizer (same models, different clustering and no
//! constrained assignment) scored far worse, so Lake does its own.
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use lake_core::speakers::{Diarization, Diarizer, Turn, Voice};
use sherpa_onnx::{SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig};

use crate::models::ModelSpec;
use crate::ort;

pub const RATE: usize = 16_000;
/// Segmentation window and hop, samples.
const WIN: usize = 160_000;
const HOP: usize = 16_000;
/// Segmentation frame hop and receptive field, samples (SincNet front end).
const FRAME: usize = 270;
const FIELD: usize = 991;
const LOCAL: usize = 3;
/// Powerset classes of segmentation 3.0: none, 1, 2, 3, 1+2, 1+3, 2+3.
const POWERSET: [[bool; LOCAL]; 7] = [
    [false, false, false],
    [true, false, false],
    [false, true, false],
    [false, false, true],
    [true, true, false],
    [true, false, true],
    [false, true, true],
];
/// Least speech a voice print is made from, samples (0.4 s).
const MIN_PRINT: usize = 6_400;
/// Centroid-linkage cut on unit voice prints (euclidean). Tuned on the
/// evaluation set: 0.75 to 0.80 are within 0.3 % DER of each other.
pub const CLUSTER_THRESHOLD: f32 = 0.80;
const BATCH: usize = 16;
/// How alike two voices of one clip must be, as a fraction of what one
/// person's two prints would be (`Options::merge`). Measured in
/// docs/SPEAKERS.md: lower joins different people in short clips, higher
/// leaves one person split in two.
pub const SAME_VOICE: f32 = 0.80;
/// A window's local voice that the one-to-one rule sends to a cluster
/// stays there only if it is at least `FORCED_SHARE` as alike as that
/// cluster's own voice would be (`speakers::reliability` of the speech in
/// the window's print; 0.55 is where same and different people err equally
/// on AMI), or its best cluster is no more than `FORCED_GAP` better. See
/// `reconstruct`.
const FORCED_SHARE: f32 = 0.55;
const FORCED_GAP: f32 = 0.15;

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Print every n-th window (1 = every window). 2 is as accurate as 1 on
    /// the evaluation set at half the cost.
    pub print_every: usize,
    pub threshold: f32,
    /// Merge a voice's turns separated by less than this, seconds.
    pub min_gap_s: f32,
    /// Two voices of a clip are one person when their prints are at least
    /// this fraction as alike as one person's prints of that much speech
    /// are expected to be (`speakers::expected_alike`). 0 turns it off.
    pub merge: f32,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            print_every: 2,
            threshold: CLUSTER_THRESHOLD,
            min_gap_s: 0.0,
            merge: SAME_VOICE,
        }
    }
}

/// This diarizer's name in `speakers.json`. Memories labelled under another
/// name are labelled again (`pipeline::labelled_by`): raise the number when
/// the labels it gives change.
pub const ENGINE: &str = "lake-pyannote-2";

/// The models speaker labels need, by manifest id.
pub const SEGMENTATION_MODEL: &str = "pyannote-segmentation-3.0";
pub const EMBEDDING_MODEL: &str = "wespeaker-resnet34-lm";
pub const MODELS: [&str; 2] = [SEGMENTATION_MODEL, EMBEDDING_MODEL];

/// Loads the diarizer from the library's models folder; an error names the
/// models still to download.
pub fn load(mm: &crate::ModelManager, threads: usize) -> Result<PyannoteDiarizer> {
    let missing: Vec<&str> = MODELS
        .iter()
        .copied()
        .filter(|id| !mm.installed(id))
        .collect();
    if !missing.is_empty() {
        bail!("speaker models not downloaded: {}", missing.join(", "));
    }
    let spec = |id: &str| {
        mm.spec(id)
            .cloned()
            .ok_or_else(|| anyhow!("model {id} is not in the manifest"))
    };
    PyannoteDiarizer::load(
        &spec(SEGMENTATION_MODEL)?,
        &mm.path(SEGMENTATION_MODEL),
        &spec(EMBEDDING_MODEL)?,
        &mm.path(EMBEDDING_MODEL),
        threads,
    )
}

pub struct PyannoteDiarizer {
    seg: ort::Session,
    emb: SpeakerEmbeddingExtractor,
    model: String,
    threads: usize,
    pub options: Options,
}

impl PyannoteDiarizer {
    /// `seg_dir` / `emb_dir` are the installed model folders.
    pub fn load(
        seg: &ModelSpec,
        seg_dir: &Path,
        emb: &ModelSpec,
        emb_dir: &Path,
        threads: usize,
    ) -> Result<Self> {
        let threads = if threads == 0 {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(1, 8)
        } else {
            threads
        };
        let seg_file = seg_dir.join(
            seg.files
                .get("model")
                .ok_or_else(|| anyhow!("model {} has no 'model' file", seg.id))?,
        );
        let emb_file = emb_dir.join(
            emb.files
                .get("model")
                .ok_or_else(|| anyhow!("model {} has no 'model' file", emb.id))?,
        );
        let bytes =
            std::fs::read(&seg_file).with_context(|| format!("read {}", seg_file.display()))?;
        let session = ort::Session::new(&bytes, "x", "y", threads)
            .with_context(|| format!("load {}", seg_file.display()))?;
        if !emb_file.exists() {
            bail!("model file missing: {}", emb_file.display());
        }
        let extractor = SpeakerEmbeddingExtractor::create(&SpeakerEmbeddingExtractorConfig {
            model: Some(emb_file.to_string_lossy().into_owned()),
            num_threads: 1,
            debug: false,
            provider: Some("cpu".into()),
        })
        .ok_or_else(|| anyhow!("sherpa-onnx could not load {}", emb_file.display()))?;
        Ok(PyannoteDiarizer {
            seg: session,
            emb: extractor,
            model: format!("{}+{}", seg.id, emb.id),
            threads,
            options: Options::default(),
        })
    }

    /// Window starts, samples: one per second, the last aligned to the end.
    fn starts(n: usize) -> Vec<usize> {
        if n <= WIN {
            return vec![0];
        }
        let mut v: Vec<usize> = (0..=(n - WIN)).step_by(HOP).collect();
        if v.last().map(|&s| s + WIN < n).unwrap_or(true) {
            v.push(n - WIN);
        }
        v
    }

    /// Frame activity of every window: `act[c][f]` = local voices speaking.
    fn segment(
        &self,
        pcm: &[f32],
        starts: &[usize],
        progress: &mut dyn FnMut(f32),
    ) -> Result<(Vec<Vec<[bool; LOCAL]>>, usize)> {
        let mut act = Vec::with_capacity(starts.len());
        let mut frames = 0;
        let mut buf = vec![0f32; BATCH * WIN];
        for (b, batch) in starts.chunks(BATCH).enumerate() {
            buf[..batch.len() * WIN].fill(0.0);
            for (i, &s) in batch.iter().enumerate() {
                let end = (s + WIN).min(pcm.len());
                buf[i * WIN..i * WIN + (end - s)].copy_from_slice(&pcm[s..end]);
            }
            let (y, dims) = self.seg.run(
                &buf[..batch.len() * WIN],
                &[batch.len() as i64, 1, WIN as i64],
            )?;
            if dims.len() != 3 || dims[2] != POWERSET.len() as i64 {
                bail!("segmentation model gave shape {dims:?}");
            }
            frames = dims[1] as usize;
            for i in 0..batch.len() {
                let mut a = Vec::with_capacity(frames);
                for f in 0..frames {
                    let row = &y[(i * frames + f) * 7..(i * frames + f + 1) * 7];
                    let best = row
                        .iter()
                        .enumerate()
                        .max_by(|a, b| a.1.total_cmp(b.1))
                        .map(|(k, _)| k)
                        .unwrap_or(0);
                    a.push(POWERSET[best]);
                }
                act.push(a);
            }
            progress(((b + 1) * BATCH).min(starts.len()) as f32 / starts.len() as f32);
        }
        Ok((act, frames))
    }

    fn embed(&self, samples: &[f32]) -> Result<Vec<f32>> {
        let stream = self
            .emb
            .create_stream()
            .ok_or_else(|| anyhow!("could not create an embedding stream"))?;
        stream.accept_waveform(RATE as i32, samples);
        stream.input_finished();
        let mut e = self
            .emb
            .compute(&stream)
            .ok_or_else(|| anyhow!("voice print failed"))?;
        lake_core::speakers::normalize(&mut e);
        Ok(e)
    }

    /// Diarization with the steps' timings (for `lake speakers --bench`).
    pub fn run(
        &self,
        pcm: &[f32],
        progress: &mut dyn FnMut(f32),
    ) -> Result<(Diarization, [f32; 3])> {
        let t0 = std::time::Instant::now();
        let n = pcm.len();
        if n < MIN_PRINT {
            return Ok((Diarization::default(), [0.0; 3]));
        }
        let starts = Self::starts(n);
        let (act, frames) = self.segment(pcm, &starts, &mut |f| progress(0.3 * f))?;
        let t_seg = t0.elapsed().as_secs_f32();

        // which (window, local voice) gets a print, and from which samples
        let every = self.options.print_every.max(1);
        let mut jobs: Vec<(usize, usize, Vec<f32>)> = Vec::new();
        for (c, &st) in starts.iter().enumerate() {
            if c % every != 0 {
                continue;
            }
            let chunk = &pcm[st..(st + WIN).min(n)];
            for k in 0..LOCAL {
                let alone: Vec<bool> = act[c]
                    .iter()
                    .map(|a| a[k] && a.iter().filter(|x| **x).count() == 1)
                    .collect();
                let any: Vec<bool> = act[c].iter().map(|a| a[k]).collect();
                let n_alone = alone.iter().filter(|x| **x).count();
                let mask = if n_alone * FRAME >= MIN_PRINT {
                    &alone
                } else {
                    &any
                };
                if mask.iter().filter(|x| **x).count() * FRAME < MIN_PRINT {
                    continue;
                }
                let mut keep = vec![false; chunk.len()];
                for (f, &on) in mask.iter().enumerate() {
                    if on {
                        let a = f * FRAME;
                        let b = (a + FRAME + (FIELD - FRAME) / 2).min(chunk.len());
                        if a < b {
                            keep[a..b].fill(true);
                        }
                    }
                }
                let x: Vec<f32> = chunk
                    .iter()
                    .zip(&keep)
                    .filter(|(_, k)| **k)
                    .map(|(v, _)| *v)
                    .collect();
                if x.len() >= MIN_PRINT {
                    jobs.push((c, k, x));
                }
            }
        }
        let prints = self.embed_all(&jobs, &mut |f| progress(0.3 + 0.65 * f))?;
        let t_emb = t0.elapsed().as_secs_f32() - t_seg;
        if prints.is_empty() {
            progress(1.0);
            return Ok((Diarization::default(), [t_seg, t_emb, 0.0]));
        }
        let labels = cluster(
            &prints,
            self.options.threshold,
            min_cluster_size(every, prints.len()),
        );
        let keys: Vec<(usize, usize)> = jobs.iter().map(|(c, k, _)| (*c, *k)).collect();
        // speech in each window print
        let seconds: Vec<f32> = jobs
            .iter()
            .map(|(_, _, x)| x.len() as f32 / RATE as f32)
            .collect();
        let mut labels = labels;
        let d = loop {
            let fr = reconstruct(&starts, &act, frames, &keys, &prints, &seconds, &labels, n);
            let d = fr.diarization(self.options.min_gap_s);
            // Two "voices" whose prints are as alike as one person's would
            // be, given how much speech each print is made of, are one
            // person: the windows' prints of a short or lively clip (a few
            // words each, a shout, a hummed tune) are too rough to tell.
            if let Some((a, b)) = most_alike_pair(&d.voices, self.options.merge) {
                join(&mut labels, a, b);
                continue;
            }
            // A "voice" that ends up with less than a second of speech in
            // the whole clip is not a person worth a name (on real Droplet
            // clips these were slivers of someone else's turn): its prints
            // go to the voice they are most like, and the clip is rebuilt.
            match fold_briefest(&mut labels, &d.voices) {
                true => continue,
                false => break d,
            }
        };
        let t_rest = t0.elapsed().as_secs_f32() - t_seg - t_emb;
        progress(1.0);
        Ok((d, [t_seg, t_emb, t_rest]))
    }

    /// Prints for all jobs, spread over the worker threads (one ONNX thread
    /// each: a 10 s print is too small to split well).
    fn embed_all(
        &self,
        jobs: &[(usize, usize, Vec<f32>)],
        progress: &mut dyn FnMut(f32),
    ) -> Result<Vec<Vec<f32>>> {
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        let workers = self.threads.min(jobs.len()).max(1);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::atomic::AtomicUsize::new(0);
        let mut out: Vec<Option<Result<Vec<f32>>>> = (0..jobs.len()).map(|_| None).collect();
        let slots: Vec<std::sync::Mutex<Option<Result<Vec<f32>>>>> = (0..jobs.len())
            .map(|_| std::sync::Mutex::new(None))
            .collect();
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= jobs.len() {
                        break;
                    }
                    let r = self.embed(&jobs[i].2);
                    *slots[i].lock().unwrap() = Some(r);
                    done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                });
            }
            // report from this thread while the workers run
            loop {
                let d = done.load(std::sync::atomic::Ordering::Relaxed);
                progress(d as f32 / jobs.len() as f32);
                if d >= jobs.len() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        for (o, s) in out.iter_mut().zip(slots) {
            *o = s.into_inner().unwrap();
        }
        out.into_iter()
            .map(|r| r.unwrap_or_else(|| Err(anyhow!("voice print missing"))))
            .collect()
    }
}

impl Diarizer for PyannoteDiarizer {
    fn id(&self) -> &str {
        ENGINE
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn diarize(&self, pcm: &[f32], progress: &mut dyn FnMut(f32)) -> Result<Diarization> {
        self.run(pcm, progress).map(|(d, _)| d)
    }

    fn print(&self, pcm: &[f32]) -> Result<Vec<f32>> {
        self.embed(pcm)
    }
}

/// Fewest prints a cluster needs to count as a voice of its own: 12 windows'
/// worth (as pyannote), but never more than a tenth of all the prints (also
/// as pyannote), so a short clip, which has only a handful of prints, can
/// still hold two people. Without the second rule every clip under about
/// 20 s came out as one speaker.
fn min_cluster_size(print_every: usize, prints: usize) -> usize {
    let by_windows = (12 / print_every.max(1)).max(2);
    let by_share = ((prints as f32 * 0.1).round() as usize).max(1);
    by_windows.min(by_share)
}

/// Least speech a voice must have in a clip to stand as a speaker, ms.
const MIN_VOICE_MS: u64 = 1_000;

/// If a voice spoke for less than `MIN_VOICE_MS` and there is another one,
/// relabels the briefest such voice's prints as the voice it is most like
/// (cosine of the mean prints) and closes the gap in the numbering. True if
/// it did.
fn fold_briefest(labels: &mut [usize], voices: &[Voice]) -> bool {
    if voices.len() < 2 {
        return false;
    }
    let Some((gone, _)) = voices
        .iter()
        .enumerate()
        .filter(|(_, v)| v.talk_ms < MIN_VOICE_MS)
        .min_by_key(|(_, v)| v.talk_ms)
    else {
        return false;
    };
    let into = voices
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != gone)
        .map(|(i, v)| {
            (
                i,
                lake_core::speakers::cosine(&v.print, &voices[gone].print),
            )
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
        .unwrap_or(0);
    for l in labels.iter_mut() {
        if *l == gone {
            *l = into;
        }
        if *l > gone {
            *l -= 1;
        }
    }
    true
}

fn dist2(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
}

/// Centroid-linkage agglomerative clustering of unit vectors, cut at
/// `threshold` (euclidean distance between cluster means), then clusters
/// smaller than `min_size` folded into the nearest big one (cosine to its
/// mean). Labels are 0..k in order of first appearance.
pub fn cluster(x: &[Vec<f32>], threshold: f32, min_size: usize) -> Vec<usize> {
    let n = x.len();
    if n <= 1 {
        return vec![0; n];
    }
    // cluster means and sizes; squared distances between live clusters
    let mut mean: Vec<Vec<f32>> = x.to_vec();
    let mut size = vec![1usize; n];
    let mut alive = vec![true; n];
    let mut d = vec![0f32; n * n];
    for i in 0..n {
        for j in i + 1..n {
            let v = dist2(&x[i], &x[j]);
            d[i * n + j] = v;
            d[j * n + i] = v;
        }
    }
    // nearest live neighbour of each live cluster
    let nearest = |i: usize, d: &[f32], alive: &[bool]| -> (usize, f32) {
        let mut best = (usize::MAX, f32::INFINITY);
        for j in 0..n {
            if j != i && alive[j] && d[i * n + j] < best.1 {
                best = (j, d[i * n + j]);
            }
        }
        best
    };
    let mut nn: Vec<(usize, f32)> = (0..n).map(|i| nearest(i, &d, &alive)).collect();
    let mut member: Vec<usize> = (0..n).collect();
    let t2 = threshold * threshold;
    for _ in 0..n - 1 {
        let (i, &(j, dij)) = match nn
            .iter()
            .enumerate()
            .filter(|(i, _)| alive[*i])
            .min_by(|a, b| a.1 .1.total_cmp(&b.1 .1))
        {
            Some(v) => v,
            None => break,
        };
        if dij > t2 || j == usize::MAX {
            break;
        }
        let (ni, nj) = (size[i] as f32, size[j] as f32);
        // merge j into i (Lance-Williams update for centroid linkage)
        for k in 0..n {
            if !alive[k] || k == i || k == j {
                continue;
            }
            let v = (ni * d[k * n + i] + nj * d[k * n + j]) / (ni + nj)
                - ni * nj * dij / ((ni + nj) * (ni + nj));
            let v = v.max(0.0);
            d[k * n + i] = v;
            d[i * n + k] = v;
        }
        let mj = std::mem::take(&mut mean[j]);
        for (a, b) in mean[i].iter_mut().zip(&mj) {
            *a = (*a * ni + b * nj) / (ni + nj);
        }
        size[i] += size[j];
        alive[j] = false;
        for m in member.iter_mut() {
            if *m == j {
                *m = i;
            }
        }
        nn[i] = nearest(i, &d, &alive);
        for k in 0..n {
            if !alive[k] || k == i {
                continue;
            }
            if nn[k].0 == i || nn[k].0 == j {
                nn[k] = nearest(k, &d, &alive);
            } else if d[k * n + i] < nn[k].1 {
                nn[k] = (i, d[k * n + i]);
            }
        }
    }
    // fold small clusters into the nearest big one
    let roots: Vec<usize> = (0..n).filter(|&i| alive[i]).collect();
    let mut big: Vec<usize> = roots
        .iter()
        .copied()
        .filter(|&r| size[r] >= min_size)
        .collect();
    if big.is_empty() {
        big = vec![*roots.iter().max_by_key(|&&r| size[r]).unwrap()];
    }
    let unit = |v: &[f32]| {
        let mut v = v.to_vec();
        lake_core::speakers::normalize(&mut v);
        v
    };
    let centroids: Vec<Vec<f32>> = big.iter().map(|&r| unit(&mean[r])).collect();
    let mut out = vec![0usize; n];
    for p in 0..n {
        let r = member[p];
        out[p] = if big.contains(&r) {
            r
        } else {
            let u = unit(&x[p]);
            centroids
                .iter()
                .enumerate()
                .map(|(i, c)| (i, c.iter().zip(&u).map(|(a, b)| a * b).sum::<f32>()))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| big[i])
                .unwrap()
        };
    }
    // relabel 0..k by first appearance
    let mut seen: Vec<usize> = Vec::new();
    for o in out.iter_mut() {
        let l = match seen.iter().position(|&s| s == *o) {
            Some(l) => l,
            None => {
                seen.push(*o);
                seen.len() - 1
            }
        };
        *o = l;
    }
    out
}

/// Best one-to-one assignment of a window's local voices (rows) to clusters
/// (columns) by similarity; ≤ 3 rows, so an exhaustive search is exact.
fn assign(sim: &[Vec<f32>]) -> Vec<usize> {
    let rows = sim.len();
    let cols = sim.first().map(|r| r.len()).unwrap_or(0);
    let mut best = (f32::NEG_INFINITY, vec![0; rows]);
    let mut cur = vec![0usize; rows];
    fn go(
        r: usize,
        sim: &[Vec<f32>],
        cols: usize,
        cur: &mut Vec<usize>,
        acc: f32,
        best: &mut (f32, Vec<usize>),
    ) {
        if r == sim.len() {
            if acc > best.0 {
                *best = (acc, cur.clone());
            }
            return;
        }
        for c in 0..cols {
            if cur[..r].contains(&c) {
                continue;
            }
            cur[r] = c;
            go(r + 1, sim, cols, cur, acc + sim[r][c], best);
        }
    }
    if rows <= cols {
        go(0, sim, cols, &mut cur, 0.0, &mut best);
        best.1
    } else {
        // more local voices than clusters: each takes its best cluster
        sim.iter()
            .map(|r| {
                r.iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            })
            .collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn reconstruct(
    starts: &[usize],
    act: &[Vec<[bool; LOCAL]>],
    frames: usize,
    keys: &[(usize, usize)],
    prints: &[Vec<f32>],
    seconds: &[f32],
    labels: &[usize],
    n: usize,
) -> Frames {
    let k = labels.iter().max().map(|m| m + 1).unwrap_or(0);
    let dim = prints[0].len();
    let mut centroid = vec![vec![0f32; dim]; k];
    let mut count = vec![0usize; k];
    for (p, &l) in prints.iter().zip(labels) {
        for (c, v) in centroid[l].iter_mut().zip(p) {
            *c += v;
        }
        count[l] += 1;
    }
    for c in centroid.iter_mut() {
        lake_core::speakers::normalize(c);
    }
    let total = if n > FIELD {
        (n - FIELD) / FRAME + 2
    } else {
        1
    };
    let mut score = vec![0f32; total * k];
    let mut cover = vec![0f32; total];
    let mut speaking = vec![0f32; total];
    let mut by_chunk: Vec<Vec<(usize, usize)>> = vec![Vec::new(); starts.len()];
    for (j, &(c, l)) in keys.iter().enumerate() {
        by_chunk[c].push((l, j));
    }
    for (c, &st) in starts.iter().enumerate() {
        let f0 = st / FRAME;
        let f1 = (f0 + frames).min(total);
        for f in f0..f1 {
            cover[f] += 1.0;
            speaking[f] += act[c][f - f0].iter().filter(|x| **x).count() as f32;
        }
        let items = &by_chunk[c];
        if items.is_empty() {
            continue;
        }
        let sim: Vec<Vec<f32>> = items
            .iter()
            .map(|&(_, j)| {
                centroid
                    .iter()
                    .map(|c| c.iter().zip(&prints[j]).map(|(a, b)| a * b).sum())
                    .collect()
            })
            .collect();
        let mut to = assign(&sim);
        // One to one is right when the clusters are people. When one
        // cluster holds several (the actors of a film on the television
        // came out as one voice on a real clip), the second of them in a
        // window was pushed onto whoever was left, and film lines carried
        // the wearer's name. So a local voice sent to a cluster it is too
        // unlike to be (for the speech its print is made of), with a far
        // better one taken, goes to that one after all.
        for ((row, cl), &(_, j)) in sim.iter().zip(to.iter_mut()).zip(items) {
            let best = (0..row.len())
                .max_by(|&a, &b| row[a].total_cmp(&row[b]))
                .unwrap_or(*cl);
            let could_be = FORCED_SHARE * lake_core::speakers::reliability(seconds[j]).sqrt();
            if row[*cl] < could_be && row[best] - row[*cl] > FORCED_GAP {
                *cl = best;
            }
        }
        for (&(local, _), &cl) in items.iter().zip(&to) {
            for f in f0..f1 {
                if act[c][f - f0][local] {
                    score[f * k + cl] += 1.0;
                }
            }
        }
    }
    let mut on = vec![false; total * k];
    let mut order: Vec<usize> = (0..k).collect();
    for f in 0..total {
        let cv = cover[f].max(1.0);
        let want = (speaking[f] / cv).round() as usize;
        if want == 0 {
            continue;
        }
        order.sort_by(|a, b| score[f * k + b].total_cmp(&score[f * k + a]));
        for &cl in order.iter().take(want.min(k)) {
            if score[f * k + cl] > 0.0 {
                on[f * k + cl] = true;
            }
        }
    }
    Frames {
        on,
        voices: k,
        centroid,
    }
}

/// Which voices speak in every 17 ms frame of the clip.
struct Frames {
    /// `on[frame * voices + voice]`.
    on: Vec<bool>,
    voices: usize,
    /// Mean of each voice's window prints, unit length.
    centroid: Vec<Vec<f32>>,
}

/// Start of frame `f`, ms.
fn frame_ms(f: usize) -> u32 {
    (((f * FRAME + FIELD / 2) as f64 - FRAME as f64 / 2.0).max(0.0) * 1000.0 / RATE as f64) as u32
}

impl Frames {
    fn total(&self) -> usize {
        self.on.len().checked_div(self.voices).unwrap_or(0)
    }

    /// Seconds of speech behind a voice's print: where it speaks alone
    /// (anywhere it speaks if that is under `MIN_PRINT`), as the window
    /// prints are made.
    fn own_seconds(&self, voice: usize) -> f32 {
        let k = self.voices;
        let count = |alone: bool| -> usize {
            (0..self.total())
                .filter(|&f| {
                    self.on[f * k + voice]
                        && (!alone || (0..k).all(|o| o == voice || !self.on[f * k + o]))
                })
                .count()
        };
        let mut frames = count(true);
        if frames * FRAME < MIN_PRINT {
            frames = count(false);
        }
        (frames * FRAME) as f32 / RATE as f32
    }

    /// Frames to turns; each voice's print is the mean of its window
    /// prints.
    fn diarization(&self, min_gap_s: f32) -> Diarization {
        let (k, total, on) = (self.voices, self.total(), &self.on);
        let to_ms = frame_ms;
        let gap = (min_gap_s * 1000.0) as u32;
        let mut turns: Vec<Turn> = Vec::new();
        let mut talk = vec![0u64; k];
        for cl in 0..k {
            let mut f = 0;
            let mut last: Option<usize> = None;
            while f < total {
                if !on[f * k + cl] {
                    f += 1;
                    continue;
                }
                let a = f;
                while f < total && on[f * k + cl] {
                    f += 1;
                }
                let (s, e) = (to_ms(a), to_ms(f));
                match last {
                    Some(i) if s.saturating_sub(turns[i].end_ms) <= gap => turns[i].end_ms = e,
                    _ => {
                        turns.push(Turn {
                            start_ms: s,
                            end_ms: e,
                            voice: cl,
                        });
                        last = Some(turns.len() - 1);
                    }
                }
            }
        }
        turns.sort_by_key(|t| (t.start_ms, t.voice));
        for t in &turns {
            talk[t.voice] += (t.end_ms - t.start_ms) as u64;
        }
        let voices = self
            .centroid
            .iter()
            .zip(talk)
            .enumerate()
            .map(|(v, (print, talk_ms))| Voice {
                print: print.clone(),
                talk_ms,
                print_s: self.own_seconds(v),
            })
            .collect();
        Diarization { turns, voices }
    }
}

/// The two voices of a clip most surely one person, if any are: the cosine
/// of their prints against `same` times what one person's two prints of
/// that much speech are expected to give.
fn most_alike_pair(voices: &[Voice], same: f32) -> Option<(usize, usize)> {
    if same <= 0.0 {
        return None;
    }
    let mut best: Option<(f32, usize, usize)> = None;
    for a in 0..voices.len() {
        for b in a + 1..voices.len() {
            let alike = lake_core::speakers::cosine(&voices[a].print, &voices[b].print);
            let need =
                same * lake_core::speakers::expected_alike(voices[a].print_s, voices[b].print_s);
            let over = alike - need;
            if over >= 0.0 && best.map(|(o, _, _)| over > o).unwrap_or(true) {
                best = Some((over, a, b));
            }
        }
    }
    best.map(|(_, a, b)| (a, b))
}

/// Relabels voice `b`'s prints as voice `a` (`a < b`) and closes the gap in
/// the numbering.
fn join(labels: &mut [usize], a: usize, b: usize) {
    for l in labels.iter_mut() {
        if *l == b {
            *l = a;
        } else if *l > b {
            *l -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: Vec<f32>) -> Vec<f32> {
        let mut v = v;
        lake_core::speakers::normalize(&mut v);
        v
    }

    #[test]
    fn windows_cover_the_whole_clip() {
        assert_eq!(PyannoteDiarizer::starts(50_000), vec![0]);
        let s = PyannoteDiarizer::starts(200_000);
        assert_eq!(s.first(), Some(&0));
        assert_eq!(*s.last().unwrap() + WIN, 200_000);
        assert!(s.windows(2).all(|w| w[1] - w[0] <= HOP));
    }

    #[test]
    fn a_sliver_of_a_voice_is_folded_into_the_one_it_is_most_like() {
        let voice = |print: Vec<f32>, talk_ms: u64| Voice {
            print: unit(print),
            talk_ms,
            print_s: talk_ms as f32 / 1000.0,
        };
        let voices = [
            voice(vec![1.0, 0.0], 8_000),
            voice(vec![0.1, 1.0], 300),
            voice(vec![0.0, 1.0], 5_000),
            voice(vec![1.0, 0.2], 700),
        ];
        // prints of voices 0, 1, 2, 3, 2
        let mut labels = vec![0, 1, 2, 3, 2];
        // the briefest (voice 1) joins voice 2, and the numbering closes up
        assert!(fold_briefest(&mut labels, &voices));
        assert_eq!(labels, [0, 1, 1, 2, 1]);
        // nothing brief left, or only one voice: nothing to do
        assert!(!fold_briefest(&mut labels, &voices[..1]));
        let long = [voice(vec![1.0, 0.0], 8_000), voice(vec![0.0, 1.0], 1_000)];
        assert!(!fold_briefest(&mut [0, 1], &long));
        // a clip with one short voice keeps it
        assert!(!fold_briefest(&mut [0], &[voice(vec![1.0], 400)]));
    }

    #[test]
    fn prints_of_little_speech_are_one_voice_sooner() {
        let voice = |print: Vec<f32>, seconds: f32| Voice {
            print: unit(print),
            talk_ms: (seconds * 1000.0) as u64,
            print_s: seconds,
        };
        // cosine 0.5 between the two
        let (a, b) = (vec![1.0, 0.0], vec![0.5, 0.866]);
        // two seconds each: one person's prints would be about 0.38 alike,
        // so 0.5 is the same voice
        let short = [voice(a.clone(), 2.0), voice(b.clone(), 2.0)];
        assert_eq!(most_alike_pair(&short, SAME_VOICE), Some((0, 1)));
        // twenty seconds each: one person's would be about 0.86, so 0.5 is
        // two people
        let long = [voice(a.clone(), 20.0), voice(b.clone(), 20.0)];
        assert_eq!(most_alike_pair(&long, SAME_VOICE), None);
        // switched off
        assert_eq!(most_alike_pair(&short, 0.0), None);
        // of three, the pair furthest over its bar goes first
        let three = [voice(a, 2.0), voice(b, 2.0), voice(vec![0.6, 0.8], 2.0)];
        assert_eq!(most_alike_pair(&three, SAME_VOICE), Some((1, 2)));
        let mut labels = vec![0, 1, 2, 1, 2, 0];
        join(&mut labels, 1, 2);
        assert_eq!(labels, [0, 1, 1, 1, 1, 0]);
        let mut labels = vec![0, 1, 2, 3];
        join(&mut labels, 0, 2);
        assert_eq!(labels, [0, 1, 0, 2]);
    }

    #[test]
    fn a_print_counts_the_speech_a_voice_has_alone() {
        // voice 0 in frames 0..2200, voice 1 over it in 100..200 only
        let total = 2300;
        let mut on = vec![false; total * 2];
        for f in 0..2200 {
            on[f * 2] = true;
        }
        for f in 100..200 {
            on[f * 2 + 1] = true;
        }
        let fr = Frames {
            on,
            voices: 2,
            centroid: vec![vec![1.0], vec![1.0]],
        };
        let s = |frames: usize| (frames * FRAME) as f32 / RATE as f32;
        assert_eq!(fr.own_seconds(0), s(2100));
        // never alone: the overlapped frames have to do
        assert_eq!(fr.own_seconds(1), s(100));
        let d = fr.diarization(0.0);
        assert_eq!(d.voices[0].print_s, s(2100));
    }

    #[test]
    fn two_people_of_one_cluster_are_not_forced_apart() {
        // one window; local voices 0 and 1 both sound like cluster 0 (the
        // actors of a film), cluster 1 is someone else entirely (the wearer)
        let n = 10 * RATE;
        let frames = 589;
        let mut window = vec![[false; LOCAL]; frames];
        for a in window.iter_mut().take(200) {
            a[0] = true;
        }
        for a in window.iter_mut().take(500).skip(300) {
            a[1] = true;
        }
        let prints = vec![
            unit(vec![1.0, 0.1, 0.0]),
            unit(vec![1.0, 0.0, 0.1]),
            unit(vec![1.0, 0.05, 0.05]),
            unit(vec![0.0, 0.0, 1.0]),
        ];
        // prints 0 and 1 are this window's; 2 and 3 stand for other windows
        let keys = [(0, 0), (0, 1), (1, 0), (1, 1)];
        let labels = [0, 0, 0, 1];
        let starts = vec![0, 20 * RATE];
        let act2 = vec![window, vec![[false; LOCAL]; frames]];
        let d = reconstruct(
            &starts, &act2, frames, &keys, &prints, &[3.0; 4], &labels, n,
        )
        .diarization(0.0);
        assert_eq!(d.voices[1].talk_ms, 0, "{:?}", d.turns);
        assert!(d.turns.iter().all(|t| t.voice == 0));
        assert_eq!(d.turns.len(), 2);
    }

    #[test]
    fn a_short_clip_can_hold_two_voices() {
        // 12 s: three printed windows, one or two prints each
        assert_eq!(min_cluster_size(2, 5), 1);
        let x = vec![
            unit(vec![1.0, 0.0, 0.1]),
            unit(vec![0.0, 1.0, 0.1]),
            unit(vec![1.0, 0.1, 0.0]),
            unit(vec![0.1, 1.0, 0.0]),
            unit(vec![1.0, 0.0, 0.0]),
        ];
        assert_eq!(
            cluster(&x, CLUSTER_THRESHOLD, min_cluster_size(2, x.len())),
            [0, 1, 0, 1, 0]
        );
        // a long recording keeps pyannote's floor
        assert_eq!(min_cluster_size(2, 400), 6);
        assert_eq!(min_cluster_size(1, 400), 12);
        assert_eq!(min_cluster_size(2, 30), 3);
    }

    #[test]
    fn clusters_split_two_voices_and_fold_strays() {
        let mut x = Vec::new();
        for i in 0..10 {
            x.push(unit(vec![1.0, 0.05 * i as f32, 0.0]));
            x.push(unit(vec![0.0, 0.05 * i as f32, 1.0]));
        }
        x.push(unit(vec![0.6, 0.0, 0.8])); // stray, closer to the second voice
        let l = cluster(&x, 0.8, 3);
        assert_eq!(l[0], 0);
        assert_eq!(l[1], 1);
        assert!((0..10).all(|i| l[2 * i] == 0 && l[2 * i + 1] == 1));
        assert_eq!(l[20], 1);
    }

    #[test]
    fn one_voice_stays_one() {
        let x: Vec<Vec<f32>> = (0..30)
            .map(|i| unit(vec![1.0, 0.02 * (i % 5) as f32, 0.01 * (i % 3) as f32]))
            .collect();
        assert!(cluster(&x, 0.8, 4).iter().all(|&l| l == 0));
    }

    #[test]
    fn assignment_is_one_to_one_and_best() {
        let sim = vec![vec![0.9, 0.8], vec![0.85, 0.1]];
        // greedy would give row 0 -> 0 and then row 1 -> 1 (total 1.0);
        // the best is row 0 -> 1, row 1 -> 0 (total 1.65)
        assert_eq!(assign(&sim), vec![1, 0]);
    }

    #[test]
    fn reconstruct_stacks_windows_into_turns() {
        // 20 s, two windows (0 s and 10 s), voice A in the first, B in the second
        let n = 20 * RATE;
        let starts = vec![0, 10 * RATE];
        let frames = 589;
        let mut act = vec![vec![[false; LOCAL]; frames]; 2];
        let (first, second) = act.split_at_mut(1);
        for (a, b) in first[0][100..500]
            .iter_mut()
            .zip(second[0][100..500].iter_mut())
        {
            a[0] = true;
            b[1] = true;
        }
        let prints = vec![unit(vec![1.0, 0.0]), unit(vec![0.0, 1.0])];
        let d = reconstruct(
            &starts,
            &act,
            frames,
            &[(0, 0), (1, 1)],
            &prints,
            &[6.0, 6.0],
            &[0, 1],
            n,
        )
        .diarization(0.0);
        assert_eq!(d.voices.len(), 2);
        assert_eq!(d.turns.len(), 2);
        assert_eq!(d.turns[0].voice, 0);
        assert!(
            (d.turns[0].start_ms as i32 - 1700).abs() < 50,
            "{:?}",
            d.turns[0]
        );
        assert!(
            (d.turns[1].start_ms as i32 - 11_700).abs() < 50,
            "{:?}",
            d.turns[1]
        );
        assert!(d.voices[0].talk_ms > 6000 && d.voices[0].talk_ms < 7000);
    }
}
