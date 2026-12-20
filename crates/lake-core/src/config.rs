use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// `lake.toml` in the library root.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub library: LibraryConfig,
    pub models: ModelsConfig,
    pub export: ExportConfig,
    pub hooks: HooksConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryConfig {
    pub format: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelsConfig {
    /// Model id from the manifest.
    pub transcriber: String,
    pub vad: String,
    /// Model id of the text embedder the router sorts memories with.
    pub router: String,
    /// BCP-47 code or "auto".
    pub language: String,
    /// Threads for the recogniser; 0 = physical cores minus two.
    pub threads: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportConfig {
    pub enabled: bool,
    /// Folder (an Obsidian vault, a notes folder).
    pub path: String,
    /// Sub-folder inside `path` for Lake's notes.
    pub folder: String,
    /// "obsidian" or "markdown".
    pub template: String,
    pub attach_audio: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HooksConfig {
    pub enabled: bool,
    pub timeout_seconds: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            library: LibraryConfig { format: 1 },
            models: ModelsConfig::default(),
            export: ExportConfig::default(),
            hooks: HooksConfig::default(),
        }
    }
}

impl Default for LibraryConfig {
    fn default() -> Self {
        LibraryConfig { format: 1 }
    }
}

impl Default for ModelsConfig {
    fn default() -> Self {
        ModelsConfig {
            transcriber: "parakeet-tdt-0.6b-v3-int8".into(),
            vad: "silero-vad".into(),
            router: "multilingual-e5-base".into(),
            language: "auto".into(),
            threads: 0,
        }
    }
}

impl Default for ExportConfig {
    fn default() -> Self {
        ExportConfig {
            enabled: false,
            path: String::new(),
            folder: "Lake".into(),
            template: "obsidian".into(),
            attach_audio: true,
        }
    }
}

impl Default for HooksConfig {
    fn default() -> Self {
        HooksConfig {
            enabled: true,
            timeout_seconds: 60,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self).context("serialise config")?;
        crate::library::write_atomic(path, text.as_bytes())
    }
}
