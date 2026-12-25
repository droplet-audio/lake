//! The memory router: gives every transcript at least one label. Conversation
//! and reminder are found by trained heads and can come together;
//! memory is what a clip is when it is none of them.
//!
//! How: the transcript is cut into sentence-sized spans and into passages of
//! about 64 words; each span is embedded with multilingual-e5-base (run here
//! with candle). A passage is the mean of its spans' vectors plus seven
//! numbers about how it is spoken (questions, short replies, "you"...).
//!
//! Media (a film, the radio) is not a label, but it is judged first, passage
//! by passage, by a head of its own. When the clip holds media, every passage
//! at or over the media threshold is someone else's programme and is set
//! aside; the labels are read from what is left. So a film in the room is not
//! a conversation, and a line of its script is never the wearer's reminder.
//! The span label (reminder) takes its best span among the
//! wearer's own, so one "remind me to bring wine" at the end of a long chat
//! is enough. Something to add to a list is a reminder too: a list head, not
//! a label either, counts towards it.
//!
//! Each label is a logistic head trained by models/router/train.py, which also
//! holds the evaluation. The rules here must stay identical to train.py; the
//! tests check both against fixtures that train.py wrote.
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
use candle_core::quantized::gguf_file;
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::xlm_roberta::{Config as XlmConfig, XLMRobertaModel};
use lake_core::engines::{Evidence, LabelScore, RouteInput, Routed, Router, TimeRange};
use lake_core::transcript::Transcript;
use serde::{Deserialize, Serialize};
use tokenizers::Tokenizer;

/// The head that finds media. Not a label: its passages are set aside.
pub const MEDIA: &str = "media";

/// The head that finds things to add to a list. Not a label either: such a
/// sentence is a reminder (see `E5Router::span_score`).
pub const LIST: &str = "list";
/// The label the list head counts towards.
const REMINDER: &str = "reminder";

/// The trained heads, written by models/router/train.py.
pub const HEADS_JSON: &str = include_str!("../../../models/router/heads.json");

/// Cosine similarity (e5 vectors) above which a personal example counts. Chosen
/// from the training spans: 99.9% of unrelated pairs fall below 0.88, while
/// rephrasings of one remark land at 0.92 to 0.97.
pub const NEAR: f32 = 0.88;
/// Written into each memory's provenance. A memory sorted by another router
/// is sorted again when the app next looks (see `needs_route`).
pub const ROUTER_ID: &str = "e5-router-v3";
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
    /// Media is on when the most media-like part of the clip, this share of
    /// its words, scores as media.
    pub media_share: f32,
    /// A passage with fewer words is neither a conversation nor media: a
    /// handful of words cannot say which ("Hello, test, test" is a mic test;
    /// "remind me to call mum", said while the TV is on, is not the TV).
    pub min_passage_words: usize,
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
            if l.id != MEDIA && l.id != LIST && lake_core::labels::def(&l.id).is_none() {
                bail!("router head {} is not a known label", l.id);
            }
        }
        Ok(h)
    }
}

fn sigmoid(z: f32) -> f32 {
    1.0 / (1.0 + (-z).exp())
}

/// A score of one head on the scale of another: `from` lands on `to`, 0 on 0
/// and 1 on 1 (train.py `onto`).
pub fn onto(p: f32, from: f32, to: f32) -> f32 {
    if p < from {
        p * (to / from)
    } else {
        to + (p - from) * ((1.0 - to) / (1.0 - from))
    }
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

/// A full stop after one of these does not end a sentence ("Dr. Halloran",
/// "z.B. morgen"). Lower case, without the final stop; train.py holds the same
/// list.
const ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "st", "mt", "jr", "sr", "vs", "lt", "col", "gen", "sgt",
    "capt", "e.g", "i.e", "bzw", "z.b", "ca", "nr", "pl", "kb",
];

/// Whether `s` ends in an abbreviation and its stop.
fn ends_in_abbreviation(s: &str) -> bool {
    let last = s.split_whitespace().next_back().unwrap_or("");
    match last.strip_suffix('.') {
        Some(stem) => ABBREVIATIONS.contains(&stem.to_lowercase().as_str()),
        None => false,
    }
}

/// Sentences of `text` as byte ranges: lines, then a split after `.`, `!` or
/// `?` followed by white space, unless the stop belongs to an abbreviation.
/// Each range is trimmed.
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
                // the rest of the white space
                let mut j = i + c.len_utf8();
                while let Some(&(k, d)) = iter.peek() {
                    if d.is_whitespace() {
                        iter.next();
                        j = k + d.len_utf8();
                    } else {
                        break;
                    }
                }
                prev = None;
                if j < line.len() && ends_in_abbreviation(&line[start..i]) {
                    continue;
                }
                push_trimmed(&mut out, line, base, start, i);
                start = j;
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
    /// Index of its first word among the clip's words.
    pub word: usize,
}

