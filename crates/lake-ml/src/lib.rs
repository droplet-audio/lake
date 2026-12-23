//! lake-ml: the engines behind Lake. Speech recognition through sherpa-onnx
//! (Parakeet, Whisper, Moonshine) with Silero VAD, the memory router
//! (multilingual-e5-base with trained heads, learns from corrections), a
//! heuristic enricher, titles from a tiny language model or a flan-t5,
//! speaker diarization, and the model manager.
#[cfg(feature = "sherpa")]
pub mod diarize;
pub mod enrich;
pub mod models;
#[cfg(feature = "sherpa")]
pub mod ort;
pub mod router;
#[cfg(feature = "sherpa")]
pub mod sherpa;
pub mod title;
pub mod title_t5;

pub use enrich::HeuristicEnricher;
pub use models::{ModelManager, ModelSpec};
pub use router::E5Router;
pub use title::{Titler, TitlingEnricher};
