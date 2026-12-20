use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// `lake.toml` in the library root.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub library: LibraryConfig,
    pub models: ModelsConfig,
    pub categories: Vec<Category>,
    pub export: ExportConfig,
    pub hooks: HooksConfig,
    pub droplet: DropletConfig,
    pub audio: AudioConfig,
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
    pub format: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelsConfig {
    /// Model id from the manifest.
    pub transcriber: String,
    pub vad: String,
    /// BCP-47 code or "auto".
    pub language: String,
    /// Threads for the recogniser; 0 = physical cores minus two.
    pub threads: usize,
    /// Label who is speaking (downloads two small models, 33 MB).
    pub speakers: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Category {
    pub name: String,
    #[serde(default)]
    pub description: String,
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
            categories: default_categories(),
            export: ExportConfig::default(),
            hooks: HooksConfig::default(),
            droplet: DropletConfig::default(),
            audio: AudioConfig::default(),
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

pub fn default_categories() -> Vec<Category> {
    let c = |name: &str, description: &str| Category {
        name: name.into(),
        description: description.into(),
    };
    vec![
        c("Meeting", "A planned discussion with two or more people about work: agenda, decisions, status, next steps, project names, deadlines."),
        c("Conversation", "An informal talk with one or more people: catching up, stories, opinions, everyday plans, small talk."),
        c("Note to self", "The wearer speaking alone to remember something: a reminder, a thought, a list, a short memo."),
        c("Idea", "A new idea being worked out aloud: what if, we could, a concept, a design, a plan that does not exist yet."),
        c("Call", "A phone or video call: one side clearly audible, greetings, 'can you hear me', hanging up."),
        c("Talk or lecture", "One person speaking at length to an audience: a presentation, a class, a talk, a sermon, a tour."),
        c("Task", "Things to do: errands, shopping, chores, appointments, instructions to follow, deadlines to meet."),
        c("Other", "Anything else: media playing, ambient sound, music, unclear audio."),
    ]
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

    pub fn category_names(&self) -> Vec<String> {
        self.categories.iter().map(|c| c.name.clone()).collect()
    }
}
