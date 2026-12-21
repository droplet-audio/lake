//! The memory router: sorts a transcript into labels (conversation, reminder,
//! idea, research, list, media), several at once.
//!
//! How: the transcript is cut into sentence-sized spans; each span is embedded
//! with multilingual-e5-base (run here with candle). The span labels (reminder,
//! idea, research, list) take their best span, so one "remind me to bring wine"
//! at the end of a long chat is enough. The passage labels (conversation,
//! media) look at ~64-word chunks: the mean of the chunk's span vectors plus
//! seven numbers about how it is spoken (questions, short replies, "you"...),
//! averaged over the clip by length. Each label is a logistic head trained by
//! models/router/train.py, which also holds the evaluation. The span and chunk
//! rules here must stay identical to train.py; the tests check both against
//! fixtures that train.py wrote.
//!
//! Corrections: when the user turns a label on or off, the span (or the clip)
//! it was about is kept as a personal example in `learned/router.json`. A new
//! clip close to an example (cosine above `NEAR`) is pulled toward what the
//! user said, the closer the stronger. Nothing else changes, so one correction
//! cannot drag unrelated memories along.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, bail, Context, Result};
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::xlm_roberta::{Config as XlmConfig, XLMRobertaModel};
use lake_core::engines::{Evidence, LabelScore, RouteInput, Router};
use lake_core::transcript::Transcript;
use serde::{Deserialize, Serialize};
use tokenizers::Tokenizer;

/// The trained heads, written by models/router/train.py.
pub const HEADS_JSON: &str = include_str!("../../../models/router/heads.json");

/// Cosine similarity (e5 vectors) above which a personal example counts. Chosen
/// from the training spans: 99.9% of unrelated pairs fall below 0.88, while
/// rephrasings of one remark land at 0.92 to 0.97.
pub const NEAR: f32 = 0.88;
/// How many spans go through the encoder at once.
const BATCH: usize = 16;

// ------------------------------------------------------------------ heads

