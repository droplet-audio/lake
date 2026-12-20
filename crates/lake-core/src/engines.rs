//! The traits the pipeline needs from ML backends. `lake-ml` implements them;
//! the core never depends on a particular engine.
use anyhow::Result;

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

#[derive(Debug, Clone)]
pub struct ClassifyInput<'a> {
    pub text: &'a str,
    pub duration_ms: u64,
    pub word_count: usize,
    pub speakers: usize,
}

#[derive(Debug, Clone)]
pub struct Scored {
    pub category: String,
    pub score: f32,
}

pub trait Classifier: Send {
    fn id(&self) -> &str;
    /// Categories with scores, best first.
    fn classify(&self, input: &ClassifyInput) -> Result<Vec<Scored>>;
    /// A confirmed example: the user set `category` on a memory with this text.
    fn learn(&mut self, input: &ClassifyInput, category: &str) -> Result<()>;
    /// The user moved a memory away from a category they had set before.
    fn unlearn(&mut self, _input: &ClassifyInput, _category: &str) -> Result<()> {
        Ok(())
    }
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
    pub classifier: &'a mut dyn Classifier,
    pub enricher: &'a dyn Enricher,
    /// Speaker labels; without one the "speakers" stage waits (pending) and
    /// runs once the models are there.
    pub diarizer: Option<&'a dyn crate::speakers::Diarizer>,
}
