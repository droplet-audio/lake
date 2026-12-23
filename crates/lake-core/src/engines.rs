//! The traits the pipeline needs from ML backends. `lake-ml` implements them;
//! the core never depends on a particular engine.
use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::transcript::Transcript;

pub trait Transcriber: Send + Sync {
    /// Engine id, e.g. "sherpa-onnx".
    fn id(&self) -> &str;
    /// Model id from the manifest.
    fn model(&self) -> &str;
    /// `pcm` is mono at 16 kHz. `progress` gets 0..1.
    fn transcribe(
        &self,
        pcm: &[f32],
        language: Option<&str>,
        progress: &mut dyn FnMut(f32),
    ) -> Result<Transcript>;
}

/// What the router reads: the transcript, with its word times so a label's
/// evidence can point at the moment it was said.
#[derive(Debug, Clone, Copy)]
pub struct RouteInput<'a> {
    pub transcript: &'a Transcript,
    pub duration_ms: u64,
}

/// Where in the clip a label came from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    /// The span of the transcript that carried the label.
    pub text: String,
    /// When that span starts in the audio, if word times are known.
    #[serde(default)]
    pub start_ms: Option<u32>,
}

/// One label's verdict for a clip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelScore {
    pub label: String,
    /// 0..1, comparable across clips for the same label.
    pub score: f32,
    /// Score at or above the label's threshold.
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
}

/// A stretch of the recording, in milliseconds from its start.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimeRange {
    pub start_ms: u32,
    pub end_ms: u32,
}

impl TimeRange {
    pub fn holds(&self, ms: u32) -> bool {
        self.start_ms <= ms && ms < self.end_ms
    }
}

/// The router's verdict on a clip.
#[derive(Debug, Clone, Default)]
pub struct Routed {
    /// One score per known label, in `LABELS` order.
    pub scores: Vec<LabelScore>,
    /// The parts that came from a screen or a speaker (a film, the radio), in
    /// order. Their words are someone else's: no other label, no action item
    /// and no name is read from them.
    pub media: Vec<TimeRange>,
}

impl Routed {
    /// A clip in which nothing was said: a memory, and nothing more specific.
    pub fn nothing_said() -> Routed {
        Routed {
            scores: crate::labels::LABELS
                .iter()
                .map(|l| {
                    let memory = l.id == crate::labels::MEMORY;
                    LabelScore {
                        label: l.id.to_string(),
                        score: if memory { 1.0 } else { 0.0 },
                        on: memory,
                        evidence: None,
                    }
                })
                .collect(),
            media: Vec::new(),
        }
    }
}

/// Sorts a memory into labels (see `labels::LABELS`), at least one, several where they fit. Shared
/// between the pipeline and the app's commands, so it takes `&self` throughout
/// and keeps its own lock around what it learns.
pub trait Router: Send + Sync {
    /// Engine id, e.g. "e5-router-v3".
    fn id(&self) -> &str;
    fn route(&self, input: &RouteInput) -> Result<Routed>;
    /// The user said `label` is (`Some(true)`) or is not (`Some(false)`) on the
    /// memory `key`, or took back what they said before (`None`).
    fn teach(&self, key: &str, input: &RouteInput, label: &str, on: Option<bool>) -> Result<()>;
    fn save(&self) -> Result<()>;
}

/// Turns text into a vector whose direction is its meaning, so a search can
/// find a passage that says the same thing in other words. A passage and a
/// query are embedded differently, as the model was trained.
pub trait Embedder: Send + Sync {
    /// Model id, e.g. "multilingual-e5-base". Vectors of different models
    /// cannot be compared.
    fn id(&self) -> &str;
    /// One unit vector per passage.
    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>>;
    /// The unit vector of what a person typed.
    fn embed_query(&self, text: &str) -> Result<Vec<f32>>;
}

#[derive(Debug, Clone, Default)]
pub struct Enrichment {
    pub title: String,
    pub summary: Option<String>,
    pub actions: Vec<String>,
    pub tags: Vec<String>,
    pub people: Vec<String>,
}

/// What the enricher reads.
#[derive(Debug, Clone, Copy)]
pub struct EnrichInput<'a> {
    pub transcript: &'a Transcript,
    pub duration_ms: u64,
    /// Parts of the clip that are a film, the radio or another programme
    /// (`Routed::media`).
    /// The title may quote them when nothing else was said; action items and
    /// names never come from them.
    pub media: &'a [TimeRange],
    /// Where the button press that made a Droplet clip falls, in ms from its
    /// start (`Memory::pressed_at`): what the person kept the clip for was
    /// said around it. None for a file.
    pub press_ms: Option<u32>,
}

pub trait Enricher: Send + Sync {
    fn id(&self) -> &str;
    fn enrich(&self, input: &EnrichInput) -> Result<Enrichment>;
}

pub struct Engines<'a> {
    pub transcriber: &'a dyn Transcriber,
    /// None while the router's model is not installed: memories still get
    /// transcribed and their "route" stage waits.
    pub router: Option<&'a dyn Router>,
    pub enricher: &'a dyn Enricher,
    /// Speaker labels; without one the "speakers" stage waits (pending) and
    /// runs once the models are there.
    pub diarizer: Option<&'a dyn crate::speakers::Diarizer>,
    /// None while its model is not installed: memories are still found by
    /// their words, and get their vectors once it is.
    pub embedder: Option<&'a dyn Embedder>,
}
