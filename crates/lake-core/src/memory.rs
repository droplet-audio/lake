use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::engines::{LabelScore, TimeRange};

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
    /// "user" once the title was typed by hand: Lake never replaces it, also
    /// when it transcribes or sorts the memory again. "rule" when a rule set
    /// it (`title.set`): only the person replaces that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_by: Option<String>,
    /// What the memory is: label ids from `labels::LABELS`, in that order.
    /// The router's verdict with the user's overrides applied.
    #[serde(default)]
    pub labels: Vec<String>,
    /// The router's last verdict on every label, with the evidence.
    #[serde(default)]
    pub routing: Vec<LabelScore>,
    /// The parts of the recording the router heard as a film, the radio or
    /// another programme, shown dimmed. Set with `routing`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media_parts: Vec<TimeRange>,
    /// Labels the user turned on (true) or off (false) by hand. Lake never
    /// overrides these, also when it routes the memory again.
    #[serde(default)]
    pub label_overrides: BTreeMap<String, bool>,
    /// Labels a hook script or a rule added.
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
    /// The to-dos the person ticked off: the to-do's text, and when. Kept
    /// when Lake works the actions out again, so a tick is never undone.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub done: BTreeMap<String, String>,
    /// What was done to this memory and how it went. `hook:<event>/<file>`:
    /// a hook that failed is tried again by a resume, the others are not.
    /// `rule:<id>/<n>`: a rule's nth action; a rule acts on a memory once.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runs: BTreeMap<String, Run>,
    /// Texts rules added to this memory (`memory.add`), oldest first. The
    /// app shows them beside what was said; the recording is not touched.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additions: Vec<Addition>,
    /// What rules put in front of the person for this memory (Needs you).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<Need>,
    /// Named values rules keep about this memory (`state.set`, docs/RULES.md).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state: BTreeMap<String, serde_json::Value>,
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
    /// Where the button press that made a Droplet clip falls, in ms from the
    /// clip's start, as the Droplet stamped it. What lies before it was kept
    /// from before the press; what follows was recorded after it. Absent for
    /// a file, and for a clip no press made (the next part of a long one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press_ms: Option<u32>,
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

/// When a Droplet clip was recorded, read from the name Lake's sync gave its
/// file: `Droplet 2026-12-20 11.44.34.flac`, the wall-clock time where it was
/// synced, with a `~` before the date when the necklace's clock was only
/// roughly set. Returns the instant and whether it is approximate.
pub fn droplet_clip_start(name: &str, tz: &jiff::tz::TimeZone) -> Option<(jiff::Timestamp, bool)> {
    let rest = name.strip_prefix("Droplet ")?;
    let (rest, approx) = match rest.strip_prefix('~') {
        Some(r) => (r, true),
        None => (rest, false),
    };
    let stamp = rest.get(..19)?;
    if !matches!(rest[19..].chars().next(), None | Some('.' | ' ')) {
        return None;
    }
    let at = jiff::civil::DateTime::strptime("%Y-%m-%d %H.%M.%S", stamp).ok()?;
    let at = tz.to_ambiguous_zoned(at).compatible().ok()?.timestamp();
    Some((at, approx))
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

/// One entry of `Memory::runs`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub at: String,
    pub ok: bool,
    /// Why it failed, in a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What a rule's action added to the memory, so it can be taken back.
    #[serde(default, skip_serializing_if = "Added::is_empty")]
    pub added: Added,
    /// When the person took it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undone: Option<String>,
    /// For a step of a rule that names results (docs/RULES.md): `started`,
    /// `done`, `waiting`, `failed` or `unknown`. Left out for anything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The file the step's result is in, inside the memory's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// That file's SHA-256 as Lake wrote it, so an edit by the person shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_sha256: Option<String>,
    /// The event that started the run this step is part of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<i64>,
    /// The file listing the values this step sent, or would send while it
    /// waits for the person, inside the memory's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<String>,
    /// How many steps the rule had when this one ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<usize>,
}

/// The states of a step (`Run::state`).
pub const STARTED: &str = "started";
pub const DONE: &str = "done";
pub const WAITING: &str = "waiting";
pub const FAILED: &str = "failed";
pub const UNKNOWN: &str = "unknown";
/// The person said not to send it. The run ended there.
pub const DECLINED: &str = "declined";
/// It takes minutes, so it waits for (or runs in) the background.
pub const QUEUED: &str = "queued";

/// What one action added to a memory. Undo removes exactly this.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Added {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// Texts of Needs-you items.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// Lines appended to notes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<NoteLine>,
    /// Names of properties that were not there before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<String>,
    /// What a plugin's program asked to be handed back on undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<serde_json::Value>,
    /// Result files written into the memory's folder, as paths inside it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Ids of the texts it added to the memory (`Memory::additions`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additions: Vec<String>,
    /// The title it replaced, when it set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TitleWas>,
}

