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
            let lead = sigmoid((s.lead_us - 55.0) / 15.0);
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

/// A person Lake knows by voice.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnownVoice {
    /// "me" for the wearer; otherwise a ULID.
    pub id: String,
    pub name: String,
    /// Running mean of the voice prints it was confirmed on (unit length).
    pub print: Vec<f32>,
    /// How many recordings went into `print`.
    pub samples: u32,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VoiceBook {
    pub schema: u32,
    #[serde(default)]
    pub voices: Vec<KnownVoice>,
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
        serde_json::from_str(&text).with_context(|| format!("parse {}", p.display()))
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

    /// Best and second-best similarity of `print` to the known voices.
    pub fn best(&self, print: &[f32]) -> Option<(usize, f32, f32)> {
        let mut best: Option<(usize, f32)> = None;
        let mut second = -1.0f32;
        for (i, v) in self.voices.iter().enumerate() {
            let s = cosine(&v.print, print);
            match best {
                Some((_, b)) if s <= b => second = second.max(s),
                Some((_, b)) => {
                    second = second.max(b);
                    best = Some((i, s));
                }
                None => best = Some((i, s)),
            }
        }
        best.map(|(i, s)| (i, s, second))
    }

    /// Folds `print` into the voice `id` (creating it with `name`), so the
    /// next recording recognises it. Returns the voice's id.
    pub fn learn(&mut self, id: Option<&str>, name: &str, print: &[f32]) -> String {
        let now = crate::now_rfc3339();
        if let Some(v) = id.and_then(|id| self.voices.iter_mut().find(|v| v.id == id)) {
            // running mean, capped so a voice keeps adapting (new mic, a cold)
            let w = (v.samples.min(19)) as f32;
            let mut m: Vec<f32> = v.print.iter().zip(print).map(|(a, b)| a * w + b).collect();
            normalize(&mut m);
            v.print = m;
            v.samples += 1;
            v.name = name.to_string();
            v.updated_at = now;
            return v.id.clone();
        }
        let id = id
            .map(|s| s.to_string())
            .unwrap_or_else(|| ulid::Ulid::generate().to_string());
        let mut p = print.to_vec();
        normalize(&mut p);
        self.voices.push(KnownVoice {
            id: id.clone(),
            name: name.to_string(),
            print: p,
            samples: 1,
            updated_at: now,
        });
        id
    }
}

impl VoiceBook {
    /// Takes back one `learn` of `print` (a wrong "Me" from the microphones,
    /// corrected by the user). A voice left with no recordings is removed.
    pub fn unlearn(&mut self, id: &str, print: &[f32]) {
        let Some(i) = self.voices.iter().position(|v| v.id == id) else {
            return;
        };
        let v = &mut self.voices[i];
        if v.samples <= 1 {
            self.voices.remove(i);
            return;
        }
        let w = (v.samples - 1).min(19) as f32;
        let mut m: Vec<f32> = v
            .print
            .iter()
            .zip(print)
            .map(|(a, b)| a * (w + 1.0) - b)
            .collect();
        normalize(&mut m);
        v.print = m;
        v.samples -= 1;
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
        book.learn(Some(ME), "Me", &[0.0, 1.0, 0.0]);
        let anna = book.learn(None, "Anna", &[0.9, 0.1, 0.0]);
        let sp = label(&diar(), None, &book, "e", "m");
        assert_eq!(sp.speakers[0].label, "Anna");
        assert_eq!(sp.speakers[0].voice_id.as_deref(), Some(anna.as_str()));
        assert_eq!(sp.speakers[1].label, "Me");
        assert_eq!(sp.speakers[1].source, "voice");
    }

    #[test]
    fn a_weak_match_stays_anonymous() {
        let mut book = VoiceBook::default();
        book.learn(None, "Anna", &[0.3, 0.0, 1.0]);
        let sp = label(&diar(), None, &book, "e", "m");
        assert!(sp.speakers.iter().all(|s| s.voice_id.is_none()));
    }

    #[test]
    fn learning_moves_the_print_and_keeps_it_unit() {
        let mut book = VoiceBook::default();
        book.learn(Some(ME), "Me", &[1.0, 0.0]);
        book.learn(Some(ME), "Me", &[0.0, 1.0]);
        let p = &book.get(ME).unwrap().print;
        assert!((p[0] - p[1]).abs() < 1e-6);
        assert!(((p[0] * p[0] + p[1] * p[1]) - 1.0).abs() < 1e-5);
        assert_eq!(book.get(ME).unwrap().samples, 2);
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
