use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::engines::LabelScore;

/// One memory (`memory.json`): the record of an imported clip after Lake has
/// worked on it. Files are the truth; the SQLite index is derived from them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Memory {
    pub schema: u32,
    /// ULID, also the suffix of the directory name.
    pub id: String,
    pub source: Source,
    /// When Lake imported it (RFC 3339, UTC).
    pub created_at: String,
    /// When the recording started, if known (RFC 3339, UTC).
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub start_estimated: bool,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub title: String,
    /// The user typed this title: Lake never replaces it, also when the
    /// memory is transcribed again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub title_by_user: bool,
    /// What the memory is: label ids from `labels::LABELS`, in that order.
    /// The router's verdict with the user's overrides applied.
    #[serde(default)]
    pub labels: Vec<String>,
    /// The router's last verdict on every label, with the evidence.
    #[serde(default)]
    pub routing: Vec<LabelScore>,
    /// Labels the user turned on (true) or off (false) by hand. Lake never
    /// overrides these, also when it routes the memory again.
    #[serde(default)]
    pub label_overrides: BTreeMap<String, bool>,
    /// Labels a hook script added.
    #[serde(default)]
    pub hook_labels: Vec<String>,
    /// Before labels: the one category the old classifier picked. Read from
    /// older memory.json files, never set any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_confidence: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_source: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub people: Vec<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub actions: Vec<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub consent: Consent,
    #[serde(default)]
    pub stages: BTreeMap<String, StageState>,
    #[serde(default)]
    pub provenance: Provenance,
    #[serde(default)]
    pub exports: Vec<ExportRecord>,
    /// Free-form properties added by hooks; exported as note properties.
    #[serde(default)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Source {
    /// "file" or "droplet".
    pub kind: String,
    #[serde(default)]
    pub original_name: Option<String>,
    #[serde(default)]
    pub original_path: Option<String>,
    /// File name of the copy inside the memory directory (e.g. `source.m4a`).
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub device_serial: Option<String>,
    #[serde(default)]
    pub clip_id: Option<u32>,
    #[serde(default)]
    pub clip_start_unix: Option<u32>,
    #[serde(default)]
    pub flags: Vec<String>,
    /// SHA-256 of the source audio as it was imported. Importing the same
    /// bytes again finds this memory instead of making a second one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl Source {
    /// A clip from a Droplet: synced by Lake into `<library>/droplet/`, or
    /// named the way the Droplet names its clips.
    pub fn is_droplet(&self) -> bool {
        if self.kind == "droplet" || self.device_serial.is_some() {
            return true;
        }
        let in_droplet_dir = self.original_path.as_deref().is_some_and(|p| {
            std::path::Path::new(p)
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case("droplet"))
        });
        let named = self
            .original_name
            .as_deref()
            .is_some_and(|n| n.starts_with("Droplet "));
        in_droplet_dir || named
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Consent {
    #[default]
    Unknown,
    Announced,
    OneParty,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageState {
    /// "pending", "done" or "failed".
    pub state: String,
    pub at: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Provenance {
    #[serde(default)]
    pub lake_version: String,
    #[serde(default)]
    pub transcriber: Option<String>,
    #[serde(default)]
    pub transcriber_model: Option<String>,
    #[serde(default)]
    pub classifier: Option<String>,
    /// The router that set `routing`, e.g. "e5-router-v1".
    #[serde(default)]
    pub router: Option<String>,
    #[serde(default)]
    pub route_ms: Option<f32>,
    #[serde(default)]
    pub enricher: Option<String>,
    #[serde(default)]
    pub transcribe_seconds: Option<f32>,
    /// Speaker models, e.g. "pyannote-segmentation-3.0+wespeaker-resnet34-lm".
    #[serde(default)]
    pub diarizer: Option<String>,
    #[serde(default)]
    pub diarize_seconds: Option<f32>,
    /// What audio preparation found and did before transcription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_prep: Option<lake_audio::PrepReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportRecord {
    pub target: String,
    pub path: String,
    pub at: String,
    /// SHA-256 of what Lake wrote, so a user edit is never overwritten.
    pub sha256: String,
}

impl Memory {
    pub fn new(id: String, source: Source) -> Self {
        Memory {
            schema: crate::SCHEMA,
            id,
            source,
            created_at: crate::now_rfc3339(),
            started_at: None,
            start_estimated: false,
            duration_ms: 0,
            title: String::new(),
            title_by_user: false,
            labels: Vec::new(),
            routing: Vec::new(),
            label_overrides: BTreeMap::new(),
            hook_labels: Vec::new(),
            category: None,
            category_confidence: None,
            category_source: None,
            tags: Vec::new(),
            people: Vec::new(),
            summary: None,
            actions: Vec::new(),
            language: None,
            consent: Consent::Unknown,
            stages: BTreeMap::new(),
            provenance: Provenance {
                lake_version: crate::LAKE_VERSION.into(),
                ..Default::default()
            },
            exports: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    pub fn stage_done(&self, stage: &str) -> bool {
        self.stages
            .get(stage)
            .map(|s| s.state == "done")
            .unwrap_or(false)
    }

    pub fn mark(&mut self, stage: &str, state: &str, error: Option<String>) {
        self.stages.insert(
            stage.to_string(),
            StageState {
                state: state.into(),
                at: crate::now_rfc3339(),
                error,
            },
        );
    }

    /// Recompute `labels` from the router's verdict, hook labels and the
    /// user's overrides (which always win).
    pub fn settle_labels(&mut self) {
        let mut on: Vec<String> = self
            .routing
            .iter()
            .filter(|s| s.on)
            .map(|s| s.label.clone())
            .collect();
        on.extend(self.hook_labels.iter().cloned());
        for (label, &set) in &self.label_overrides {
            if set {
                on.push(label.clone());
            } else {
                on.retain(|l| l != label);
            }
        }
        self.labels = crate::labels::normalize(&on);
    }

    /// Who decided the labels, for the UI: "user" once they changed any,
    /// else "lake" once routed, else None.
    pub fn labels_by(&self) -> Option<&'static str> {
        if !self.label_overrides.is_empty() {
            Some("user")
        } else if !self.routing.is_empty() {
            Some("lake")
        } else {
            None
        }
    }

    /// The best time to show for the memory: the recording start if known,
    /// else the import time.
    pub fn when(&self) -> &str {
        self.started_at.as_deref().unwrap_or(&self.created_at)
    }

    /// The overall pipeline state for a list: "copying", "transcribing",
    /// "labelling", "done" or "failed".
    pub fn status(&self) -> &'static str {
        for (stage, st) in &self.stages {
            // speaker labels are extra: a memory without them is still whole
            if st.state == "failed" && stage != "speakers" {
                return "failed";
            }
        }
        if !self.stage_done("transcribe") {
            return "transcribing";
        }
        // "route" is left out on purpose: a memory waiting for the router's
        // model is readable and complete; its labels arrive later.
        if !self.stage_done("write") {
            return "labelling";
        }
        "done"
    }
}
