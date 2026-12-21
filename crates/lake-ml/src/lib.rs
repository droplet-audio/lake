//! lake-ml: the engines behind Lake. Speech recognition through sherpa-onnx
//! (Parakeet, Whisper, Moonshine) with Silero VAD, the memory router
//! (multilingual-e5-base with trained heads, learns from corrections), a
//! heuristic enricher, and the model manager.
pub mod enrich;
pub mod models;
pub mod router;
#[cfg(feature = "sherpa")]
pub mod sherpa;

pub use enrich::HeuristicEnricher;
pub use models::{ModelManager, ModelSpec};
pub use router::E5Router;