/// A passage: its text and the clip's words it covers (first, one past the last).
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub text: String,
    pub words: (usize, usize),
    /// Which stretch of unbroken speech (line of the text) it is in.
    pub line: usize,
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
    let mut at = 0usize; // words before the sentence being read
    for (a, b) in sentences(text) {
        let words = words_in(text, a, b);
        let here = at;
        at += words.len();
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
                    word: here + i,
                });
                i += r.run_step;
            }
            continue;
        }
        let s = match carry.take() {
            Some(c) => Span {
                text: format!("{} {}", c.text, &text[a..b]).trim().to_string(),
                start: c.start,
                word: c.word,
            },
            None => Span {
                text: text[a..b].to_string(),
                start: a,
                word: here,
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
///
/// A line break is a pause in the recording (`routing_text` starts a line
/// after `PAUSE_MS` of silence) and no passage runs across one: what the
/// wearer said before the film started is not part of the film.
pub fn chunks(text: &str, r: &SpanRules) -> Vec<Chunk> {
    let mut out: Vec<Chunk> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut n = 0usize;
    let mut at = 0usize; // words before the sentence being read
    let mut first = 0usize; // this line's passages start here
    let mut prev_end = 0usize;
    // a short tail joins the line's previous passage rather than standing alone
    let mut line = 0usize;
    #[allow(clippy::too_many_arguments)]
    fn close(
        out: &mut Vec<Chunk>,
        cur: &mut Vec<&str>,
        n: &mut usize,
        at: usize,
        first: usize,
        quarter: usize,
        line: usize,
    ) {
        if cur.is_empty() {
            return;
        }
        let tail = cur.join(" ");
        if out.len() > first && *n < quarter {
            let last = out.last_mut().unwrap();
            last.text.push(' ');
            last.text.push_str(&tail);
            last.words.1 = at;
        } else {
            out.push(Chunk {
                text: tail,
                words: (at - *n, at),
                line,
            });
        }
        cur.clear();
        *n = 0;
    }
    for (a, b) in sentences(text) {
        if text[prev_end..a].contains('\n') {
            close(
                &mut out,
                &mut cur,
                &mut n,
                at,
                first,
                r.chunk_words / 4,
                line,
            );
            first = out.len();
            line += 1;
        }
        prev_end = b;
        let s = &text[a..b];
        let w = s.split_whitespace().count();
        if !cur.is_empty() && n + w > r.chunk_words {
            out.push(Chunk {
                text: cur.join(" "),
                words: (at - n, at),
                line,
            });
            cur.clear();
            n = 0;
        }
        if w > r.chunk_words {
            let words: Vec<&str> = s.split_whitespace().collect();
            for (i, c) in words.chunks(r.chunk_words).enumerate() {
                let start = at + i * r.chunk_words;
                out.push(Chunk {
                    text: c.join(" "),
                    words: (start, start + c.len()),
                    line,
                });
            }
            at += w;
            continue;
        }
        cur.push(s);
        n += w;
        at += w;
    }
    close(
        &mut out,
        &mut cur,
        &mut n,
        at,
        first,
        r.chunk_words / 4,
        line,
    );
    out
}

/// A run of words, first to one past the last, counted over the whole text.
type WordRange = (usize, usize);

/// Silence after which the router's text starts a new line.
pub const PAUSE_MS: u32 = 5000;

/// The transcript as the router reads it: `Transcript::text`, with a line
/// break in place of the space wherever nobody spoke for `PAUSE_MS`. Byte
/// offsets and word order are those of `text()`.
pub fn routing_text(t: &Transcript) -> String {
    let mut s = String::new();
    let mut last_end: Option<u32> = None;
    for seg in &t.segments {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(end) = last_end {
            let paused = seg.start_ms.saturating_sub(end) >= PAUSE_MS;
            s.push(if paused { '\n' } else { ' ' });
        }
        s.push_str(text);
        last_end = Some(seg.end_ms);
    }
    s
}

/// Mean media score of the passages that score highest, up to `share` of the
/// clip's words: a film that plays for one minute of five counts, one odd
/// passage in a long evening of talk does not.
pub fn media_score(pm: &[f32], weights: &[f32], share: f32) -> f32 {
    let need = share * weights.iter().sum::<f32>();
    let mut order: Vec<usize> = (0..pm.len()).collect();
    // highest first; ties keep the clip's order, as numpy's stable sort does
    order.sort_by(|&a, &b| {
        pm[b]
            .partial_cmp(&pm[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let (mut got, mut total) = (0f32, 0f32);
    for i in order {
        let w = weights[i].min(need - got);
        total += pm[i] * w;
        got += w;
        if got >= need - 1e-6 {
            break;
        }
    }
    total / got.max(1e-6)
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
    /// `dir` holds config.json, tokenizer.json and the weights: `model.gguf`
    /// or, from Lake 0.4 and older, `model.safetensors`.
    pub fn load(dir: &Path, prefix: &str, max_tokens: usize) -> Result<Encoder> {
        let device = Device::Cpu;
        let cfg_text = std::fs::read_to_string(dir.join("config.json"))
            .with_context(|| format!("read {}", dir.join("config.json").display()))?;
        let cfg: XlmConfig =
            serde_json::from_str(&cfg_text).context("parse the embedder's config.json")?;
        let vb = weights(dir, &device)?;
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

    /// One unit vector per text, each read with the router's prefix.
    pub fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        self.embed_as(&self.prefix, texts)
    }

    /// One unit vector per text, each read with `prefix` before it (the model
    /// was trained with "query: " and "passage: ").
    pub fn embed_as(&self, prefix: &str, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        let mut order: Vec<usize> = (0..texts.len()).collect();
        order.sort_by_key(|&i| texts[i].len());
        let mut out: Vec<Vec<f32>> = vec![Vec::new(); texts.len()];
        for group in order.chunks(BATCH) {
            let inputs: Vec<String> = group
                .iter()
                .map(|&i| format!("{prefix}{}", texts[i]))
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

/// The smaller weights file Lake downloads, and the file of 16-bit floats
/// that Lake 0.4 and older downloaded. The labels and search results they give
/// measure the same (docs/ROUTER.md), so a folder that still has the older
/// file is used as it is.
const WEIGHTS_GGUF: &str = "model.gguf";
const WEIGHTS_SAFETENSORS: &str = "model.safetensors";

/// The encoder's weights as 32-bit floats, from whichever file `dir` holds.
fn weights(dir: &Path, device: &Device) -> Result<VarBuilder<'static>> {
    let gguf = dir.join(WEIGHTS_GGUF);
    if gguf.is_file() {
        return gguf_weights(&gguf, device).with_context(|| format!("open {}", gguf.display()));
    }
    // SAFETY: the file is Lake's own verified download and is not written
    // while the app runs. Its 16-bit floats are widened to 32 bits here.
    unsafe {
        VarBuilder::from_mmaped_safetensors(&[dir.join(WEIGHTS_SAFETENSORS)], DType::F32, device)
    }
    .with_context(|| format!("open {}", dir.join(WEIGHTS_SAFETENSORS).display()))
}

/// Every tensor of a GGUF file, expanded to 32-bit floats. The file only makes
/// the download smaller: the model then runs as it does from floats, at the
/// same speed.
fn gguf_weights(path: &Path, device: &Device) -> Result<VarBuilder<'static>> {
    let mut file = std::fs::File::open(path)?;
    let content = gguf_file::Content::read(&mut file)?;
    let mut tensors = HashMap::with_capacity(content.tensor_infos.len());
    for name in content.tensor_infos.keys() {
        let tensor = content
            .tensor(&mut file, name, device)?
            .dequantize(device)
            .with_context(|| format!("expand {name}"))?;
        tensors.insert(name.clone(), tensor);
    }
    Ok(VarBuilder::from_tensors(tensors, DType::F32, device))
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

/// What the heads say about one clip, before any rule or personal example.
struct Scored {
    spans: Vec<Span>,
    span_vecs: Vec<Vec<f32>>,
    clip_vec: Vec<f32>,
    chunks: Vec<Chunk>,
    /// Each passage's words (its weight in a mean).
    weights: Vec<f32>,
    /// Passage scores, by passage: label id -> one score per passage.
    passage: HashMap<String, Vec<f32>>,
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
        let mut learned: Learned = match lake_core::library::read_to_string(&path) {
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

    /// Embed a text's spans and passages and run the passage heads.
    fn score_text(&self, text: &str) -> Result<Scored> {
        let r = &self.heads.span;
        let mut sp = spans(text, r);
        if sp.is_empty() {
            sp.push(Span {
                text: text.trim().to_string(),
                start: 0,
                word: 0,
            });
        }
        let span_texts: Vec<String> = sp.iter().map(|s| s.text.clone()).collect();
        let span_vecs = self.vectors(&span_texts)?;
        let mut ch = chunks(text, r);
        if ch.is_empty() {
            ch.push(Chunk {
                text: text.trim().to_string(),
                words: (0, text.split_whitespace().count()),
                line: 0,
            });
        }
        // each passage: the mean of its own spans' vectors, plus its shape
        let mut feats: Vec<Vec<f32>> = Vec::new();
        for c in &ch {
            let mut csp: Vec<String> = spans(&c.text, r).into_iter().map(|s| s.text).collect();
            if csp.is_empty() {
                csp.push(c.text.clone());
            }
            let mut f = self.mean_vec(&self.vectors(&csp)?);
            if self.heads.shape_dims > 0 {
                f.extend_from_slice(&shape(&c.text)[..self.heads.shape_dims]);
            }
            feats.push(f);
        }
        let weights: Vec<f32> = ch
            .iter()
            .map(|c| ((c.words.1 - c.words.0) as f32).max(1.0))
            .collect();
        let passage = self
            .heads
            .labels
            .iter()
            .filter(|h| h.scope == "passage")
            .map(|h| {
                let p = feats
                    .iter()
                    .map(|f| sigmoid(dot(&h.weights, f) + h.bias))
                    .collect();
                (h.id.clone(), p)
            })
            .collect();
        let clip_vec = self.mean_vec(&span_vecs);
        Ok(Scored {
            spans: sp,
            span_vecs,
            clip_vec,
            chunks: ch,
            weights,
            passage,
        })
    }

    /// What a span head says about one span, before personal examples. A
    /// reminder is the higher of the reminder head and the list head, the list
    /// head's score first put on the reminder head's scale, so that the
    /// reminder threshold decides for both ("we're out of milk, put it on the
    /// list" is a reminder).
    fn span_score(&self, h: &HeadSpec, v: &[f32]) -> f32 {
        let p = sigmoid(dot(&h.weights, v) + h.bias);
        if h.id != REMINDER {
            return p;
        }
        match self.heads.labels.iter().find(|l| l.id == LIST) {
            Some(l) => {
                let q = sigmoid(dot(&l.weights, v) + l.bias);
                p.max(onto(q, l.threshold, h.threshold))
            }
            None => p,
        }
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
        Ok(self.route_inner(text, None)?.0)
    }

    /// The scores, and the ranges of the clip's words that are media.
    fn route_inner(
        &self,
        text: &str,
        t: Option<&Transcript>,
    ) -> Result<(Vec<LabelScore>, Vec<WordRange>)> {
        let s = self.score_text(text)?;
        let r = &self.heads.span;
        let threshold = |id: &str| {
            self.heads
                .labels
                .iter()
                .find(|h| h.id == id)
                .map(|h| h.threshold)
                .unwrap_or(1.0)
        };
        let n = s.chunks.len();
        // a handful of words is neither a conversation nor a film
        let passage = |id: &str| -> Vec<f32> {
            match s.passage.get(id) {
                Some(p) => p
                    .iter()
                    .zip(&s.weights)
                    .map(|(p, w)| {
                        if *w >= r.min_passage_words as f32 {
                            *p
                        } else {
                            0.0
                        }
                    })
                    .collect(),
                None => vec![0.0; n],
            }
        };

        // media first: its passages are set aside before anything else is read
        let pm = passage(MEDIA);
        let media = media_score(&pm, &s.weights, r.media_share);
        let media_on = media >= threshold(MEDIA);
        let mut own = vec![true; n];
        if media_on {
            for (o, p) in own.iter_mut().zip(&pm) {
                *o = *p < threshold(MEDIA);
            }
            // A film does not stop for a passage and go on: in a stretch of
            // speech without a pause that is two thirds media, the rest is the
            // same film, misheard.
            let lines = s.chunks.last().map_or(0, |c| c.line + 1);
            for line in 0..lines {
                let (mut all, mut media_words) = (0f32, 0f32);
                for i in (0..n).filter(|&i| s.chunks[i].line == line) {
                    all += s.weights[i];
                    if !own[i] {
                        media_words += s.weights[i];
                    }
                }
                if media_words * 3.0 >= all * 2.0 && media_words > 0.0 {
                    for i in (0..n).filter(|&i| s.chunks[i].line == line) {
                        own[i] = false;
                    }
                }
            }
        }
        let quiet: Vec<(usize, usize)> = s
            .chunks
            .iter()
            .zip(&own)
            .filter(|(_, o)| !**o)
            .map(|(c, _)| c.words)
            .collect();
        let mine: Vec<bool> = s
            .spans
            .iter()
            .map(|sp| !quiet.iter().any(|&(a, b)| a <= sp.word && sp.word < b))
            .collect();

        let mut out = Vec::new();
        for h in &self.heads.labels {
            if h.id == MEDIA || h.id == LIST {
                continue;
            }
            let (p, evidence) = if h.scope == "passage" {
                // over the wearer's own passages only
                let pc = passage(&h.id);
                let (mut total, mut words) = (0f32, 0f32);
                for i in (0..n).filter(|&i| own[i]) {
                    total += pc[i] * s.weights[i];
                    words += s.weights[i];
                }
                let p = if words > 0.0 { total / words } else { 0.0 };
                (self.personal(&h.id, p, &[&s.clip_vec]), None)
            } else {
                // the best of the wearer's own spans, after personal examples
                let mut top: Option<(f32, usize)> = None;
                for (j, v) in s.span_vecs.iter().enumerate().filter(|(j, _)| mine[*j]) {
                    let q = self.personal(&h.id, self.span_score(h, v), &[v]);
                    if top.is_none_or(|t| q > t.0) {
                        top = Some((q, j));
                    }
                }
                match top {
                    Some((q, j)) => {
                        let sp = &s.spans[j];
                        (
                            q,
                            Some(Evidence {
                                text: sp.text.clone(),
                                start_ms: t.and_then(|t| time_of(t, sp.start)),
                            }),
                        )
                    }
                    None => (0.0, None),
                }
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
        // Memory is what is left: on when no other label is, and the higher
        // the further every other label is from fitting.
        let specific = out.iter().map(|s| s.score).fold(0f32, f32::max);
        let none = out.iter().all(|s| !s.on);
        out.push(LabelScore {
            label: lake_core::labels::MEMORY.to_string(),
            score: 1.0 - specific,
            on: none,
            evidence: None,
        });
        let order = |id: &str| {
            lake_core::labels::LABELS
                .iter()
                .position(|l| l.id == id)
                .unwrap_or(usize::MAX)
        };
        out.sort_by_key(|s| order(&s.label));
        Ok((out, quiet))
    }
}

/// When each word of `t.text()` is said (start, end), in order. Segments whose
/// word times do not match their text are spread evenly over the segment.
pub fn word_times(t: &Transcript) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for seg in &t.segments {
        let n = seg.text.split_whitespace().count();
        if n == 0 {
            continue;
        }
        if seg.words.len() == n {
            out.extend(
                seg.words
                    .iter()
                    .map(|w| (w.start_ms, w.end_ms.max(w.start_ms))),
            );
        } else {
            let span = seg.end_ms.saturating_sub(seg.start_ms) as u64;
            for i in 0..n as u64 {
                out.push((
                    seg.start_ms + (span * i / n as u64) as u32,
                    seg.start_ms + (span * (i + 1) / n as u64) as u32,
                ));
            }
        }
    }
    out
}

/// Word ranges as time ranges, neighbours joined. A part runs from the end of
/// the word before it to the start of the word after it, so that a segment
/// the recogniser cut in the middle of a film scene falls wholly inside.
pub fn time_ranges(t: &Transcript, words: &[(usize, usize)], duration_ms: u64) -> Vec<TimeRange> {
    let times = word_times(t);
    let end_of_clip = u32::try_from(duration_ms).unwrap_or(u32::MAX);
    let mut out: Vec<TimeRange> = Vec::new();
    for &(a, b) in words {
        if a >= b || b > times.len() {
            continue;
        }
        let start_ms = if a == 0 { 0 } else { times[a - 1].1 };
        let end_ms = match times.get(b) {
            Some(next) => next.0,
            None => end_of_clip.max(times[b - 1].1),
        };
        match out.last_mut() {
            Some(last) if last.end_ms >= start_ms => last.end_ms = last.end_ms.max(end_ms),
            _ => out.push(TimeRange { start_ms, end_ms }),
        }
    }
    out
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

impl lake_core::engines::Embedder for E5Router {
    fn id(&self) -> &str {
        &self.heads.embedder
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        self.encoder.embed_as("passage: ", texts)
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        let mut v = self.encoder.embed_as("query: ", &[text])?;
        v.pop().ok_or_else(|| anyhow!("no vector for the query"))
    }
}

impl Router for E5Router {
    fn id(&self) -> &str {
        ROUTER_ID
    }

    fn route(&self, input: &RouteInput) -> Result<Routed> {
        let text = routing_text(input.transcript);
        let (scores, quiet) = self.route_inner(&text, Some(input.transcript))?;
        let media = time_ranges(input.transcript, &quiet, input.duration_ms);
        Ok(Routed { scores, media })
    }

    fn teach(&self, key: &str, input: &RouteInput, label: &str, on: Option<bool>) -> Result<()> {
        self.learned
            .lock()
            .unwrap()
            .examples
            .retain(|e| !(e.key == key && e.label == label));
        let Some(on) = on else { return Ok(()) };
        if label == lake_core::labels::MEMORY {
            // Memory has no head to teach. What does teach is the other side
            // of the same click: turning conversation off on this clip.
            return Ok(());
        }
        let Some(h) = self
            .heads
            .labels
            .iter()
            .find(|h| h.id == label && h.id != MEDIA && h.id != LIST)
        else {
            bail!("unknown label {label}");
        };
        let text = routing_text(input.transcript);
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
                .map(|v| self.span_score(h, v))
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
            let texts: Vec<&str> = ch.iter().map(|c| c.text.as_str()).collect();
            assert_eq!(texts, f.chunks, "chunks of {:?}", f.text);
            // every passage and span knows which of the clip's words it holds
            let words: Vec<&str> = f.text.split_whitespace().collect();
            for c in &ch {
                let own: Vec<&str> = c.text.split_whitespace().collect();
                assert_eq!(own, words[c.words.0..c.words.1], "words of {:?}", c.text);
            }
            for s in spans(&f.text, &r) {
                assert_eq!(
                    s.text.split_whitespace().next(),
                    words.get(s.word).copied(),
                    "first word of {:?}",
                    s.text
                );
            }
            for (c, want) in texts.iter().zip(&f.shapes) {
                let got = shape(c);
                for (g, w) in got.iter().zip(want) {
                    assert!((g - w).abs() < 1e-5, "shape of {c:?}: {got:?} vs {want:?}");
                }
            }
        }
    }

    #[test]
    fn an_abbreviation_does_not_end_a_sentence() {
        let text = "And his friend in blue here, Dr. Halloran, our customers. And they are guests, Edwin. Wir kommen z.B. morgen. Ask Mr. and Mrs. Kovacs. Ok.";
        let got: Vec<&str> = sentences(text)
            .into_iter()
            .map(|(a, b)| &text[a..b])
            .collect();
        assert_eq!(
            got,
            [
                "And his friend in blue here, Dr. Halloran, our customers.",
                "And they are guests, Edwin.",
                "Wir kommen z.B. morgen.",
                "Ask Mr. and Mrs. Kovacs.",
                "Ok.",
            ]
        );
        // at the very end the stop is a full stop after all
        let text = "I saw the Dr. Then I left.";
        assert_eq!(
            sentences(text).len(),
            1,
            "a known limit: \"Dr.\" mid-text never ends a sentence"
        );
        assert_eq!(sentences("Call the Dr.").len(), 1);
    }

    #[test]
    fn a_pause_ends_a_passage() {
        use lake_core::transcript::Segment;
        let seg = |start_ms: u32, end_ms: u32, text: &str| Segment {
            start_ms,
            end_ms,
            text: text.into(),
            speaker: None,
            speaker_id: None,
            words: Vec::new(),
        };
        let t = Transcript {
            segments: vec![
                seg(0, 3000, "Remind me to call mum."),
                seg(9000, 12_000, "You brought the wrong man."),
                seg(12_500, 14_000, "Sit down."),
                seg(14_000, 14_000, "  "),
            ],
            ..Default::default()
        };
        let text = routing_text(&t);
        assert_eq!(
            text,
            "Remind me to call mum.\nYou brought the wrong man. Sit down."
        );
        assert_eq!(text.len(), t.text().len(), "offsets are those of text()");
        let ch = chunks(&text, &rules());
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].words, (0, 5));
        assert_eq!(ch[1].text, "You brought the wrong man. Sit down.");
        assert_eq!(ch[1].words, (5, 12));
        // without the pause it is one passage, and a short tail joins it
        assert_eq!(chunks(&t.text(), &rules()).len(), 1);
    }

    #[test]
    fn media_is_the_most_media_like_fifth() {
        // one passage: its own score
        assert!((media_score(&[0.8], &[10.0], 0.2) - 0.8).abs() < 1e-6);
        // a film for a quarter of the clip is enough
        let pm = [0.1, 0.9, 0.1, 0.1];
        let w = [60.0, 60.0, 60.0, 60.0];
        assert!((media_score(&pm, &w, 0.2) - 0.9).abs() < 1e-6);
        // one odd passage in ten is not
        let mut pm = vec![0.1f32; 10];
        pm[3] = 0.9;
        let got = media_score(&pm, &[60.0; 10], 0.2);
        assert!((got - 0.5).abs() < 1e-6, "{got}");
    }

    #[test]
    fn media_parts_run_from_word_to_word() {
        use lake_core::transcript::{Segment, Word};
        let seg = |text: &str, t0: u32| Segment {
            start_ms: t0,
            end_ms: t0 + 1000 * text.split_whitespace().count() as u32,
            text: text.into(),
            speaker: None,
            speaker_id: None,
            words: text
                .split_whitespace()
                .enumerate()
                .map(|(i, w)| Word {
                    start_ms: t0 + 1000 * i as u32,
                    end_ms: t0 + 1000 * i as u32 + 600,
                    text: w.into(),
                    confidence: None,
                })
                .collect(),
        };
        let t = Transcript {
            segments: vec![seg("one two three", 0), seg("four five six seven", 10_000)],
            ..Default::default()
        };
        // words 3..7 are media: from the end of "three" to the end of the clip
        assert_eq!(
            time_ranges(&t, &[(3, 5), (5, 7)], 20_000),
            [TimeRange {
                start_ms: 2600,
                end_ms: 20_000
            }]
        );
        // words 0..2: from the start to where "three" begins
        assert_eq!(
            time_ranges(&t, &[(0, 2)], 20_000),
            [TimeRange {
                start_ms: 0,
                end_ms: 2000
            }]
        );
        // two parts stay two
        assert_eq!(time_ranges(&t, &[(0, 1), (4, 6)], 20_000).len(), 2);
        // word times that do not match the text: spread over the segment
        let mut loose = t.clone();
        loose.segments[1].words.clear();
        assert_eq!(word_times(&loose)[3], (10_000, 11_000));
        assert!(
            time_ranges(&t, &[(5, 9)], 20_000).is_empty(),
            "out of range"
        );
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
        // a head for every label but memory (which is what is left), and media
        for id in &ids {
            assert!(*id == MEDIA || *id == LIST || known.contains(id));
        }
        for id in &known {
            assert!(*id == lake_core::labels::MEMORY || ids.contains(id));
        }
        assert!(ids.contains(&MEDIA) && ids.contains(&LIST));
    }

    #[test]
    fn a_score_moves_onto_another_heads_scale() {
        assert!((onto(0.7, 0.7, 0.65) - 0.65).abs() < 1e-6);
        assert_eq!(onto(0.0, 0.7, 0.65), 0.0);
        assert!((onto(1.0, 0.7, 0.65) - 1.0).abs() < 1e-6);
        assert!(onto(0.69, 0.7, 0.65) < 0.65 && onto(0.71, 0.7, 0.65) > 0.65);
    }

    /// A small encoder with random weights, saved twice: as floats in
    /// `floats`, and in `packed` the way `examples/pack_embedder.rs` writes
    /// the file Lake downloads (the word table at 8 bits, the other matrices
    /// as 16-bit floats).
    fn tiny_encoder(floats: &Path, packed: &Path) -> XlmConfig {
        use candle_core::quantized::{GgmlDType, QTensor};
        let cfg: XlmConfig = serde_json::from_str(
            r#"{"hidden_size": 32, "layer_norm_eps": 1e-5, "attention_probs_dropout_prob": 0.0,
                "hidden_dropout_prob": 0.0, "num_attention_heads": 4,
                "position_embedding_type": "absolute", "intermediate_size": 64,
                "hidden_act": "gelu", "num_hidden_layers": 2, "vocab_size": 96,
                "max_position_embeddings": 32, "type_vocab_size": 1, "pad_token_id": 1}"#,
        )
        .unwrap();
        let made = candle_nn::VarMap::new();
        XLMRobertaModel::new(
            &cfg,
            VarBuilder::from_varmap(&made, DType::F32, &Device::Cpu),
        )
        .unwrap();
        made.save(floats.join(WEIGHTS_SAFETENSORS)).unwrap();
        let vars = made.data().lock().unwrap();
        let tensors: Vec<(String, QTensor)> = vars
            .iter()
            .map(|(name, var)| {
                let kind = match var.rank() {
                    2 if name.ends_with("word_embeddings.weight") => GgmlDType::Q8_0,
                    2 => GgmlDType::F16,
                    _ => GgmlDType::F32,
                };
                (name.clone(), QTensor::quantize(var, kind).unwrap())
            })
            .collect();
        let named: Vec<(&str, &QTensor)> = tensors.iter().map(|(n, t)| (n.as_str(), t)).collect();
        let mut out = std::fs::File::create(packed.join(WEIGHTS_GGUF)).unwrap();
        gguf_file::write(&mut out, &[], &named).unwrap();
        cfg
    }

    /// A folder whose weights are the GGUF file loads, every tensor comes back
    /// as 32-bit floats, and the encoder answers as it does from the float
    /// file: the rounding moves a vector by far less than one label or one
    /// search result turns on.
    #[test]
    fn packed_weights_give_the_vectors_of_the_float_file() {
        let floats = tempfile::tempdir().unwrap();
        let packed = tempfile::tempdir().unwrap();
        let cfg = tiny_encoder(floats.path(), packed.path());
        let vector = |dir: &Path| -> Vec<f32> {
            let model = XLMRobertaModel::new(&cfg, weights(dir, &Device::Cpu).unwrap()).unwrap();
            let ids = Tensor::new(&[[0u32, 17, 40, 95, 63, 2]], &Device::Cpu).unwrap();
            let mask = ids.ones_like().unwrap();
            let types = ids.zeros_like().unwrap();
            let out = model
                .forward(&ids, &mask, &types, None, None, None)
                .unwrap();
            assert_eq!(out.dtype(), DType::F32);
            normalized(
                out.mean(1)
                    .unwrap()
                    .flatten_all()
                    .unwrap()
                    .to_vec1()
                    .unwrap(),
            )
        };
        let (a, b) = (vector(floats.path()), vector(packed.path()));
        assert_eq!(a.len(), 32);
        assert!(
            dot(&a, &b) > 0.9995,
            "cosine {} between the float and the packed weights",
            dot(&a, &b)
        );
        assert_ne!(a, b, "the packed file was not the one read");
    }

    /// The GGUF file is the one read when a folder holds both.
    #[test]
    fn the_packed_file_wins_over_an_older_float_file() {
        let dir = tempfile::tempdir().unwrap();
        tiny_encoder(dir.path(), dir.path());
        std::fs::write(dir.path().join(WEIGHTS_SAFETENSORS), b"not a model").unwrap();
        assert!(weights(dir.path(), &Device::Cpu).is_ok());
    }

    /// With the model installed (LAKE_ROUTER_MODEL=<dir with the three files>):
    /// the Rust scores equal train.py's on its fixtures, and the held-out
    /// clips score as train.py reported. train.py reads the float weights;
    /// from the file Lake downloads, whose word table is at 8 bits, a score
    /// comes out up to 0.004 away, so that folder is held to 0.01.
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
            media_words: Vec<(usize, usize)>,
        }
        let wants: Vec<Want> =
            serde_json::from_str(include_str!("../../../models/router/fixtures/scores.json"))
                .unwrap();
        let tmp = std::env::temp_dir().join(format!("lake-router-test-{}", std::process::id()));
        let r = E5Router::open(Path::new(&dir), &tmp).unwrap();
        let tolerance = if Path::new(&dir).join(WEIGHTS_GGUF).is_file() {
            1e-2
        } else {
            2e-3
        };
        let mut worst = 0f32;
        for w in &wants {
            let (got, quiet) = r.route_inner(&w.text, None).unwrap();
            assert_eq!(quiet, w.media_words, "media passages of {:?}", w.text);
            for g in &got {
                let d = (g.score - w.scores[&g.label]).abs();
                worst = worst.max(d);
                assert!(
                    d < tolerance,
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

    /// With the model installed: what real clips have shown. A film in the
    /// room is a memory and nothing else, and all of it is set aside; the
    /// wearer's own words before it keep their labels; a mic test is a memory.
    #[test]
    fn every_clip_has_a_label_and_a_films_lines_are_nobodys_reminder() {
        let Ok(dir) = std::env::var("LAKE_ROUTER_MODEL") else {
            return;
        };
        let tmp = std::env::temp_dir().join(format!("lake-router-film-{}", std::process::id()));
        let r = E5Router::open(Path::new(&dir), &tmp).unwrap();
        let on = |text: &str| -> Vec<String> {
            r.route_text(text)
                .unwrap()
                .into_iter()
                .filter(|s| s.on)
                .map(|s| s.label)
                .collect()
        };
        // written for this test in the manner of a crime film; not a quotation
        let film = "You brought the wrong man to my table, Victor. Sit down. I said sit down. \
            Twenty years I have run this town and nobody, nobody, walks into my house and tells me how it is going to be. \
            You think the Albanians frighten me? I buried their fathers. Now listen to me very carefully, my friend. \
            Remind me to send flowers to your widow. Tomorrow morning you will go to the docks, you will find Dmitri, \
            and you will tell him the deal is off. And if he asks why, you tell him to look in the freezer. \
            Is that a threat? No, darling. That is a promise. Get him out of my sight. With pleasure, boss.";
        assert_eq!(on(film), ["memory"], "a film scene");
        assert!(!r.route_inner(film, None).unwrap().1.is_empty());
        let note = "Note to self. Remind me to call the dentist tomorrow morning about the crown.";
        assert_eq!(on(note), ["reminder"]);
        // a pause between them, as there is when a film starts after a note
        let both = format!("{note}\n{film}");
        assert_eq!(
            on(&both),
            ["reminder"],
            "the wearer's reminder, then the film"
        );
        for test in [
            "Hello test test test.",
            "Testing. Testing",
            "One, two, three, four. Five. Okay.",
        ] {
            assert_eq!(on(test), ["memory"], "{test:?}");
        }
        // something to add to a list is a reminder
        assert_eq!(
            on("We're out of milk and eggs, put them on the shopping list."),
            ["reminder"]
        );
        // a thought said alone is a memory too
        assert_eq!(
            on("I think the hallway would feel warmer in green. Maybe a darker one by the stairs."),
            ["memory"]
        );
        // the film's own "remind me" is not the evidence for anything
        let (scores, quiet) = r.route_inner(&both, None).unwrap();
        assert!(!quiet.is_empty());
        let reminder = scores.iter().find(|s| s.label == "reminder").unwrap();
        assert!(reminder.evidence.as_ref().unwrap().text.contains("dentist"));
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
        // This user means "to do" by a bare list for the garage; Lake does not
        // see a reminder in it.
        let taught = "Garage on Thursday: winter tyres, wiper blades, and the oil.";
        let similar = "Garage Thursday, winter tyres, new wipers and an oil change.";
        let unrelated = "We should paint the hallway green, it would feel warmer.";
        let label = "reminder";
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
        assert!(
            after_taught.on,
            "the corrected clip itself is now a reminder"
        );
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
        // memory has no head: saying so by hand is kept by the memory, not here
        r.teach("m1", &input, "memory", Some(true)).unwrap();
        assert!(r.teach("m1", &input, "media", Some(true)).is_err());
        assert!(r.teach("m1", &input, "list", Some(true)).is_err());
        r.save().unwrap();
        let _ = std::fs::remove_dir_all(tmp);
    }
}
