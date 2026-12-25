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
    pub droplet: DropletConfig,
    pub audio: AudioConfig,
    pub rules: RulesConfig,
    pub search: SearchConfig,
    /// Connections the person set up, by id (docs/CONNECTIONS.md). Keys are
    /// never here: they are in the system keychain.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub connections: std::collections::BTreeMap<String, crate::connections::Setup>,
    /// Labels the person made (`[[labels]]`), beside the ones Lake has.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<crate::labels::OwnLabel>,
}

/// Cleaning the audio before it is transcribed. The source file is never
/// changed; this only shapes what the recogniser hears.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Master switch. Off: the plain channel average, as before.
    pub clean: bool,
    /// Find and notch steady tones (lamp, mains, fan whine).
    pub remove_hum: bool,
    /// High-pass corner in Hz (0 = off).
    pub highpass_hz: f32,
    /// Droplet clips: merge the two mics into one (align, weight, reject
    /// rubbing on one port).
    pub merge_mics: bool,
    /// Reduce steady background noise.
    pub denoise: bool,
    /// Most the noise reduction may cut, in dB.
    pub denoise_max_db: f32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        AudioConfig {
            clean: true,
            remove_hum: true,
            highpass_hz: 70.0,
            merge_mics: true,
            denoise: true,
            denoise_max_db: 12.0,
        }
    }
}

/// The Droplet recorder on USB.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DropletConfig {
    /// Copy new clips into the library as soon as a Droplet is plugged in.
    pub auto_sync: bool,
    /// Remove a clip from the Droplet once its copy has been read back whole.
    pub delete_after_sync: bool,
}

impl Default for DropletConfig {
    fn default() -> Self {
        DropletConfig {
            auto_sync: true,
            delete_after_sync: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryConfig {
    /// The format the library is written in. A Lake that reads only older
    /// ones refuses to open it (`library::NewerLibrary`).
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
    /// Name of the folder in the models directory that holds the title
    /// model; without that folder a title is the clip's first sentence.
    pub titler: String,
    /// BCP-47 code or "auto".
    pub language: String,
    /// Threads for the recogniser; 0 = physical cores minus two.
    pub threads: usize,
    /// Label who is speaking (downloads two small models, 33 MB).
    pub speakers: bool,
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

/// Rules live in `<library>/rules/`; only their switches are kept here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RulesConfig {
    /// Ids of the rules that are switched off.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
    /// Steps the person said need not ask before sending any more, as
    /// `<rule id>/<step>` (docs/RULES.md, "Asking before a step sends").
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ask_off: Vec<String>,
}

/// Search itself has no settings; this is about what Lake keeps of its use.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    /// Keep past searches and the result opened from each in
    /// `<library>/searches.jsonl`, on this computer.
    pub remember: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        SearchConfig { remember: true }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            library: LibraryConfig {
                format: crate::library::FORMAT_PLAIN,
            },
            models: ModelsConfig::default(),
            export: ExportConfig::default(),
            hooks: HooksConfig::default(),
            droplet: DropletConfig::default(),
            audio: AudioConfig::default(),
            rules: RulesConfig::default(),
            search: SearchConfig::default(),
            connections: Default::default(),
            labels: Vec::new(),
        }
    }
}

impl Default for LibraryConfig {
    fn default() -> Self {
        LibraryConfig {
            format: crate::library::FORMAT_PLAIN,
        }
    }
}

impl Default for ModelsConfig {
    fn default() -> Self {
        ModelsConfig {
            transcriber: "parakeet-tdt-0.6b-v3-int8".into(),
            vad: "silero-vad".into(),
            router: "multilingual-e5-base".into(),
            titler: "flan-t5-title".into(),
            language: "auto".into(),
            threads: 0,
            speakers: true,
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