/// A text a rule added to a memory: a report, a summary, a list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Addition {
    pub id: String,
    /// What it is called. May be empty.
    #[serde(default)]
    pub title: String,
    /// Markdown.
    pub text: String,
    pub at: String,
    /// The service that wrote it, when one did: "claude" or "chatgpt".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

impl Memory {
    /// The services that wrote something a rule added, each once, in order.
    pub fn added_by(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for by in self.additions.iter().filter_map(|a| a.by.as_ref()) {
            if !out.contains(by) {
                out.push(by.clone());
            }
        }
        out
    }
}

/// A title as it stood before a rule set another, so undo can put it back.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TitleWas {
    pub was: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_by: Option<String>,
    /// The title the rule set. Undo leaves a title changed since alone.
    pub set: String,
}

/// A line Lake appended to one of the notes it keeps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteLine {
    pub note: String,
    pub line: String,
}

impl Added {
    pub fn is_empty(&self) -> bool {
        *self == Added::default()
    }
}

/// Something a rule put in front of the person (`needs-you.add`). It is
/// open until its text is ticked in `Memory::done`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Need {
    pub text: String,
    /// Who put it there: `rule:<id>`.
    pub by: String,
    pub at: String,
    /// Set when this is a step of a rule asking for the person: what it asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
}

