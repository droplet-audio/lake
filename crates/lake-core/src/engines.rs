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

/// Sorts a memory into labels (see `labels::LABELS`), several at once. Shared
/// between the pipeline and the app's commands, so it takes `&self` throughout
/// and keeps its own lock around what it learns.
pub trait Router: Send + Sync {
    /// Engine id, e.g. "e5-router-v1".
    fn id(&self) -> &str;
    /// One score per known label, in `LABELS` order.
    fn route(&self, input: &RouteInput) -> Result<Vec<LabelScore>>;
    /// The user said `label` is (`Some(true)`) or is not (`Some(false)`) on the
    /// memory `key`, or took back what they said before (`None`).
    fn teach(&self, key: &str, input: &RouteInput, label: &str, on: Option<bool>) -> Result<()>;
    fn save(&self) -> Result<()>;
}

#[derive(Debug, Clone, Default)]
pub struct Enrichment {
    pub title: String,
    pub summary: Option<String>,
    pub actions: Vec<String>,
    pub tags: Vec<String>,
    pub people: Vec<String>,
}

pub trait Enricher: Send + Sync {
    fn id(&self) -> &str;
    fn enrich(&self, transcript: &Transcript, duration_ms: u64) -> Result<Enrichment>;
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
}
