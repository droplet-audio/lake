//! lake-ml: the engines behind Lake. Speech recognition through sherpa-onnx
//! (Parakeet, Whisper, Moonshine) with Silero VAD, a classifier that learns
//! from corrections, a heuristic enricher, speaker diarization, and the
//! model manager.
pub mod classify;
#[cfg(feature = "sherpa")]
pub mod diarize;
pub mod enrich;
pub mod models;
#[cfg(feature = "sherpa")]
pub mod ort;
#[cfg(feature = "sherpa")]
pub mod sherpa;

pub use classify::BowClassifier;
pub use enrich::HeuristicEnricher;
pub use models::{ModelManager, ModelSpec};
