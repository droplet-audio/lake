//! lake-core: everything about a memory that does not depend on a GUI or on
//! a particular ML engine. See docs/ARCHITECTURE.md in the repository.
pub mod clip_note;
pub mod config;
pub mod connections;
pub mod edit;
pub mod engines;
pub mod events;
pub mod export;
pub mod hooks;
pub mod index;
pub mod labels;
pub mod library;
pub mod markdown;
pub mod memory;
pub mod needs;
pub mod pipeline;
pub mod plugins;
pub mod prompts;
pub mod rules;
pub mod search;
pub mod searches;
pub mod speakers;
pub mod transcript;
pub mod trash;
pub mod vault;
pub mod working;

pub use config::Config;
pub use index::Index;
pub use library::Library;
pub use memory::Memory;
pub use transcript::Transcript;

pub const LAKE_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Schema version written into memory.json and transcript.json.
pub const SCHEMA: u32 = 1;

/// RFC 3339 timestamp of now, UTC.
pub fn now_rfc3339() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}
