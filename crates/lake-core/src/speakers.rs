//! Who is speaking: the diarizer's result, the voices Lake remembers
//! (`voices.json` in the library), and labelling a transcript with them.
//!
//! The diarizer says *when* each anonymous voice speaks and gives each voice
//! a voice print (an embedding). This module decides *who* each voice is:
//! the wearer ("Me") from the Droplet's two microphones or from the wearer's
//! remembered voice print, and anyone the user has named before from theirs.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::transcript::{Segment, Transcript, Word};

/// One stretch of speech by one voice. Turns of different voices may overlap.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub start_ms: u32,
    pub end_ms: u32,
    /// Index into `Diarization::voices`.
    pub voice: usize,
}

/// One anonymous voice found in a recording.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Voice {
    /// Mean voice print, unit length.
    pub print: Vec<f32>,
    /// Speech time, ms (overlaps counted for each voice).
    pub talk_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Diarization {
    pub turns: Vec<Turn>,
    pub voices: Vec<Voice>,
}

/// What the two Droplet microphones say about one voice: the wearer's mouth
/// is a hand's width above the top microphone, everyone else is far away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct WearerCue {
    /// 0..1: how sure the microphones are that this voice is the wearer's.
    pub score: f32,
    /// Median arrival lead of the top mic over the bottom one, microseconds.
    pub lead_us: f32,
    /// Median level of the top mic over the bottom one, dB.
    pub top_over_bottom_db: f32,
    /// Median speech level, dB relative to the loudest voice in the clip.
    pub level_db: f32,
    /// Frames the medians are taken over (speech of this voice alone).
    pub frames: u32,
}

/// Spans (start, end ms) where `voice` speaks and no other voice does.
pub fn alone(d: &Diarization, voice: usize) -> Vec<(u32, u32)> {
    let others: Vec<&Turn> = d.turns.iter().filter(|t| t.voice != voice).collect();
    let mut out = Vec::new();
    for t in d.turns.iter().filter(|t| t.voice == voice) {
        let mut pieces = vec![(t.start_ms, t.end_ms)];
        for o in &others {
            let mut next = Vec::with_capacity(pieces.len() + 1);
            for (a, b) in pieces {
                if o.end_ms <= a || o.start_ms >= b {
                    next.push((a, b));
                    continue;
                }
                if o.start_ms > a {
                    next.push((a, o.start_ms));
                }
                if o.end_ms < b {
                    next.push((o.end_ms, b));
                }
            }
            pieces = next;
        }
        out.extend(pieces.into_iter().filter(|(a, b)| b > a));
    }
    out
}

/// Leads beyond this are not physical: 110 us end-fire plus the 1/8-sample
/// resolution and some slack for the estimate.
const MAX_LEAD_US: f32 = 150.0;

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// How much each voice sounds like the wearer, from a Droplet clip's two
/// microphones (`top` = MIC1, `bottom` = MIC2, 16 kHz). See
/// lake_audio::wearer for the physics; the weights are in docs/SPEAKERS.md.
pub fn wearer_cues(top: &[f32], bottom: &[f32], d: &Diarization) -> Vec<WearerCue> {
    use lake_audio::wearer;
    let frames = wearer::frames(top, bottom);
    let rate = wearer::RATE as u64;
    let sums: Vec<wearer::Summary> = (0..d.voices.len())
        .map(|v| {
            let spans: Vec<(usize, usize)> = alone(d, v)
                .into_iter()
                .map(|(a, b)| {
                    (
                        (a as u64 * rate / 1000) as usize,
                        (b as u64 * rate / 1000) as usize,
                    )
                })
                .collect();
            wearer::summarise(&frames, &spans)
        })
        .collect();
    let loudest = sums
        .iter()
        .filter(|s| s.frames > 0)
        .map(|s| s.level_db)
        .fold(f32::NEG_INFINITY, f32::max);
    sums.iter()
        .enumerate()
        .map(|(v, s)| {
            if s.frames == 0 {
                return WearerCue::default();
            }
            // level difference of the two mics relative to the other voices,
            // so a gain mismatch between the two microphones cancels out
            let mut others: Vec<f32> = sums
                .iter()
                .enumerate()
                .filter(|(o, x)| *o != v && x.frames > 0)
                .map(|(_, x)| x.top_over_bottom_db)
                .collect();
            others.sort_by(|a, b| a.total_cmp(b));
            let base = if others.is_empty() {
                0.0
            } else {
                others[others.len() / 2]
            };
            let level_rel = s.level_db - loudest;
            // from above (the mouth), but not further ahead than the 110 us the
            // 37.7 mm between the microphones allows: a larger lead is not a
            // direction, it is a correlation peak on noise
            let lead =
                sigmoid((s.lead_us - 55.0) / 15.0) * sigmoid((MAX_LEAD_US - s.lead_us) / 10.0);
            let near = sigmoid((s.top_over_bottom_db - base - 0.5) / 0.4);
            let loud = sigmoid((level_rel + 4.0) / 2.0);
            // fewer than ~1 s of clean frames: trust it less
            let enough = (s.frames as f32 / 60.0).min(1.0);
            WearerCue {
                score: (0.6 * lead + 0.25 * loud + 0.15 * near) * enough,
                lead_us: s.lead_us,
                top_over_bottom_db: s.top_over_bottom_db,
                level_db: level_rel,
                frames: s.frames,
            }
        })
        .collect()
}

