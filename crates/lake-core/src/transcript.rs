use serde::{Deserialize, Serialize};

/// What a recogniser produced for one memory (`transcript.json`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Transcript {
    pub schema: u32,
    pub engine: String,
    pub model: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Segment {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
    /// Who said it, as shown: "Me", a remembered name, or "Speaker 2".
    #[serde(default)]
    pub speaker: Option<String>,
    /// The speaker's id in the memory's speakers.json ("S1", "S2"...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_id: Option<String>,
    #[serde(default)]
    pub words: Vec<Word>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Word {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
    #[serde(default)]
    pub confidence: Option<f32>,
}

impl Transcript {
    pub fn new(engine: &str, model: &str) -> Self {
        Transcript {
            schema: crate::SCHEMA,
            engine: engine.into(),
            model: model.into(),
            ..Default::default()
        }
    }

    /// All text, segments joined by a space.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for seg in &self.segments {
            let t = seg.text.trim();
            if t.is_empty() {
                continue;
            }
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(t);
        }
        s
    }

    pub fn word_count(&self) -> usize {
        self.segments
            .iter()
            .map(|s| {
                if s.words.is_empty() {
                    s.text.split_whitespace().count()
                } else {
                    s.words.len()
                }
            })
            .sum()
    }

    pub fn speakers(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for s in &self.segments {
            if let Some(sp) = &s.speaker {
                if !v.contains(sp) {
                    v.push(sp.clone());
                }
            }
        }
        v
    }

    /// Total speech time covered by segments, ms.
    pub fn speech_ms(&self) -> u64 {
        self.segments
            .iter()
            .map(|s| s.end_ms.saturating_sub(s.start_ms) as u64)
            .sum()
    }
}

/// `HH:MM:SS` for a millisecond offset.
pub fn hms(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// `MM:SS` or `H:MM:SS` for durations.
pub fn duration_text(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
