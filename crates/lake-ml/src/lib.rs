//! lake-ml: the engines behind Lake. Speech recognition through sherpa-onnx
//! (Parakeet, Whisper, Moonshine) with Silero VAD, the memory router
//! (multilingual-e5-base with trained heads, learns from corrections), a
//! heuristic enricher, speaker diarization, and the model manager.
#[cfg(feature = "sherpa")]
pub mod diarize;
pub mod enrich;
#[cfg(feature = "engines")]
pub mod models;
#[cfg(feature = "sherpa")]
pub mod ort;
#[cfg(feature = "engines")]
pub mod router;
pub mod sentence;
#[cfg(feature = "sherpa")]
pub mod sherpa;

pub use enrich::HeuristicEnricher;
#[cfg(feature = "engines")]
pub use models::{ModelManager, ModelSpec};
#[cfg(feature = "engines")]
pub use router::E5Router;