/// Something that can split a recording into voices.
pub trait Diarizer: Send + Sync {
    fn id(&self) -> &str;
    /// Model ids, e.g. "pyannote-segmentation-3.0+wespeaker-resnet34-lm".
    fn model(&self) -> &str;
    /// `pcm` is mono at 16 kHz.
    fn diarize(&self, pcm: &[f32], progress: &mut dyn FnMut(f32)) -> Result<Diarization>;
    /// Voice print of any stretch of speech (unit length).
    fn print(&self, pcm: &[f32]) -> Result<Vec<f32>>;
}

// ---------------------------------------------------------------- voices.json

pub const VOICES_JSON: &str = "voices.json";
/// The id of the wearer's voice in `voices.json`.
pub const ME: &str = "me";

/// Cosine similarity above which a voice is taken to be a remembered one.
/// Measured on AMI (same people across different meetings, far microphone):
/// see docs/SPEAKERS.md.
pub const MATCH_THRESHOLD: f32 = 0.55;
/// Below this the best match is not even offered as a suggestion.
pub const SUGGEST_THRESHOLD: f32 = 0.40;
/// A voice must be at least this far ahead of the second-best match.
pub const MATCH_MARGIN: f32 = 0.05;
/// Wearer cue score from which a voice is "Me" without a voice print.
pub const WEARER_SURE: f32 = 0.75;

/// Most recordings a remembered voice is averaged over. Older ones drop
/// out, so a voice keeps adapting (a new microphone, a cold).
pub const MAX_TAUGHT: usize = 20;

/// One recording's contribution to a remembered voice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Taught {
    /// Where it came from: `<memory id>/<speaker id>`, e.g. `01J…/S2`.
    /// Empty for a print carried over from before contributions were kept.
    pub from: String,
    pub print: Vec<f32>,
}

/// The key of one speaker of one memory in `KnownVoice::taught`.
pub fn taught_key(memory_id: &str, speaker_id: &str) -> String {
    format!("{memory_id}/{speaker_id}")
}

/// A person Lake knows by voice.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnownVoice {
    /// "me" for the wearer; otherwise a ULID.
    pub id: String,
    pub name: String,
    /// Mean of the prints in `taught` (unit length).
    pub print: Vec<f32>,
    /// How many recordings `print` is the mean of.
    pub samples: u32,
    /// The prints it was taught, oldest first, at most `MAX_TAUGHT`. Each
    /// speaker of each memory is in here once, so teaching the same one
    /// again replaces it and taking it back is exact.
    #[serde(default)]
    pub taught: Vec<Taught>,
    pub updated_at: String,
}