/// A step of a rule that stopped and needs the person.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    /// `failed` (retry it), `unknown` (it may have been sent: check),
    /// `edited` (a result was made again beside the one the person changed),
    /// `approve` (it waits for a yes before it sends), `setup` (its
    /// connection is not set up) or `cap` (its connection reached today's
    /// limit).
    pub kind: String,
    pub rule: String,
    /// Which of the rule's steps, from 1.
    pub step: usize,
    /// For `approve`: `own` when the step only touches the person's own
    /// space, `others` when what it sends can reach other people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<String>,
    /// For `setup` and `cap`: the connection the step needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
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
    /// The router that set `routing`, e.g. "e5-router-v2".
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
            title_by: None,
            labels: Vec::new(),
            routing: Vec::new(),
            media_parts: Vec::new(),
            label_overrides: BTreeMap::new(),
            hook_labels: Vec::new(),
            additions: Vec::new(),
            category: None,
            category_confidence: None,
            category_source: None,
            tags: Vec::new(),
            people: Vec::new(),
            summary: None,
            actions: Vec::new(),
            done: BTreeMap::new(),
            runs: BTreeMap::new(),
            needs: Vec::new(),
            state: BTreeMap::new(),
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

    /// Fill in when the recording started, if the source says so and nothing
    /// better is known. True if it changed anything.
    pub fn infer_start(&mut self, tz: &jiff::tz::TimeZone) -> bool {
        if self.started_at.is_some() {
            return false;
        }
        let Some((at, approx)) = self
            .source
            .original_name
            .as_deref()
            .and_then(|n| droplet_clip_start(n, tz))
        else {
            return false;
        };
        self.started_at = Some(at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string());
        self.start_estimated = approx;
        true
    }

    /// Everything about this memory that can be ticked off: the to-dos Lake
    /// heard in it, then what rules put in Needs you.
    pub fn todos(&self) -> Vec<&str> {
        let heard = self.actions.iter().map(|a| a.trim());
        let shown = self.needs.iter().map(|n| n.text.as_str());
        let mut all: Vec<&str> = Vec::new();
        for todo in heard.chain(shown) {
            if !all.contains(&todo) {
                all.push(todo);
            }
        }
        all
    }

    /// Whether the person ticked this to-do off.
    pub fn is_done(&self, todo: &str) -> bool {
        self.done.contains_key(todo.trim())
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
    /// user's overrides (which always win). A memory the router has looked at
    /// always ends with a label: when nothing else is left on, it is a
    /// "memory", unless the user turned that off by hand too.
    pub fn settle_labels(&mut self) {
        use crate::labels::MEMORY;
        let mut on: Vec<String> = self
            .routing
            .iter()
            .filter(|s| s.on && s.label != MEMORY)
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
        let mut labels = crate::labels::normalize(&on);
        let sorted = !self.routing.is_empty() || !self.label_overrides.is_empty();
        if labels.is_empty() && sorted && self.label_overrides.get(MEMORY) != Some(&false) {
            labels.push(MEMORY.to_string());
        }
        // labels that are not the router's (rules and the person put them on)
        // come beside whatever the router found, in the order they were given
        for l in &on {
            let given = self.hook_labels.contains(l) || self.label_overrides.get(l) == Some(&true);
            if given && crate::labels::def(l).is_none() && !labels.contains(l) {
                labels.push(l.clone());
            }
        }
        self.labels = labels;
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

    /// The parts whose words are not the user's (TV, radio, a film), as the
    /// router found them. No title, action item or name is read from them.
    pub fn quiet_parts(&self) -> Vec<TimeRange> {
        self.media_parts.clone()
    }

    /// Where in the recording the button was pressed, in ms from its start:
    /// only for a Droplet clip a press made. A stamp past the end of the
    /// recording is not believed.
    pub fn pressed_at(&self) -> Option<u32> {
        self.source
            .press_ms
            .filter(|&p| self.duration_ms == 0 || u64::from(p) <= self.duration_ms)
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
            // speaker labels and hooks are extra: a memory is whole without them
            if st.state == "failed" && stage != "speakers" && stage != "hooks" {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_droplet_clip_knows_when_it_was_recorded() {
        let la = jiff::tz::TimeZone::get("America/Los_Angeles").unwrap();
        let (at, approx) = droplet_clip_start("Droplet 2026-12-17 15.41.48.flac", &la).unwrap();
        assert_eq!(at.to_string(), "2026-12-17T23:41:48Z");
        assert!(!approx);
        let (at, approx) = droplet_clip_start("Droplet ~2026-07-01 09.00.00", &la).unwrap();
        assert_eq!(at.to_string(), "2026-07-01T16:00:00Z");
        assert!(approx);
        for other in [
            "Droplet clip 7.flac",
            "Droplet 2026-12-17.flac",
            "Droplet 2026-13-40 99.99.99.flac",
            "Droplet 2026-12-17 15.41.48b.flac",
            "interview 2026-12-17 15.41.48.flac",
        ] {
            assert!(droplet_clip_start(other, &la).is_none(), "{other}");
        }

        let mut m = Memory::new(
            "x".into(),
            Source {
                kind: "file".into(),
                original_name: Some("Droplet 2026-12-20 11.44.34.flac".into()),
                ..Default::default()
            },
        );
        assert!(m.infer_start(&la));
        assert_eq!(m.started_at.as_deref(), Some("2026-12-20T19:44:34Z"));
        assert_eq!(m.when(), "2026-12-20T19:44:34Z");
        // a start that is already known is never replaced
        m.started_at = Some("2026-01-01T00:00:00Z".into());
        assert!(!m.infer_start(&la));
    }

    #[test]
    fn every_sorted_memory_has_a_label() {
        use crate::engines::LabelScore;
        let score = |label: &str, on: bool| LabelScore {
            label: label.into(),
            score: if on { 0.9 } else { 0.1 },
            on,
            evidence: None,
        };
        let mut m = Memory::new("x".into(), Source::default());
        m.settle_labels();
        assert!(m.labels.is_empty(), "not looked at yet: no label");
        // nothing specific: a memory
        m.routing = vec![
            score("memory", true),
            score("conversation", false),
            score("reminder", false),
        ];
        m.settle_labels();
        assert_eq!(m.labels, ["memory"]);
        // the user says it was a conversation: no longer "just a memory"
        m.label_overrides.insert("conversation".into(), true);
        m.settle_labels();
        assert_eq!(m.labels, ["conversation"]);
        // the router said conversation and the user turns it off: a memory again
        m.label_overrides.clear();
        m.routing = vec![score("memory", false), score("conversation", true)];
        m.settle_labels();
        assert_eq!(m.labels, ["conversation"]);
        m.label_overrides.insert("conversation".into(), false);
        m.settle_labels();
        assert_eq!(m.labels, ["memory"]);
        // memory can be pinned on beside another label, or turned off for good
        m.label_overrides.clear();
        m.label_overrides.insert("memory".into(), true);
        m.settle_labels();
        assert_eq!(m.labels, ["memory", "conversation"]);
        m.label_overrides.insert("memory".into(), false);
        m.label_overrides.insert("conversation".into(), false);
        m.settle_labels();
        assert!(m.labels.is_empty(), "the user's word is final");
        // labels of an older router that no longer exist are dropped
        m.label_overrides.clear();
        m.routing = vec![score("idea", true), score("media", true)];
        m.settle_labels();
        assert_eq!(m.labels, ["memory"]);
    }

    #[test]
    fn quiet_parts_are_the_routers_media_parts() {
        let mut m = Memory::new("x".into(), Source::default());
        assert!(m.quiet_parts().is_empty());
        m.media_parts = vec![TimeRange {
            start_ms: 5000,
            end_ms: 9000,
        }];
        assert_eq!(m.quiet_parts(), m.media_parts);
    }
}