#[derive(Debug, Clone, Deserialize)]
pub struct SpanRules {
    pub long_run: usize,
    pub run_win: usize,
    pub run_step: usize,
    pub min_words: usize,
    pub chunk_words: usize,
    pub max_tokens: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HeadSpec {
    pub id: String,
    /// "span" or "passage".
    pub scope: String,
    pub threshold: f32,
    pub bias: f32,
    pub weights: Vec<f32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Heads {
    pub version: u32,
    /// Model id in models/manifest.toml the heads were trained on.
    pub embedder: String,
    pub prefix: String,
    pub dims: usize,
    pub shape_dims: usize,
    pub span: SpanRules,
    pub labels: Vec<HeadSpec>,
}

impl Heads {
    pub fn builtin() -> Result<Heads> {
        let h: Heads = serde_json::from_str(HEADS_JSON).context("parse router heads.json")?;
        for l in &h.labels {
            let want = h.dims
                + if l.scope == "passage" {
                    h.shape_dims
                } else {
                    0
                };
            if l.weights.len() != want {
                bail!(
                    "router head {} has {} weights, expected {want}",
                    l.id,
                    l.weights.len()
                );
            }
            if lake_core::labels::def(&l.id).is_none() {
                bail!("router head {} is not a known label", l.id);
            }
        }
        Ok(h)
    }
}

fn sigmoid(z: f32) -> f32 {
    1.0 / (1.0 + (-z).exp())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn normalized(mut v: Vec<f32>) -> Vec<f32> {
    let n = dot(&v, &v).sqrt().max(1e-12);
    for x in &mut v {
        *x /= n;
    }
    v
}

// ------------------------------------------------------------------ text (mirrors train.py)

/// Sentences of `text` as byte ranges: lines, then a split after `.`, `!` or
/// `?` followed by white space. Each range is trimmed.
pub fn sentences(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let base = line_start;
        line_start += line.len();
        let mut start = 0usize;
        let mut prev: Option<char> = None;
        let mut iter = line.char_indices().peekable();
        while let Some((i, c)) = iter.next() {
            if c.is_whitespace() && matches!(prev, Some('.' | '!' | '?')) {
                push_trimmed(&mut out, line, base, start, i);
                // skip the rest of the white space
                let mut j = i + c.len_utf8();
                while let Some(&(k, d)) = iter.peek() {
                    if d.is_whitespace() {
                        iter.next();
                        j = k + d.len_utf8();
                    } else {
                        break;
                    }
                }
                start = j;
                prev = None;
                continue;
            }
            prev = Some(c);
        }
        push_trimmed(&mut out, line, base, start, line.len());
    }
    out
}

fn push_trimmed(out: &mut Vec<(usize, usize)>, line: &str, base: usize, a: usize, b: usize) {
    let s = &line[a..b];
    let lead = s.len() - s.trim_start().len();
    let t = s.trim();
    if !t.is_empty() {
        out.push((base + a + lead, base + a + lead + t.len()));
    }
}

/// A piece of the transcript the encoder sees, and where it starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: String,
    /// Byte offset in the clip's text of its first word.
    pub start: usize,
}

/// Byte offsets of the words of `text[a..b]`.
fn words_in(text: &str, a: usize, b: usize) -> Vec<(usize, usize)> {
    let s = &text[a..b];
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in s.char_indices() {
        if c.is_whitespace() {
            if let Some(st) = start.take() {
                out.push((a + st, a + i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        out.push((a + st, b));
    }
    out
}

fn join_words(text: &str, w: &[(usize, usize)]) -> String {
    w.iter()
        .map(|&(a, b)| &text[a..b])
        .collect::<Vec<_>>()
        .join(" ")
}

/// Sentence-sized pieces: what a reminder or a list item fits in.
pub fn spans(text: &str, r: &SpanRules) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut carry: Option<Span> = None;
    for (a, b) in sentences(text) {
        let words = words_in(text, a, b);
        if words.len() > r.long_run {
            if let Some(c) = carry.take() {
                out.push(c);
            }
            let end = (words.len() + r.run_step).saturating_sub(r.run_win).max(1);
            let mut i = 0;
            while i < end {
                let w = &words[i..(i + r.run_win).min(words.len())];
                out.push(Span {
                    text: join_words(text, w),
                    start: w[0].0,
                });
                i += r.run_step;
            }
            continue;
        }
        let s = match carry.take() {
            Some(c) => Span {
                text: format!("{} {}", c.text, &text[a..b]).trim().to_string(),
                start: c.start,
            },
            None => Span {
                text: text[a..b].to_string(),
                start: a,
            },
        };
        if s.text.split_whitespace().count() < r.min_words {
            carry = Some(s);
            continue;
        }
        out.push(s);
    }
    if let Some(c) = carry {
        match out.last_mut() {
            Some(last) if last.text.split_whitespace().count() <= r.long_run => {
                last.text = format!("{} {}", last.text, c.text);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Passage-sized pieces: enough turns to tell a conversation from a monologue.
pub fn chunks(text: &str, r: &SpanRules) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut n = 0usize;
    for (a, b) in sentences(text) {
        let s = &text[a..b];
        let w = s.split_whitespace().count();
        if !cur.is_empty() && n + w > r.chunk_words {
            out.push(cur.join(" "));
            cur.clear();
            n = 0;
        }
        if w > r.chunk_words {
            let words: Vec<&str> = s.split_whitespace().collect();
            for c in words.chunks(r.chunk_words) {
                out.push(c.join(" "));
            }
            continue;
        }
        cur.push(s);
        n += w;
    }
    if !cur.is_empty() {
        let tail = cur.join(" ");
        match out.last_mut() {
            Some(last) if n < r.chunk_words / 4 => {
                last.push(' ');
                last.push_str(&tail);
            }
            _ => out.push(tail),
        }
    }
    out
}

/// Words that open a reply, in English, Hungarian and German (train.py REPLY).
const REPLY: &[&str] = &[
    "yes",
    "yeah",
    "yep",
    "no",
    "nope",
    "okay",
    "ok",
    "sure",
    "right",
    "fine",
    "oh",
    "ah",
    "thanks",
    "thank",
    "great",
    "good",
    "cool",
    "really",
    "wow",
    "hmm",
    "mm",
    "well",
    "exactly",
    "true",
    "deal",
    "perfect",
    "lovely",
    "igen",
    "nem",
    "jó",
    "oké",
    "persze",
    "tényleg",
    "köszi",
    "köszönöm",
    "hát",
    "ja",
    "nein",
    "genau",
    "gut",
    "danke",
    "stimmt",
    "echt",
    "klar",
];
const YOU: &[&str] = &[
    "you", "your", "you're", "you've", "you'll", "te", "téged", "neked", "veled", "ti", "du",
    "dich", "dir", "ihr", "sie",
];

fn strip_chars<'a>(w: &'a str, chars: &[char]) -> &'a str {
    w.trim_matches(|c| chars.contains(&c))
}

/// Seven numbers about how a passage is spoken, not what it is about.
pub fn shape(text: &str) -> [f32; 7] {
    let sents: Vec<&str> = sentences(text)
        .into_iter()
        .map(|(a, b)| &text[a..b])
        .collect();
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| strip_chars(w, &['.', ',', '!', '?', ';', ':', '"', '\'']).to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let n = words.len().max(1) as f32;
    let ns = sents.len().max(1) as f32;
    let q = sents.iter().filter(|s| s.ends_with('?')).count() as f32 / ns;
    let short = sents
        .iter()
        .filter(|s| s.split_whitespace().count() <= 3)
        .count() as f32
        / ns;
    let reply = sents
        .iter()
        .filter(|s| {
            let first = s.split_whitespace().next().unwrap_or("");
            REPLY.contains(
                &strip_chars(first, &['.', ',', '!', '?'])
                    .to_lowercase()
                    .as_str(),
            )
        })
        .count() as f32
        / ns;
    let you = words.iter().filter(|w| YOU.contains(&w.as_str())).count() as f32 / n;
    let density = (ns / n * 10.0).min(3.0);
    let mean_len = (n / ns / 20.0).min(3.0);
    let size = ((n.ln_1p()) / (64f32.ln_1p())).min(1.5);
    [q, short, reply, you * 10.0, density, mean_len, size]
}

// ------------------------------------------------------------------ encoder

/// multilingual-e5-base on the CPU: mean-pooled, L2-normalised vectors.
pub struct Encoder {
    model: XLMRobertaModel,
    tokenizer: Tokenizer,
    device: Device,
    pad_id: u32,
    prefix: String,
    max_tokens: usize,
}

impl Encoder {
    /// `dir` holds config.json, tokenizer.json and model.safetensors.
    pub fn load(dir: &Path, prefix: &str, max_tokens: usize) -> Result<Encoder> {
        let device = Device::Cpu;
        let cfg_text = std::fs::read_to_string(dir.join("config.json"))
            .with_context(|| format!("read {}", dir.join("config.json").display()))?;
        let cfg: XlmConfig =
            serde_json::from_str(&cfg_text).context("parse the embedder's config.json")?;
        // SAFETY: the file is Lake's own verified download and is not written
        // while the app runs. The weights are stored as 16-bit floats (exact:
        // see models/manifest.toml) and widened to 32 bits here.
        let vb = unsafe {
            VarBuilder::from_mmaped_safetensors(
                &[dir.join("model.safetensors")],
                DType::F32,
                &device,
            )
        }
        .context("open model.safetensors")?;
        let model = XLMRobertaModel::new(&cfg, vb).context("load multilingual-e5-base")?;
        let mut tokenizer = Tokenizer::from_file(dir.join("tokenizer.json"))
            .map_err(|e| anyhow!("tokenizer: {e}"))?;
        tokenizer
            .with_truncation(Some(tokenizers::TruncationParams {
                max_length: max_tokens,
                ..Default::default()
            }))
            .map_err(|e| anyhow!("tokenizer: {e}"))?;
        tokenizer.with_padding(None);
        Ok(Encoder {
            model,
            tokenizer,
            device,
            pad_id: cfg.pad_token_id,
            prefix: prefix.to_string(),
            max_tokens,
        })
    }

    /// One unit vector per text.
    pub fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        let mut order: Vec<usize> = (0..texts.len()).collect();
        order.sort_by_key(|&i| texts[i].len());
        let mut out: Vec<Vec<f32>> = vec![Vec::new(); texts.len()];
        for group in order.chunks(BATCH) {
            let inputs: Vec<String> = group
                .iter()
                .map(|&i| format!("{}{}", self.prefix, texts[i]))
                .collect();
            let enc = self
                .tokenizer
                .encode_batch(inputs, true)
                .map_err(|e| anyhow!("tokenize: {e}"))?;
            let len = enc
                .iter()
                .map(|e| e.get_ids().len())
                .max()
                .unwrap_or(1)
                .clamp(1, self.max_tokens);
            let mut ids = vec![self.pad_id; group.len() * len];
            let mut mask = vec![0u32; group.len() * len];
            for (r, e) in enc.iter().enumerate() {
                for (c, &id) in e.get_ids().iter().take(len).enumerate() {
                    ids[r * len + c] = id;
                    mask[r * len + c] = 1;
                }
            }
            let ids_t = Tensor::from_vec(ids, (group.len(), len), &self.device)?;
            let mask_t = Tensor::from_vec(mask, (group.len(), len), &self.device)?;
            let types = Tensor::zeros((group.len(), len), DType::U32, &self.device)?;
            let hidden = self
                .model
                .forward(&ids_t, &mask_t, &types, None, None, None)?;
            let m = mask_t.to_dtype(DType::F32)?.unsqueeze(2)?;
            let summed = hidden.broadcast_mul(&m)?.sum(1)?;
            let counts = m.sum(1)?.clamp(1e-9, f64::MAX)?;
            let mean = summed.broadcast_div(&counts)?;
            let rows: Vec<Vec<f32>> = mean.to_vec2()?;
            for (&i, row) in group.iter().zip(rows) {
                out[i] = normalized(row);
            }
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------ personal examples

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Example {
    /// Memory id the user corrected.
    key: String,
    label: String,
    on: bool,
    /// The span (span labels) or the clip (passage labels) it was about.
    text: String,
    vector: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Learned {
    version: u32,
    embedder: String,
    examples: Vec<Example>,
}

// ------------------------------------------------------------------ the router

/// What the router worked out for one clip, before personal examples.
struct Scored {
    spans: Vec<Span>,
    span_vecs: Vec<Vec<f32>>,
    clip_vec: Vec<f32>,
    /// label -> (score, index of the best span for span labels)
    raw: Vec<(f32, Option<usize>)>,
}

pub struct E5Router {
    heads: Heads,
    encoder: Encoder,
    learned: Mutex<Learned>,
    path: PathBuf,
    cache: Mutex<HashMap<String, Vec<f32>>>,
}

impl E5Router {
    /// `model_dir`: the installed embedder; `learned_dir`: `<library>/learned`.
    pub fn open(model_dir: &Path, learned_dir: &Path) -> Result<E5Router> {
        let heads = Heads::builtin()?;
        let encoder = Encoder::load(model_dir, &heads.prefix, heads.span.max_tokens)?;
        std::fs::create_dir_all(learned_dir)?;
        let path = learned_dir.join("router.json");
        let mut learned: Learned = match std::fs::read_to_string(&path) {
            Ok(t) => serde_json::from_str(&t).unwrap_or_default(),
            Err(_) => Learned::default(),
        };
        if learned.embedder != heads.embedder {
            // vectors from another encoder mean nothing here
            learned = Learned {
                version: 1,
                embedder: heads.embedder.clone(),
                examples: Vec::new(),
            };
        }
        Ok(E5Router {
            heads,
            encoder,
            learned: Mutex::new(learned),
            path,
            cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn heads(&self) -> &Heads {
        &self.heads
    }

    /// Vectors for texts, through a small cache (a chunk's spans are mostly
    /// the clip's spans again).
    fn vectors(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut cache = self.cache.lock().unwrap();
        let todo: Vec<&str> = {
            let mut seen = std::collections::HashSet::new();
            texts
                .iter()
                .filter(|t| !cache.contains_key(t.as_str()) && seen.insert(t.as_str()))
                .map(|t| t.as_str())
                .collect()
        };
        if !todo.is_empty() {
            let v = self.encoder.embed(&todo)?;
            for (t, v) in todo.iter().zip(v) {
                cache.insert(t.to_string(), v);
            }
        }
        let out = texts.iter().map(|t| cache[t.as_str()].clone()).collect();
        if cache.len() > 4096 {
            cache.clear();
        }
        Ok(out)
    }

    fn mean_vec(&self, vs: &[Vec<f32>]) -> Vec<f32> {
        let mut m = vec![0f32; self.heads.dims];
        for v in vs {
            for (a, b) in m.iter_mut().zip(v) {
                *a += b;
            }
        }
        normalized(m)
    }

    /// Score a text: every head, no personal examples.
    fn score_text(&self, text: &str) -> Result<Scored> {
        let r = &self.heads.span;
        let mut sp = spans(text, r);
        if sp.is_empty() {
            sp.push(Span {
                text: text.trim().to_string(),
                start: 0,
            });
        }
        let span_texts: Vec<String> = sp.iter().map(|s| s.text.clone()).collect();
        let span_vecs = self.vectors(&span_texts)?;
        let mut ch = chunks(text, r);
        if ch.is_empty() {
            ch.push(text.trim().to_string());
        }
        // each chunk: the mean of its own spans' vectors, plus its shape
        let mut chunk_feats: Vec<(Vec<f32>, f32)> = Vec::new();
        for c in &ch {
            let mut csp: Vec<String> = spans(c, r).into_iter().map(|s| s.text).collect();
            if csp.is_empty() {
                csp.push(c.clone());
            }
            let v = self.mean_vec(&self.vectors(&csp)?);
            let mut f = v;
            if self.heads.shape_dims > 0 {
                f.extend_from_slice(&shape(c)[..self.heads.shape_dims]);
            }
            chunk_feats.push((f, c.split_whitespace().count() as f32));
        }
        let total_w: f32 = chunk_feats.iter().map(|(_, w)| w).sum::<f32>().max(1e-6);
        let mut raw = Vec::new();
        for h in &self.heads.labels {
            if h.scope == "span" {
                let (i, p) = span_vecs
                    .iter()
                    .map(|v| sigmoid(dot(&h.weights, v) + h.bias))
                    .enumerate()
                    .fold(
                        (0, f32::MIN),
                        |best, (i, p)| if p > best.1 { (i, p) } else { best },
                    );
                raw.push((p, Some(i)));
            } else {
                let p: f32 = chunk_feats
                    .iter()
                    .map(|(f, w)| sigmoid(dot(&h.weights, f) + h.bias) * w)
                    .sum::<f32>()
                    / total_w;
                raw.push((p, None));
            }
        }
        let clip_vec = self.mean_vec(&span_vecs);
        Ok(Scored {
            spans: sp,
            span_vecs,
            clip_vec,
            raw,
        })
    }

    /// Pull `p` toward what the user said about the nearest personal example.
    fn personal(&self, label: &str, p: f32, vecs: &[&Vec<f32>]) -> f32 {
        let mut best: Option<(f32, bool)> = None;
        let learned = self.learned.lock().unwrap();
        for e in learned.examples.iter().filter(|e| e.label == label) {
            for v in vecs {
                let sim = dot(&e.vector, v);
                if sim >= NEAR && best.is_none_or(|b| sim > b.0) {
                    best = Some((sim, e.on));
                }
            }
        }
        match best {
            Some((sim, on)) => {
                let pull = ((sim - NEAR) / (1.0 - NEAR)).clamp(0.0, 1.0);
                if on {
                    p + (1.0 - p) * pull
                } else {
                    p * (1.0 - pull)
                }
            }
            None => p,
        }
    }

    /// Route a plain text (no word times). Used by tests and `lake route`.
    pub fn route_text(&self, text: &str) -> Result<Vec<LabelScore>> {
        self.route_inner(text, None)
    }

    fn route_inner(&self, text: &str, t: Option<&Transcript>) -> Result<Vec<LabelScore>> {
        let s = self.score_text(text)?;
        let mut out = Vec::new();
        for (h, &(p, best)) in self.heads.labels.iter().zip(&s.raw) {
            let (p, evidence) = match best {
                Some(i) => {
                    // the best span after personal examples, which may move it
                    let mut top = (self.personal(&h.id, p, &[&s.span_vecs[i]]), i);
                    for (j, v) in s.span_vecs.iter().enumerate() {
                        let q = self.personal(&h.id, sigmoid(dot(&h.weights, v) + h.bias), &[v]);
                        if q > top.0 {
                            top = (q, j);
                        }
                    }
                    let sp = &s.spans[top.1];
                    (
                        top.0,
                        Some(Evidence {
                            text: sp.text.clone(),
                            start_ms: t.and_then(|t| time_of(t, sp.start)),
                        }),
                    )
                }
                None => (self.personal(&h.id, p, &[&s.clip_vec]), None),
            };
            let on = p >= h.threshold;
            out.push(LabelScore {
                label: h.id.clone(),
                score: p,
                on,
                // evidence only where it explains a label that is on
                evidence: if on { evidence } else { None },
            });
        }
        Ok(out)
    }
}

/// When the word at byte `offset` of `t.text()` was said.
pub fn time_of(t: &Transcript, offset: usize) -> Option<u32> {
    let mut pos = 0usize;
    for seg in &t.segments {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        if pos > 0 {
            pos += 1; // the joining space
        }
        let end = pos + text.len();
        if offset < end {
            let within = offset.saturating_sub(pos);
            let nth = text[..within.min(text.len())].split_whitespace().count();
            // the word that starts at `within` is the nth one if it began exactly there
            let nth =
                if text[..within.min(text.len())].ends_with(char::is_whitespace) || within == 0 {
                    nth
                } else {
                    nth.saturating_sub(1)
                };
            return Some(
                seg.words
                    .get(nth)
                    .map(|w| w.start_ms)
                    .unwrap_or(seg.start_ms),
            );
        }
        pos = end;
    }
    None
}

impl Router for E5Router {
    fn id(&self) -> &str {
        "e5-router-v1"
    }

    fn route(&self, input: &RouteInput) -> Result<Vec<LabelScore>> {
        let text = input.transcript.text();
        self.route_inner(&text, Some(input.transcript))
    }

    fn teach(&self, key: &str, input: &RouteInput, label: &str, on: Option<bool>) -> Result<()> {
        self.learned
            .lock()
            .unwrap()
            .examples
            .retain(|e| !(e.key == key && e.label == label));
        let Some(on) = on else { return Ok(()) };
        let Some(h) = self.heads.labels.iter().find(|h| h.id == label) else {
            bail!("unknown label {label}");
        };
        let text = input.transcript.text();
        if text.trim().is_empty() {
            return Ok(());
        }
        let s = self.score_text(&text)?;
        let (text, vector) = if h.scope == "span" {
            // the span the head liked best: the one the user is agreeing with
            // (on) or the one that misled it (off)
            let i = s
                .span_vecs
                .iter()
                .map(|v| dot(&h.weights, v))
                .enumerate()
                .fold((0, f32::MIN), |b, (i, z)| if z > b.1 { (i, z) } else { b })
                .0;
            (s.spans[i].text.clone(), s.span_vecs[i].clone())
        } else {
            (text.chars().take(200).collect(), s.clip_vec.clone())
        };
        self.learned.lock().unwrap().examples.push(Example {
            key: key.to_string(),
            label: label.to_string(),
            on,
            text,
            vector: vector.iter().map(|x| (x * 1e5).round() / 1e5).collect(),
        });
        Ok(())
    }

    fn save(&self) -> Result<()> {
        let mut l = self.learned.lock().unwrap().clone();
        l.version = 1;
        l.embedder = self.heads.embedder.clone();
        let text = serde_json::to_string(&l)?;
        lake_core::library::write_atomic(&self.path, text.as_bytes())
            .context("save learned/router.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> SpanRules {
        Heads::builtin().unwrap().span
    }

    #[derive(Deserialize)]
    struct Fixture {
        text: String,
        spans: Vec<String>,
        chunks: Vec<String>,
        shapes: Vec<Vec<f32>>,
    }

    /// The span, chunk and shape rules give exactly what train.py gives.
    #[test]
    fn text_rules_match_train_py() {
        let fixtures: Vec<Fixture> =
            serde_json::from_str(include_str!("../../../models/router/fixtures/text.json"))
                .unwrap();
        assert!(fixtures.len() > 100);
        let r = rules();
        for f in fixtures {
            let sp: Vec<String> = spans(&f.text, &r).into_iter().map(|s| s.text).collect();
            assert_eq!(sp, f.spans, "spans of {:?}", f.text);
            let ch = chunks(&f.text, &r);
            assert_eq!(ch, f.chunks, "chunks of {:?}", f.text);
            for (c, want) in ch.iter().zip(&f.shapes) {
                let got = shape(c);
                for (g, w) in got.iter().zip(want) {
                    assert!((g - w).abs() < 1e-5, "shape of {c:?}: {got:?} vs {want:?}");
                }
            }
        }
    }

    #[test]
    fn span_starts_point_into_the_text() {
        let text = "Okay.  Reminder. Call the dentist on Monday!  And buy milk, eggs and bread for the weekend please.";
        for s in spans(text, &rules()) {
            let first = s.text.split_whitespace().next().unwrap();
            assert!(text[s.start..].starts_with(first), "{s:?}");
        }
    }

    #[test]
    fn evidence_time_comes_from_word_times() {
        use lake_core::transcript::{Segment, Word};
        let words = |t: &str, t0: u32| -> Vec<Word> {
            t.split_whitespace()
                .enumerate()
                .map(|(i, w)| Word {
                    start_ms: t0 + 400 * i as u32,
                    end_ms: t0 + 400 * i as u32 + 300,
                    text: w.into(),
                    confidence: None,
                })
                .collect()
        };
        let a = "Hello there, how are you?";
        let b = "Fine. Remind me to call Anna tonight.";
        let t = Transcript {
            segments: vec![
                Segment {
                    start_ms: 0,
                    end_ms: 2000,
                    text: a.into(),
                    speaker: None,
                    speaker_id: None,
                    words: words(a, 0),
                },
                Segment {
                    start_ms: 5000,
                    end_ms: 8000,
                    text: b.into(),
                    speaker: None,
                    speaker_id: None,
                    words: words(b, 5000),
                },
            ],
            ..Default::default()
        };
        let full = t.text();
        let at = full.find("Remind").unwrap();
        assert_eq!(time_of(&t, at), Some(5400));
        assert_eq!(time_of(&t, 0), Some(0));
        assert_eq!(time_of(&t, full.find("Fine").unwrap()), Some(5000));
    }

    #[test]
    fn heads_load() {
        let h = Heads::builtin().unwrap();
        assert_eq!(h.embedder, "multilingual-e5-base");
        let ids: Vec<&str> = h.labels.iter().map(|l| l.id.as_str()).collect();
        let known: Vec<&str> = lake_core::labels::LABELS.iter().map(|l| l.id).collect();
        for id in &ids {
            assert!(known.contains(id));
        }
    }

    /// With the model installed (LAKE_ROUTER_MODEL=<dir with the three files>):
    /// the Rust scores equal train.py's on its fixtures, and the held-out
    /// clips score as train.py reported.
    #[test]
    fn scores_match_train_py() {
        let Ok(dir) = std::env::var("LAKE_ROUTER_MODEL") else {
            eprintln!("LAKE_ROUTER_MODEL not set: skipping the model test");
            return;
        };
        #[derive(Deserialize)]
        struct Want {
            text: String,
            scores: HashMap<String, f32>,
        }
        let wants: Vec<Want> =
            serde_json::from_str(include_str!("../../../models/router/fixtures/scores.json"))
                .unwrap();
        let tmp = std::env::temp_dir().join(format!("lake-router-test-{}", std::process::id()));
        let r = E5Router::open(Path::new(&dir), &tmp).unwrap();
        let mut worst = 0f32;
        for w in &wants {
            let got = r.route_text(&w.text).unwrap();
            for g in &got {
                let d = (g.score - w.scores[&g.label]).abs();
                worst = worst.max(d);
                assert!(
                    d < 2e-3,
                    "{}: {} vs {} on {:?}",
                    g.label,
                    g.score,
                    w.scores[&g.label],
                    w.text
                );
            }
        }
        eprintln!(
            "{} clips, largest score difference {worst:.2e}",
            wants.len()
        );
        let _ = std::fs::remove_dir_all(tmp);
    }

    /// A correction moves clips like the corrected one, and only those.
    #[test]
    fn a_correction_moves_only_similar_clips() {
        let Ok(dir) = std::env::var("LAKE_ROUTER_MODEL") else {
            return;
        };
        let tmp = std::env::temp_dir().join(format!("lake-router-teach-{}", std::process::id()));
        let r = E5Router::open(Path::new(&dir), &tmp).unwrap();
        let seg = |t: &str| Transcript {
            segments: vec![lake_core::transcript::Segment {
                start_ms: 0,
                end_ms: 1000,
                text: t.into(),
                speaker: None,
                speaker_id: None,
                words: Vec::new(),
            }],
            ..Default::default()
        };
        let score = |r: &E5Router, t: &str, l: &str| {
            r.route_text(t)
                .unwrap()
                .into_iter()
                .find(|s| s.label == l)
                .unwrap()
        };
        // This user keeps a running "garage" list; Lake does not see a list in it.
        let taught = "Garage on Thursday: winter tyres, wiper blades, and the oil.";
        let similar = "Garage Thursday, winter tyres, new wipers and an oil change.";
        let unrelated = "We should paint the hallway green, it would feel warmer.";
        let label = "list";
        let before_similar = score(&r, similar, label).score;
        let before_unrelated = score(&r, unrelated, label).score;
        let t = seg(taught);
        let input = RouteInput {
            transcript: &t,
            duration_ms: 1000,
        };
        r.teach("m1", &input, label, Some(true)).unwrap();
        let after_taught = score(&r, taught, label);
        let after_similar = score(&r, similar, label).score;
        let after_unrelated = score(&r, unrelated, label).score;
        eprintln!("similar {before_similar:.3} -> {after_similar:.3}, unrelated {before_unrelated:.3} -> {after_unrelated:.3}");
        assert!(after_taught.on, "the corrected clip itself is now a list");
        assert!(
            after_similar > before_similar + 0.2,
            "{before_similar} -> {after_similar}"
        );
        assert!(
            (after_unrelated - before_unrelated).abs() < 1e-6,
            "{before_unrelated} -> {after_unrelated}"
        );
        // and turning it off the other way pushes it down
        r.teach("m1", &input, label, Some(false)).unwrap();
        assert!(score(&r, similar, label).score < before_similar);
        // taking it back restores the original
        r.teach("m1", &input, label, None).unwrap();
        assert!((score(&r, similar, label).score - before_similar).abs() < 1e-6);
        r.save().unwrap();
        let _ = std::fs::remove_dir_all(tmp);
    }
}