impl KnownVoice {
    fn settle(&mut self) {
        let dim = self.taught.first().map(|t| t.print.len()).unwrap_or(0);
        let mut mean = vec![0f32; dim];
        for t in &self.taught {
            if t.print.len() == dim {
                for (m, v) in mean.iter_mut().zip(&t.print) {
                    *m += v;
                }
            }
        }
        normalize(&mut mean);
        self.print = mean;
        self.samples = self.taught.len() as u32;
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VoiceBook {
    pub schema: u32,
    #[serde(default)]
    pub voices: Vec<KnownVoice>,
}

/// One writer of `voices.json` (and of the speaker names that follow from
/// it) at a time within this process: the pipeline's speaker stage and the
/// user's edits both read, change and write it. Hold the guard from `load`
/// to `save`.
pub fn book_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

impl VoiceBook {
    pub fn path(root: &Path) -> PathBuf {
        root.join(VOICES_JSON)
    }

    pub fn load(root: &Path) -> Result<VoiceBook> {
        let p = Self::path(root);
        if !p.exists() {
            return Ok(VoiceBook {
                schema: 1,
                voices: Vec::new(),
            });
        }
        let text = std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
        let mut book: VoiceBook =
            serde_json::from_str(&text).with_context(|| format!("parse {}", p.display()))?;
        // a file from before contributions were kept: the print is the seed
        for v in book.voices.iter_mut() {
            if v.taught.is_empty() && !v.print.is_empty() {
                v.taught.push(Taught {
                    from: String::new(),
                    print: v.print.clone(),
                });
                v.samples = 1;
            }
        }
        Ok(book)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        crate::library::write_atomic(
            &Self::path(root),
            serde_json::to_string_pretty(self)?.as_bytes(),
        )
    }

    pub fn get(&self, id: &str) -> Option<&KnownVoice> {
        self.voices.iter().find(|v| v.id == id)
    }

    /// Teaches the voice `id` (created with `name` when new, or when `id` is
    /// `None`) the print of one speaker of one memory (`from`, see
    /// `taught_key`), so the next recording recognises it. Teaching the same
    /// speaker again replaces what it taught before. Returns the voice's id.
    pub fn learn(&mut self, id: Option<&str>, name: &str, from: &str, print: &[f32]) -> String {
        let now = crate::now_rfc3339();
        let mut p = print.to_vec();
        normalize(&mut p);
        let entry = Taught {
            from: from.to_string(),
            print: p,
        };
        if let Some(v) = id.and_then(|id| self.voices.iter_mut().find(|v| v.id == id)) {
            // (a print carried over from before contributions were kept
            // cannot be taken back, so it only stands in until the first
            // one that can)
            v.taught.retain(|t| t.from != from && !t.from.is_empty());
            v.taught.push(entry);
            if v.taught.len() > MAX_TAUGHT {
                let extra = v.taught.len() - MAX_TAUGHT;
                v.taught.drain(..extra);
            }
            v.settle();
            v.name = name.to_string();
            v.updated_at = now;
            return v.id.clone();
        }
        let id = id
            .map(|s| s.to_string())
            .unwrap_or_else(|| ulid::Ulid::generate().to_string());
        let mut v = KnownVoice {
            id: id.clone(),
            name: name.to_string(),
            print: Vec::new(),
            samples: 0,
            taught: vec![entry],
            updated_at: now,
        };
        v.settle();
        self.voices.push(v);
        id
    }

    /// Takes back what one speaker of one memory (`from`) taught the voice
    /// `id`. A voice left with nothing it was taught is removed. True if
    /// anything changed.
    pub fn unlearn(&mut self, id: &str, from: &str) -> bool {
        let Some(i) = self.voices.iter().position(|v| v.id == id) else {
            return false;
        };
        let v = &mut self.voices[i];
        let before = v.taught.len();
        v.taught.retain(|t| t.from != from);
        if v.taught.len() == before {
            return false;
        }
        if v.taught.is_empty() {
            self.voices.remove(i);
        } else {
            v.settle();
        }
        true
    }

    /// Takes back everything the memory `memory_id` taught, for a fresh run
    /// of its speaker stage. Returns the ids of the voices it had taught.
    pub fn unlearn_memory(&mut self, memory_id: &str) -> Vec<String> {
        let prefix = format!("{memory_id}/");
        let mut touched = Vec::new();
        self.voices.retain_mut(|v| {
            let before = v.taught.len();
            v.taught.retain(|t| !t.from.starts_with(&prefix));
            if v.taught.len() == before {
                return true;
            }
            touched.push(v.id.clone());
            if v.taught.is_empty() {
                return false;
            }
            v.settle();
            true
        });
        touched
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut ab, mut aa, mut bb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa <= 0.0 || bb <= 0.0 {
        return 0.0;
    }
    ab / (aa.sqrt() * bb.sqrt())
}

pub fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in v.iter_mut() {
            *x /= n;
        }
    }
}

// ------------------------------------------------------------- speakers.json

pub const SPEAKERS_JSON: &str = "speakers.json";

/// Who spoke in one memory (`speakers.json`): the transcript's segments carry
/// `speaker` ids that point here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Speakers {
    pub schema: u32,
    pub engine: String,
    pub model: String,
    #[serde(default)]
    pub speakers: Vec<Speaker>,
    #[serde(default)]
    pub turns: Vec<Turn>,
    #[serde(default)]
    pub seconds: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Speaker {
    /// "S1", "S2"... in order of first speech. Stable for this memory.
    pub id: String,
    /// What the transcript shows: "Me", a remembered name, or "Speaker 2".
    pub label: String,
    /// The `voices.json` voice this speaker was matched to or named as.
    #[serde(default)]
    pub voice_id: Option<String>,
    /// Why it has its label: "wearer-mics", "voice", "user" or "" (anonymous).
    #[serde(default)]
    pub source: String,
    /// Similarity to `voice_id` (voice matches), 0..1.
    #[serde(default)]
    pub confidence: Option<f32>,
    #[serde(default)]
    pub wearer: Option<WearerCue>,
    pub talk_ms: u64,
    /// The voice print, so naming this speaker later teaches `voices.json`.
    #[serde(default)]
    pub print: Vec<f32>,
}

impl Speakers {
    pub fn read(dir: &Path) -> Result<Option<Speakers>> {
        let p = dir.join(SPEAKERS_JSON);
        if !p.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
        Ok(Some(
            serde_json::from_str(&text).with_context(|| format!("parse {}", p.display()))?,
        ))
    }

    pub fn write(&self, dir: &Path) -> Result<()> {
        crate::library::write_atomic(
            &dir.join(SPEAKERS_JSON),
            serde_json::to_string(self)?.as_bytes(),
        )
    }

    pub fn label_of(&self, id: &str) -> Option<&str> {
        self.speakers
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.label.as_str())
    }

    pub fn is_me(&self, id: &str) -> bool {
        self.speakers
            .iter()
            .any(|s| s.id == id && s.voice_id.as_deref() == Some(ME))
    }
}

/// Puts names on a diarization: wearer cues (one per voice, Droplet clips
/// only) and remembered voices. Voices are ordered by first speech.
pub fn label(
    d: &Diarization,
    cues: Option<&[WearerCue]>,
    book: &VoiceBook,
    engine: &str,
    model: &str,
) -> Speakers {
    // order voices by first speech
    let mut first = vec![u32::MAX; d.voices.len()];
    for t in &d.turns {
        first[t.voice] = first[t.voice].min(t.start_ms);
    }
    let mut order: Vec<usize> = (0..d.voices.len())
        .filter(|&v| first[v] != u32::MAX)
        .collect();
    order.sort_by_key(|&v| first[v]);
    let mut remap = vec![usize::MAX; d.voices.len()];
    for (new, &old) in order.iter().enumerate() {
        remap[old] = new;
    }
    let mut speakers: Vec<Speaker> = order
        .iter()
        .enumerate()
        .map(|(i, &v)| Speaker {
            id: format!("S{}", i + 1),
            label: format!("Speaker {}", i + 1),
            talk_ms: d.voices[v].talk_ms,
            print: d.voices[v].print.clone(),
            wearer: cues.and_then(|c| c.get(v).copied()),
            ..Default::default()
        })
        .collect();

    // 1. Me. The microphones decide when they are sure; the wearer's voice
    //    print decides otherwise (an imported phone recording, a pendant
    //    worn upside down). At most one voice is Me.
    let me_print = book.get(ME).map(|v| v.print.as_slice());
    let mut me: Option<(usize, f32, &'static str)> = None;
    for (i, s) in speakers.iter().enumerate() {
        let mic = s.wearer.map(|w| w.score).unwrap_or(0.0);
        let voice = me_print.map(|p| cosine(p, &s.print)).unwrap_or(0.0);
        let (score, source) = if mic >= WEARER_SURE {
            (1.0 + mic, "wearer-mics")
        } else if voice >= MATCH_THRESHOLD {
            (voice + 0.5 * mic, "voice")
        } else {
            continue;
        };
        if me.map(|(_, b, _)| score > b).unwrap_or(true) {
            me = Some((i, score, source));
        }
    }
    if let Some((i, _, source)) = me {
        let s = &mut speakers[i];
        s.label = "Me".into();
        s.voice_id = Some(ME.into());
        s.source = source.into();
        s.confidence = me_print.map(|p| cosine(p, &s.print));
    }

    // 2. Everyone else Lake has been told about. One voice per person.
    let mut taken: Vec<String> = speakers.iter().filter_map(|s| s.voice_id.clone()).collect();
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    for (i, s) in speakers.iter().enumerate() {
        if s.voice_id.is_some() {
            continue;
        }
        for (k, v) in book.voices.iter().enumerate() {
            if v.id == ME {
                continue;
            }
            let sim = cosine(&v.print, &s.print);
            if sim >= MATCH_THRESHOLD {
                // margin over every other remembered voice
                let second = book
                    .voices
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != k)
                    .map(|(_, o)| cosine(&o.print, &s.print))
                    .fold(-1.0f32, f32::max);
                if sim - second >= MATCH_MARGIN {
                    pairs.push((sim, i, k));
                }
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (sim, i, k) in pairs {
        let v = &book.voices[k];
        if speakers[i].voice_id.is_some() || taken.contains(&v.id) {
            continue;
        }
        taken.push(v.id.clone());
        let s = &mut speakers[i];
        s.label = v.name.clone();
        s.voice_id = Some(v.id.clone());
        s.source = "voice".into();
        s.confidence = Some(sim);
    }

    // 3. Anonymous voices are numbered in order of speech, skipping none:
    //    "Me", "Speaker 2", "Speaker 3" reads oddly, so number from 1 among
    //    the unnamed ones only.
    let mut n = 0;
    for s in speakers.iter_mut() {
        if s.voice_id.is_none() {
            n += 1;
            s.label = format!("Speaker {n}");
        }
    }

    let turns = d
        .turns
        .iter()
        .filter(|t| remap[t.voice] != usize::MAX)
        .map(|t| Turn {
            voice: remap[t.voice],
            ..*t
        })
        .collect();
    Speakers {
        schema: crate::SCHEMA,
        engine: engine.into(),
        model: model.into(),
        speakers,
        turns,
        seconds: 0.0,
    }
}

/// The speaker of each word: the voice whose turns cover most of it; a word
/// in no turn (the diarizer and the recogniser disagree by a few frames)
/// takes the nearest turn within 1 s, else none.
fn word_speaker(turns: &[Turn], start: u32, end: u32) -> Option<usize> {
    let end = end.max(start + 1);
    let mut best: Option<(u32, usize)> = None;
    for t in turns {
        let o = end.min(t.end_ms).saturating_sub(start.max(t.start_ms));
        if o > 0 && best.map(|(b, _)| o > b).unwrap_or(true) {
            best = Some((o, t.voice));
        }
    }
    if let Some((_, v)) = best {
        return Some(v);
    }
    let mid = (start + end) / 2;
    turns
        .iter()
        .map(|t| {
            let d = if mid < t.start_ms {
                t.start_ms - mid
            } else {
                mid.saturating_sub(t.end_ms)
            };
            (d, t.voice)
        })
        .filter(|(d, _)| *d <= 1000)
        .min_by_key(|(d, _)| *d)
        .map(|(_, v)| v)
}

/// Splits the transcript's segments where the speaker changes and sets each
/// segment's `speaker` to an id from `speakers`. Words keep their times; the
/// text of a split segment is rebuilt from its words.
///
/// A one- or two-word interjection inside someone else's turn ("yeah",
/// "mm-hm") is kept as its own segment only when the diarizer gave it its
/// own turn; a single word assigned to another voice by a few frames of
/// overlap is smoothed into its neighbours.
pub fn apply(t: &mut Transcript, sp: &Speakers) {
    if sp.speakers.is_empty() {
        for s in t.segments.iter_mut() {
            s.speaker = None;
            s.speaker_id = None;
        }
        return;
    }
    let ids: Vec<String> = sp.speakers.iter().map(|s| s.id.clone()).collect();
    let labels: Vec<String> = sp.speakers.iter().map(|s| s.label.clone()).collect();
    let mut out: Vec<Segment> = Vec::with_capacity(t.segments.len());
    for seg in t.segments.drain(..) {
        if seg.words.is_empty() {
            let v = word_speaker(&sp.turns, seg.start_ms, seg.end_ms);
            out.push(Segment {
                speaker: v.map(|v| labels[v].clone()),
                speaker_id: v.map(|v| ids[v].clone()),
                ..seg
            });
            continue;
        }
        let mut who: Vec<Option<usize>> = seg
            .words
            .iter()
            .map(|w| word_speaker(&sp.turns, w.start_ms, w.end_ms))
            .collect();
        smooth(&mut who, &seg.words, &sp.turns);
        // fill unknowns from the neighbours
        for i in 0..who.len() {
            if who[i].is_none() {
                who[i] = who[..i]
                    .iter()
                    .rev()
                    .flatten()
                    .next()
                    .copied()
                    .or_else(|| who[i + 1..].iter().flatten().next().copied());
            }
        }
        if who.iter().all(|w| *w == who[0]) {
            // one speaker: keep the recogniser's text as it was
            out.push(Segment {
                speaker: who[0].map(|v| labels[v].clone()),
                speaker_id: who[0].map(|v| ids[v].clone()),
                ..seg
            });
            continue;
        }
        let mut start = 0;
        for i in 1..=seg.words.len() {
            if i == seg.words.len() || who[i] != who[start] {
                let words: Vec<Word> = seg.words[start..i].to_vec();
                let text = join_words(&words);
                out.push(Segment {
                    start_ms: if start == 0 {
                        seg.start_ms.min(words[0].start_ms)
                    } else {
                        words[0].start_ms
                    },
                    end_ms: if i == seg.words.len() {
                        seg.end_ms.max(words.last().map(|w| w.end_ms).unwrap_or(0))
                    } else {
                        words.last().map(|w| w.end_ms).unwrap_or(seg.end_ms)
                    },
                    text,
                    speaker: who[start].map(|v| labels[v].clone()),
                    speaker_id: who[start].map(|v| ids[v].clone()),
                    words,
                });
                start = i;
            }
        }
    }
    t.segments = out;
}

/// Rewrites the shown names in the transcript from `sp` (after a rename).
pub fn relabel(t: &mut Transcript, sp: &Speakers) {
    for seg in t.segments.iter_mut() {
        if let Some(id) = &seg.speaker_id {
            if let Some(l) = sp.label_of(id) {
                seg.speaker = Some(l.to_string());
            }
        }
    }
}

/// A lone word whose speaker differs from both neighbours (which agree) is
/// reassigned to them unless its own voice has a turn that mostly covers it.
fn smooth(who: &mut [Option<usize>], words: &[Word], turns: &[Turn]) {
    for i in 1..who.len().saturating_sub(1) {
        let (a, b, c) = (who[i - 1], who[i], who[i + 1]);
        if a.is_some() && a == c && b != a {
            let w = &words[i];
            let len = w.end_ms.saturating_sub(w.start_ms).max(1);
            let own = b
                .map(|v| {
                    turns
                        .iter()
                        .filter(|t| t.voice == v)
                        .map(|t| {
                            w.end_ms
                                .min(t.end_ms)
                                .saturating_sub(w.start_ms.max(t.start_ms))
                        })
                        .sum::<u32>()
                })
                .unwrap_or(0);
            // the other voice must hold the word alone for it to stand
            let other = turns
                .iter()
                .filter(|t| Some(t.voice) == a)
                .any(|t| t.start_ms <= w.start_ms && t.end_ms >= w.end_ms);
            if other || own * 2 < len {
                who[i] = a;
            }
        }
    }
}

fn join_words(words: &[Word]) -> String {
    let mut s = String::new();
    for w in words {
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(&w.text);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: &[f32]) -> Vec<f32> {
        let mut v = v.to_vec();
        normalize(&mut v);
        v
    }

    fn word(t: &str, a: u32, b: u32) -> Word {
        Word {
            start_ms: a,
            end_ms: b,
            text: t.into(),
            confidence: None,
        }
    }

    fn diar() -> Diarization {
        Diarization {
            turns: vec![
                Turn {
                    start_ms: 0,
                    end_ms: 2000,
                    voice: 1,
                },
                Turn {
                    start_ms: 2100,
                    end_ms: 4000,
                    voice: 0,
                },
            ],
            voices: vec![
                Voice {
                    print: unit(&[0.0, 1.0, 0.0]),
                    talk_ms: 1900,
                },
                Voice {
                    print: unit(&[1.0, 0.0, 0.0]),
                    talk_ms: 2000,
                },
            ],
        }
    }

    #[test]
    fn voices_are_numbered_by_first_speech() {
        let sp = label(&diar(), None, &VoiceBook::default(), "e", "m");
        assert_eq!(sp.speakers[0].label, "Speaker 1");
        assert_eq!(sp.speakers[0].print, unit(&[1.0, 0.0, 0.0]));
        assert_eq!(sp.turns[0].voice, 0);
        assert_eq!(sp.turns[1].voice, 1);
    }

    #[test]
    fn wearer_mics_name_me_and_numbering_skips_me() {
        let cues = [
            WearerCue {
                score: 0.9,
                ..Default::default()
            },
            WearerCue {
                score: 0.1,
                ..Default::default()
            },
        ];
        let sp = label(&diar(), Some(&cues), &VoiceBook::default(), "e", "m");
        // voice 0 speaks second, so it is S2
        assert_eq!(sp.speakers[1].label, "Me");
        assert_eq!(sp.speakers[1].source, "wearer-mics");
        assert_eq!(sp.speakers[0].label, "Speaker 1");
    }

    #[test]
    fn remembered_voices_are_recognised_once_each() {
        let mut book = VoiceBook::default();
        book.learn(Some(ME), "Me", "m1/S1", &[0.0, 1.0, 0.0]);
        let anna = book.learn(None, "Anna", "m1/S2", &[0.9, 0.1, 0.0]);
        let sp = label(&diar(), None, &book, "e", "m");
        assert_eq!(sp.speakers[0].label, "Anna");
        assert_eq!(sp.speakers[0].voice_id.as_deref(), Some(anna.as_str()));
        assert_eq!(sp.speakers[1].label, "Me");
        assert_eq!(sp.speakers[1].source, "voice");
    }

    #[test]
    fn a_weak_match_stays_anonymous() {
        let mut book = VoiceBook::default();
        book.learn(None, "Anna", "m1/S1", &[0.3, 0.0, 1.0]);
        let sp = label(&diar(), None, &book, "e", "m");
        assert!(sp.speakers.iter().all(|s| s.voice_id.is_none()));
    }

    #[test]
    fn learning_moves_the_print_and_keeps_it_unit() {
        let mut book = VoiceBook::default();
        book.learn(Some(ME), "Me", "m1/S1", &[1.0, 0.0]);
        book.learn(Some(ME), "Me", "m2/S1", &[0.0, 1.0]);
        let p = &book.get(ME).unwrap().print;
        assert!((p[0] - p[1]).abs() < 1e-6);
        assert!(((p[0] * p[0] + p[1] * p[1]) - 1.0).abs() < 1e-5);
        assert_eq!(book.get(ME).unwrap().samples, 2);
    }

    #[test]
    fn teaching_the_same_speaker_again_replaces_and_taking_back_is_exact() {
        let mut book = VoiceBook::default();
        book.learn(Some(ME), "Me", "m1/S1", &[1.0, 0.0]);
        let first = book.get(ME).unwrap().print.clone();
        // the same memory's speaker stage runs again, three times
        for _ in 0..3 {
            book.learn(Some(ME), "Me", "m1/S1", &[1.0, 0.0]);
        }
        assert_eq!(book.get(ME).unwrap().samples, 1);
        assert_eq!(book.get(ME).unwrap().print, first);
        // a second memory moves the print; taking it back restores it bit for bit
        book.learn(Some(ME), "Me", "m2/S3", &[0.0, 1.0]);
        assert_ne!(book.get(ME).unwrap().print, first);
        assert!(book.unlearn(ME, "m2/S3"));
        assert_eq!(book.get(ME).unwrap().print, first);
        // something never taught takes nothing back
        assert!(!book.unlearn(ME, "m9/S1"));
        assert_eq!(book.get(ME).unwrap().samples, 1);
        // the last one out removes the voice
        assert!(book.unlearn(ME, "m1/S1"));
        assert!(book.get(ME).is_none());
    }

    #[test]
    fn a_memory_takes_back_all_it_taught_and_only_that() {
        let mut book = VoiceBook::default();
        book.learn(Some(ME), "Me", "m1/S1", &[1.0, 0.0]);
        book.learn(Some(ME), "Me", "m10/S1", &[0.0, 1.0]);
        let anna = book.learn(None, "Anna", "m1/S2", &[0.5, 0.5]);
        let touched = book.unlearn_memory("m1");
        assert_eq!(touched, vec![ME.to_string(), anna.clone()]);
        assert!(book.get(&anna).is_none());
        // "m10" is not "m1": its print stays, and is now all of Me
        let me = book.get(ME).unwrap();
        assert_eq!(me.samples, 1);
        assert!((me.print[1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_voice_is_the_mean_of_its_latest_recordings() {
        let mut book = VoiceBook::default();
        for i in 0..MAX_TAUGHT + 5 {
            book.learn(Some(ME), "Me", &format!("m{i}/S1"), &[1.0, i as f32]);
        }
        let me = book.get(ME).unwrap();
        assert_eq!(me.taught.len(), MAX_TAUGHT);
        assert_eq!(me.taught[0].from, "m5/S1");
    }

    #[test]
    fn a_voice_book_from_before_contributions_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(VOICES_JSON),
            r#"{"schema":1,"voices":[{"id":"me","name":"Me","print":[0.6,0.8],"samples":7,"updated_at":"2026-12-20T00:00:00Z"}]}"#,
        )
        .unwrap();
        let mut book = VoiceBook::load(dir.path()).unwrap();
        // it recognises as before ...
        assert_eq!(book.get(ME).unwrap().samples, 1);
        assert_eq!(book.get(ME).unwrap().print, [0.6, 0.8]);
        // ... until a recording teaches the voice afresh
        book.learn(Some(ME), "Me", "m1/S1", &[0.8, 0.6]);
        assert_eq!(book.get(ME).unwrap().samples, 1);
        assert_eq!(book.get(ME).unwrap().print, [0.8, 0.6]);
    }

    #[test]
    fn a_lead_no_geometry_allows_is_not_the_wearer() {
        // one voice, one second of frames, loud and coherent
        let d = Diarization {
            turns: vec![Turn {
                start_ms: 0,
                end_ms: 4000,
                voice: 0,
            }],
            voices: vec![Voice::default()],
        };
        let score = |lead_samples: f32| {
            let src: Vec<f32> = (0..64_000u32)
                .map(|i| {
                    let x = (i.wrapping_mul(2_654_435_761) >> 8) as f32 / (1u32 << 24) as f32;
                    0.1 * (x - 0.5)
                })
                .collect();
            let bottom = lake_audio::wearer::delay(&src, lead_samples);
            wearer_cues(&src, &bottom, &d)[0]
        };
        let wearer = score(1.7);
        assert!(wearer.score >= WEARER_SURE, "{wearer:?}");
        // 2.9 samples = 181 us: further ahead than the microphones are apart
        let ghost = score(2.9);
        assert!(ghost.lead_us > 170.0 && ghost.score < 0.5, "{ghost:?}");
    }

    #[test]
    fn segments_split_where_the_speaker_changes() {
        let mut t = Transcript::new("e", "m");
        t.segments.push(Segment {
            start_ms: 0,
            end_ms: 4000,
            text: "hi there how are you".into(),
            speaker: None,
            speaker_id: None,
            words: vec![
                word("hi", 100, 400),
                word("there", 400, 900),
                word("how", 2200, 2500),
                word("are", 2500, 2700),
                word("you", 2700, 3000),
            ],
        });
        let sp = label(&diar(), None, &VoiceBook::default(), "e", "m");
        apply(&mut t, &sp);
        assert_eq!(t.segments.len(), 2);
        assert_eq!(t.segments[0].text, "hi there");
        assert_eq!(t.segments[0].speaker_id.as_deref(), Some("S1"));
        assert_eq!(t.segments[0].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(t.segments[1].text, "how are you");
        assert_eq!(t.segments[1].speaker_id.as_deref(), Some("S2"));
        assert_eq!(t.segments[1].start_ms, 2200);
        assert_eq!(t.segments[0].start_ms, 0);
        assert_eq!(t.segments[1].end_ms, 4000);
    }

    #[test]
    fn a_stray_word_is_smoothed_into_its_neighbours() {
        let d = Diarization {
            turns: vec![
                Turn {
                    start_ms: 0,
                    end_ms: 3000,
                    voice: 0,
                },
                Turn {
                    start_ms: 1150,
                    end_ms: 1250,
                    voice: 1,
                },
            ],
            voices: vec![
                Voice {
                    print: vec![1.0],
                    talk_ms: 3000,
                },
                Voice {
                    print: vec![1.0],
                    talk_ms: 100,
                },
            ],
        };
        let sp = label(&d, None, &VoiceBook::default(), "e", "m");
        let mut t = Transcript::new("e", "m");
        t.segments.push(Segment {
            start_ms: 0,
            end_ms: 3000,
            text: String::new(),
            speaker: None,
            speaker_id: None,
            words: vec![
                word("one", 0, 1000),
                word("two", 1100, 1300),
                word("three", 1400, 2000),
            ],
        });
        apply(&mut t, &sp);
        assert_eq!(t.segments.len(), 1);
        assert_eq!(t.segments[0].speaker_id.as_deref(), Some("S1"));
    }

    #[test]
    fn words_outside_every_turn_join_the_nearest() {
        let d = Diarization {
            turns: vec![Turn {
                start_ms: 1000,
                end_ms: 2000,
                voice: 0,
            }],
            voices: vec![Voice {
                print: vec![1.0],
                talk_ms: 1000,
            }],
        };
        assert_eq!(word_speaker(&d.turns, 2300, 2600), Some(0));
        assert_eq!(word_speaker(&d.turns, 5000, 5200), None);
    }
}
