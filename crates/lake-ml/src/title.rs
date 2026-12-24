//! Titles from a model on this computer.
//!
//! A title is the clip's first sentence (`HeuristicEnricher`) until a title
//! model is in the library's models directory: a fine-tuned flan-t5 in a
//! folder (`title_t5.rs`). Then, for a clip in English with at least 40 of
//! the wearer's own words, the model titles 170 of them and its title is
//! taken as written.
//!
//! Which 170 goes by the button press that made the clip, because what the
//! person kept it for was said around the press, wherever the clip begins:
//!
//! - a look-back save (nothing said after the press): the last 170;
//! - a recording that went on: 60 from before the press and 110 after it;
//! - no press (an imported file): the first 170.
//!
//! How the words are handed over is the model's own business, since a model
//! reads well only what it was taught on: `input.json` in its folder
//! (`Reading`) says whether sentences that are only "Yeah." and hesitations
//! go first, and how a change of voice and the press are marked. A folder
//! without the file gets tidied words with no marks, as the first title
//! models were taught.
//!
//! A short clip, words that are not English (the recogniser's language, or
//! too few ordinary English words) or no title from the model: the first
//! sentence stays.
//!
//! Two things were measured on real speech and are not here. A check that
//! refused titles holding a word nobody said, or a word twice, threw away
//! more good titles of such a model than bad ones. Picking the closest of
//! several titles by the router's vectors gained nothing at six times the
//! work.
//!
//! A title typed by hand is never replaced; the pipeline sees to that.
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use lake_core::engines::{EnrichInput, Enricher, Enrichment};
use regex::Regex;
use serde::Deserialize;

use crate::enrich::{own_words, Heard, HeuristicEnricher};
use crate::title_t5::T5Titler;

/// Clips with fewer of the wearer's words than this keep their first sentence:
/// it is the whole clip, and nothing reads better.
pub const MIN_WORDS: usize = 40;

/// The file in a title model's folder that says how it reads a clip.
pub const READING_FILE: &str = "input.json";

/// How a title model was taught to read a clip: which words, and with which
/// marks. `input.json` in the model's folder; a field left out has the value
/// the first title models were taught with, and a field Lake does not know
/// means it cannot hand the clip over as the model expects, so the folder is
/// not used.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Reading {
    /// What stands before the passage.
    pub prefix: String,
    /// How a change of voice is marked.
    pub voice: VoiceMark,
    /// What stands where the button was pressed; none: the press is not marked.
    pub press: Option<String>,
    /// What joins the voice turns and the press mark.
    pub sep: String,
    /// How many of the clip's words the model reads.
    pub window: usize,
    /// How many of them come from before the press, in a clip that went on
    /// after it.
    pub before: usize,
    /// Whether sentences that are only "Yeah." or "Mm-hmm." and hesitations
    /// are taken out first.
    pub tidy: bool,
    /// What the model may never write into a title: its own marks, such as
    /// "A:" or "^". A candidate title is not grown with the token that would
    /// complete one of these.
    pub banned: Vec<String>,
}

/// How a title model is told that another voice speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceMark {
    /// "A: " before each turn, the voices lettered as they come up.
    Letter,
    /// ">> " before each turn.
    Arrow,
    /// T5's spare tokens: "<extra_id_0> " before each turn of the first voice.
    Sentinel,
    /// Not at all.
    #[default]
    None,
}

impl Default for Reading {
    fn default() -> Reading {
        Reading {
            prefix: "Title this transcript: ".into(),
            voice: VoiceMark::None,
            press: None,
            sep: " ".into(),
            window: 170,
            before: 60,
            tidy: true,
            banned: vec![],
        }
    }
}

impl Reading {
    /// What the model folder `dir` says; the default where it says nothing.
    pub fn of_folder(dir: &Path) -> Result<Reading> {
        let path = dir.join(READING_FILE);
        if !path.is_file() {
            return Ok(Reading::default());
        }
        let text = std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let reading: Reading =
            serde_json::from_str(&text).with_context(|| path.display().to_string())?;
        if reading.window == 0 || reading.before > reading.window {
            bail!("{}: no such window", path.display());
        }
        Ok(reading)
    }

    /// The passage for a clip: `words` in order, each with its voice, of
    /// which the first `press` were said before the button was pressed.
    fn render(&self, words: &[(Option<&str>, String)], press: Option<usize>) -> String {
        let n = words.len();
        let (lo, hi) = match press {
            None => (0, n.min(self.window)),
            // nothing after the press: what led up to it
            Some(k) if k >= n => (n.saturating_sub(self.window), n),
            Some(k) => {
                let lo = k.saturating_sub(self.before);
                (lo, n.min(lo + self.window))
            }
        };
        // voice turns, and the press between two of them
        let mut pieces: Vec<Option<(Option<&str>, String)>> = Vec::new();
        for (i, (voice, word)) in words.iter().enumerate().take(hi).skip(lo) {
            if press == Some(i) {
                pieces.push(None);
            }
            match pieces.last_mut() {
                Some(Some((v, text))) if v == voice => {
                    text.push(' ');
                    text.push_str(word);
                }
                _ => pieces.push(Some((*voice, word.clone()))),
            }
        }
        if press.is_some_and(|k| k >= hi) {
            pieces.push(None);
        }
        let mut voices: Vec<Option<&str>> = Vec::new();
        let mut out: Vec<String> = Vec::new();
        // the voice of the turn before; none at the start and after the press
        let mut last: Option<Option<&str>> = None;
        for piece in &pieces {
            let Some((voice, text)) = piece else {
                out.extend(self.press.clone());
                last = None;
                continue;
            };
            let nth = voices.iter().position(|v| v == voice).unwrap_or_else(|| {
                voices.push(*voice);
                voices.len() - 1
            });
            out.push(match self.voice {
                VoiceMark::None => text.clone(),
                VoiceMark::Arrow if last == Some(*voice) => text.clone(),
                VoiceMark::Arrow => format!(">> {text}"),
                VoiceMark::Sentinel => format!("<extra_id_{}> {text}", nth % 20),
                VoiceMark::Letter => format!("{}: {text}", (b'A' + (nth % 26) as u8) as char),
            });
            last = Some(*voice);
        }
        out.join(&self.sep)
    }
}

/// Ordinary English words (lower case), one a line, counted from captions
/// that write them in lower case. Names are not in it.
const ORDINARY: &str = include_str!("ordinary_words.txt");

/// Writes a title for a passage.
pub trait TitleModel: Send + Sync {
    fn id(&self) -> &str;
    /// How the model was taught to read a clip.
    fn reading(&self) -> Reading {
        Reading::default()
    }
    /// The title for a passage made the way `reading` says, without its
    /// prefix.
    fn title(&self, passage: &str) -> Result<String>;
}

/// The title model of this library: a flan-t5 folder of that name somebody
/// put in the models directory (`title_t5.rs`). None when there is none, and
/// titles stay first sentences. Lake downloads no title model.
pub fn load(models: &crate::ModelManager, id: &str) -> Option<Arc<dyn TitleModel>> {
    // a folder in the models directory, not a path to anywhere
    let mut parts = Path::new(id).components();
    let plain = matches!(parts.next(), Some(std::path::Component::Normal(_)));
    let dir = models.path(id);
    if !plain || parts.next().is_some() || !T5Titler::is_folder(&dir) {
        return None;
    }
    match T5Titler::open(id, &dir) {
        Ok(t) => Some(Arc::new(t)),
        Err(e) => {
            tracing::warn!("title model: {e:#}");
            None
        }
    }
}

/// `HeuristicEnricher`, with the title written by a model when one is there.
pub struct TitlingEnricher {
    base: HeuristicEnricher,
    id: String,
    model: Option<Arc<dyn TitleModel>>,
    rules: Rules,
}

impl TitlingEnricher {
    /// `model` None: exactly `HeuristicEnricher`.
    pub fn new(model: Option<Arc<dyn TitleModel>>) -> Self {
        let base = HeuristicEnricher::new();
        let id = match &model {
            Some(m) => format!("{}+{}", base.id(), m.id()),
            None => base.id().to_string(),
        };
        TitlingEnricher {
            base,
            id,
            model,
            rules: Rules::new(),
        }
    }

    /// The model's title for the clip `heard`, or None when it gets none.
    fn model_title(
        &self,
        model: &dyn TitleModel,
        heard: &[Heard],
        press_ms: Option<u32>,
    ) -> Option<String> {
        let reading = model.reading();
        let marks_voices = reading.voice != VoiceMark::None;
        // how many words were said before the press
        let pressed = press_ms.map(|p| heard.iter().filter(|w| w.start_ms < p).count());
        // Stretches of the clip, each read on its own: cut at the press, and
        // where the model reads voices at every change of voice.
        let mut runs: Vec<(Option<&str>, Vec<&str>)> = Vec::new();
        let mut runs_before = None;
        for (i, w) in heard.iter().enumerate() {
            let at_press = pressed == Some(i);
            if at_press {
                runs_before = Some(runs.len());
            }
            let turn = runs
                .last()
                .is_none_or(|(voice, _)| marks_voices && *voice != w.voice);
            if at_press || turn {
                runs.push((w.voice, Vec::new()));
            }
            runs.last_mut().unwrap().1.push(w.text);
        }
        if pressed == Some(heard.len()) {
            runs_before = Some(runs.len());
        }
        let mut words: Vec<(Option<&str>, String)> = Vec::new();
        let mut press = None;
        for (i, (voice, run)) in runs.iter().enumerate() {
            if runs_before == Some(i) {
                press = Some(words.len());
            }
            let text = run.join(" ");
            let text = if reading.tidy {
                self.rules.tidy(&text)
            } else {
                text
            };
            words.extend(text.split_whitespace().map(|w| (*voice, w.to_string())));
        }
        if runs_before == Some(runs.len()) {
            press = Some(words.len());
        }
        if words.len() < MIN_WORDS {
            return None;
        }
        // the recogniser does not always name the language, so the words decide
        if !self
            .rules
            .reads_as_english(words.iter().map(|(_, w)| w.as_str()))
        {
            return None;
        }
        match model.title(&reading.render(&words, press)) {
            Ok(t) => Some(t.trim().to_string()).filter(|t| !t.is_empty()),
            Err(e) => {
                tracing::warn!("{e:#}");
                None
            }
        }
    }
}

impl Enricher for TitlingEnricher {
    fn id(&self) -> &str {
        &self.id
    }

    fn enrich(&self, input: &EnrichInput) -> Result<Enrichment> {
        let mut e = self.base.enrich(input)?;
        let Some(model) = self.model.as_deref() else {
            return Ok(e);
        };
        // the model knows English only
        let english = input
            .transcript
            .language
            .as_deref()
            .is_none_or(|l| l.to_ascii_lowercase().starts_with("en"));
        if !english {
            return Ok(e);
        }
        // the wearer's own words; a clip that is all programme keeps the base title
        let own = own_words(input.transcript, input.media);
        if let Some(title) = self.model_title(model, &own, input.press_ms) {
            e.title = title;
        }
        Ok(e)
    }
}

struct Rules {
    ordinary: HashSet<&'static str>,
    /// A sentence's leading filler: "Yeah, so, um, ".
    lead: Regex,
    /// A hesitation anywhere in a sentence.
    hesitation: Regex,
}

impl Rules {
    fn new() -> Rules {
        Rules {
            ordinary: ORDINARY.lines().map(str::trim).filter(|l| !l.is_empty()).collect(),
            lead: Regex::new(
                r"(?i)^((um+|uh+|uh-huh|mm+|mm-hmm|mhm|hm+|oh|ah|eh|er|yeah|yep|yes|no|okay|ok|alright|right|well|like|so)[,.!?]*\s+)+",
            )
            .unwrap(),
            hesitation: Regex::new(r"(?i)\b(um+|uh+|mm-hmm|mhm|uh-huh)\b[,.]?\s*").unwrap(),
        }
    }

    /// `text` without the sentences that are only filler ("Yeah.", "Mm-hmm.")
    /// and without hesitations: what the model reads.
    fn tidy(&self, text: &str) -> String {
        let mut out: Vec<String> = Vec::new();
        for (a, b) in crate::router::sentences(text) {
            let s = format!("{} ", &text[a..b]);
            let s = self.lead.replace(&s, "");
            let s = self.hesitation.replace_all(&s, "");
            let s = s.trim();
            if s.split_whitespace().count() < 3 {
                continue;
            }
            let mut chars = s.chars();
            let first = chars.next().unwrap();
            out.push(first.to_uppercase().chain(chars).collect());
        }
        out.join(" ")
    }

    /// English speech has more than half of its words in the ordinary-word
    /// list; the other languages measured (Hungarian, German, Spanish, French,
    /// Dutch, Italian) have under a sixth.
    fn reads_as_english<'a>(&self, words: impl Iterator<Item = &'a str>) -> bool {
        let (mut known, mut all) = (0, 0);
        for w in words {
            let w = w
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            all += 1;
            known += usize::from(self.ordinary.contains(w.as_str()));
        }
        known * 3 >= all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lake_core::engines::TimeRange;
    use lake_core::transcript::{Segment, Transcript, Word};

    /// The folder `[models] titler` names by default can be downloaded: the
    /// manifest has it, with the files a title model's folder is known by
    /// and the file that says how this model reads a clip.
    #[test]
    fn the_default_title_model_is_in_the_manifest() {
        let mm = crate::ModelManager::new("unused").unwrap();
        let id = lake_core::config::ModelsConfig::default().titler;
        let spec = mm
            .spec(&id)
            .unwrap_or_else(|| panic!("{id} is not in models/manifest.toml"));
        assert_eq!(spec.kind, "title");
        for file in ["model.gguf", "config.json", "tokenizer.json", "input.json"] {
            assert!(
                spec.parts.iter().any(|p| p.file == file),
                "{file} is not downloaded"
            );
            assert!(
                spec.files.values().any(|f| f == file),
                "{file} is not checked for"
            );
        }
    }

    /// A model with one title, that counts how often it is asked and keeps
    /// what it was last shown.
    struct Fake(&'static str, std::sync::Mutex<(usize, String)>, Reading);
    impl Fake {
        fn new(title: &'static str) -> Arc<Fake> {
            Fake::taught(title, Reading::default())
        }
        /// A model taught to read clips another way.
        fn taught(title: &'static str, reading: Reading) -> Arc<Fake> {
            Arc::new(Fake(title, Default::default(), reading))
        }
        fn asked(&self) -> usize {
            self.1.lock().unwrap().0
        }
        fn shown(&self) -> String {
            self.1.lock().unwrap().1.clone()
        }
    }
    impl TitleModel for Fake {
        fn id(&self) -> &str {
            "fake-titler"
        }
        fn reading(&self) -> Reading {
            self.2.clone()
        }
        fn title(&self, passage: &str) -> Result<String> {
            *self.1.lock().unwrap() = (self.asked() + 1, passage.to_string());
            Ok(self.0.to_string())
        }
    }

    fn clip(text: &str, language: Option<&str>) -> Transcript {
        Transcript {
            language: language.map(str::to_string),
            segments: vec![Segment {
                start_ms: 0,
                end_ms: 60_000,
                text: text.into(),
                speaker: None,
                speaker_id: None,
                words: Vec::new(),
            }],
            ..Default::default()
        }
    }

    fn title_of(e: &TitlingEnricher, t: &Transcript, media: &[TimeRange]) -> String {
        pressed(e, t, media, None)
    }

    /// The title of a clip whose button was pressed at `press_ms`.
    fn pressed(
        e: &TitlingEnricher,
        t: &Transcript,
        media: &[TimeRange],
        press_ms: Option<u32>,
    ) -> String {
        e.enrich(&EnrichInput {
            transcript: t,
            duration_ms: 60_000,
            media,
            press_ms,
        })
        .unwrap()
        .title
    }

    /// Voice turns as (speaker id, what was said), heard a word a second.
    fn talk(turns: &[(&str, &str)]) -> Transcript {
        let mut at = 0;
        let segments = turns
            .iter()
            .map(|(voice, text)| {
                let words: Vec<Word> = text
                    .split_whitespace()
                    .map(|w| {
                        at += 1_000;
                        Word {
                            start_ms: at - 1_000,
                            end_ms: at - 200,
                            text: w.into(),
                            confidence: None,
                        }
                    })
                    .collect();
                Segment {
                    start_ms: words[0].start_ms,
                    end_ms: at,
                    text: text.to_string(),
                    speaker: None,
                    speaker_id: (!voice.is_empty()).then(|| voice.to_string()),
                    words,
                }
            })
            .collect();
        Transcript {
            language: Some("en".into()),
            segments,
            ..Default::default()
        }
    }

    /// 400 words, one a second: "the" and, at every odd second, that second's number.
    fn counting() -> Transcript {
        let words: Vec<String> = (0..400)
            .map(|i| {
                if i % 2 == 1 {
                    format!("k{i}")
                } else {
                    "the".into()
                }
            })
            .collect();
        talk(&[("", &words.join(" "))])
    }

    /// The first and the last numbered word of what a model was shown, and
    /// how many words it was shown.
    fn span(shown: &str) -> (String, String, usize) {
        let words: Vec<&str> = shown.split_whitespace().collect();
        let numbered = |w: &&&str| w.to_lowercase().starts_with('k');
        (
            words.iter().find(numbered).unwrap().to_lowercase(),
            words.iter().rev().find(numbered).unwrap().to_lowercase(),
            words.len(),
        )
    }

    const HORSES: &str = "We drove down to the Kentucky Horse Park on Saturday with the kids. \
        They have a museum there and you can watch the horses being trained in the morning. \
        Sarah wanted to see the big draft horses, so we stayed until the parade at two. \
        The tickets were twenty dollars each and parking was free, which surprised me. \
        I think we will go back in the spring when the foals are out in the fields.";

    #[test]
    fn the_model_titles_the_opening_and_is_taken_at_its_word() {
        // a word twice and a word nobody said: both are fine
        let model = Fake::new("Draft Horses and Carriage Horses");
        let e = TitlingEnricher::new(Some(model.clone()));
        assert_eq!(e.id(), "heuristic-v2+fake-titler");
        let long = HORSES.repeat(6);
        assert_eq!(
            title_of(&e, &clip(&long, Some("en")), &[]),
            "Draft Horses and Carriage Horses"
        );
        assert_eq!(model.asked(), 1);
        let shown = model.shown();
        assert!(shown.starts_with("We drove down to the Kentucky Horse Park"));
        assert_eq!(shown.split_whitespace().count(), 170);
    }

    #[test]
    fn a_droplet_clip_is_titled_from_the_words_around_its_button_press() {
        let model = Fake::new("Counting");
        let e = TitlingEnricher::new(Some(model.clone()));
        let t = counting();
        let shown = |press_ms: Option<u32>| {
            assert_eq!(pressed(&e, &t, &[], press_ms), "Counting");
            span(&model.shown())
        };
        let k = |a: u32, b: u32, n: usize| (format!("k{a}"), format!("k{b}"), n);
        // no press, as an imported file: the opening
        assert_eq!(shown(None), k(1, 169, 170));
        // a look-back save, pressed after everything was said: what led up to it
        assert_eq!(shown(Some(400_000)), k(231, 399, 170));
        // a recording that went on: 60 words from before the press, 110 after
        assert_eq!(shown(Some(100_500)), k(41, 209, 170));
        assert_eq!(model.shown().split_whitespace().nth(60), Some("K101"));
        // nothing kept from before the press, or little: from the start
        assert_eq!(shown(Some(0)), k(1, 169, 170));
        assert_eq!(shown(Some(10_500)), k(1, 169, 170));
        // stopped soon after the press: no further than the clip goes
        assert_eq!(shown(Some(395_500)), k(337, 399, 64));
        // words Lake heard as a programme are not counted: they are not read
        let film = [TimeRange {
            start_ms: 0,
            end_ms: 100_000,
        }];
        assert_eq!(pressed(&e, &t, &film, Some(200_500)), "Counting");
        assert_eq!(span(&model.shown()), k(141, 309, 170));
    }

    const DINNER: [(&str, &str); 4] = [
        (
            "S1",
            "So we drove out to the lake house on Friday and the whole road was closed for the race.",
        ),
        ("S2", "Yeah. Um, that happens every year, you know."),
        (
            "S1",
            "We had to go all the way around through the next town and it took two more hours.",
        ),
        ("S2", "Did you at least stop for the pie on the way?"),
    ];

    #[test]
    fn a_model_taught_on_marked_clips_gets_the_voices_and_the_press_marked() {
        let t = talk(&DINNER);
        let taught = |voice: VoiceMark, press: Option<&str>| {
            let model = Fake::taught(
                "Road closed for the race",
                Reading {
                    voice,
                    press: press.map(str::to_string),
                    window: 14,
                    before: 4,
                    tidy: false,
                    ..Reading::default()
                },
            );
            let e = TitlingEnricher::new(Some(model.clone()));
            // pressed while the second voice was speaking, after "happens"
            assert_eq!(
                pressed(&e, &t, &[], Some(22_500)),
                "Road closed for the race"
            );
            model.shown()
        };
        // as heard: "Yeah." and "Um," stay, the voices are lettered as they
        // come up in what is read, and the voice is named again after the press
        assert_eq!(
            taught(VoiceMark::Letter, Some("^")),
            "A: Yeah. Um, that happens ^ A: every year, you know. B: We had to go all the"
        );
        assert_eq!(
            taught(VoiceMark::Arrow, Some("^")),
            ">> Yeah. Um, that happens ^ >> every year, you know. >> We had to go all the"
        );
        assert_eq!(
            taught(VoiceMark::Sentinel, Some("<extra_id_99>")),
            "<extra_id_0> Yeah. Um, that happens <extra_id_99> <extra_id_0> every year, you know. \
             <extra_id_1> We had to go all the"
        );
        assert_eq!(
            taught(VoiceMark::None, None),
            "Yeah. Um, that happens every year, you know. We had to go all the"
        );
        // a look-back save: the mark closes what is read
        let model = Fake::taught(
            "Pie on the way",
            Reading {
                voice: VoiceMark::Letter,
                press: Some("^".into()),
                window: 14,
                tidy: false,
                ..Reading::default()
            },
        );
        let e = TitlingEnricher::new(Some(model.clone()));
        assert_eq!(pressed(&e, &t, &[], Some(60_000)), "Pie on the way");
        assert_eq!(
            model.shown(),
            "A: two more hours. B: Did you at least stop for the pie on the way? ^"
        );
        // the same model, the same clip as a file: the opening, no mark
        assert_eq!(title_of(&e, &t, &[]), "Pie on the way");
        assert_eq!(
            model.shown(),
            "A: So we drove out to the lake house on Friday and the whole road"
        );
    }

    #[test]
    fn a_model_folder_says_how_the_model_reads_a_clip() {
        let dir = tempfile::tempdir().unwrap();
        // nothing said: as the first title models were taught
        assert_eq!(Reading::of_folder(dir.path()).unwrap(), Reading::default());
        let write = |json: &str| std::fs::write(dir.path().join(READING_FILE), json).unwrap();
        write(
            r#"{"prefix": "Summarize: ", "voice": "letter", "press": "^", "sep": " ",
                "window": 170, "before": 60, "tidy": false}"#,
        );
        assert_eq!(
            Reading::of_folder(dir.path()).unwrap(),
            Reading {
                prefix: "Summarize: ".into(),
                voice: VoiceMark::Letter,
                press: Some("^".into()),
                tidy: false,
                ..Reading::default()
            }
        );
        // what is left out stays as it was
        write(r#"{"press": null, "tidy": false}"#);
        assert_eq!(
            Reading::of_folder(dir.path()).unwrap(),
            Reading {
                tidy: false,
                ..Reading::default()
            }
        );
        // marks the model may never write
        write(r#"{"banned": ["A:", "^"]}"#);
        assert_eq!(
            Reading::of_folder(dir.path()).unwrap(),
            Reading {
                banned: vec!["A:".into(), "^".into()],
                ..Reading::default()
            }
        );
        // something Lake does not know how to do, or cannot do: the folder is not used
        for bad in [
            r#"{"voice": "letter", "wearer": "me"}"#,
            r#"{"voice": "names"}"#,
            r#"{"window": 0}"#,
            r#"{"window": 50, "before": 60}"#,
            "not json",
        ] {
            write(bad);
            assert!(Reading::of_folder(dir.path()).is_err(), "{bad}");
        }
    }

    #[test]
    fn short_clips_other_languages_and_no_model_keep_the_first_sentence() {
        let model = Fake::new("Kentucky Horse Park Visit");
        let e = TitlingEnricher::new(Some(model.clone()));
        let short = "Remember to call the dentist on Thursday about the Kentucky trip.";
        assert_eq!(
            title_of(&e, &clip(short, Some("en")), &[]),
            "Remember to call the dentist on Thursday about the Kentucky trip"
        );
        let first = "We drove down to the Kentucky Horse Park on Saturday with the kids";
        assert_eq!(title_of(&e, &clip(HORSES, Some("hu")), &[]), first);
        // the recogniser named no language: the words decide
        let magyar = "Szóval tegnap elmentünk a piacra és vettünk egy csomó zöldséget, mert a hétvégén jönnek a nagyszülők. Anyám azt mondta, hogy főzzünk valami rendeset, nem csak tésztát, mint mindig. Aztán a gyerekek is segítettek pakolni, és este még süteményt is sütöttünk a szomszédoknak, akik nagyon örültek neki.";
        assert!(title_of(&e, &clip(magyar, None), &[]).starts_with("Szóval tegnap"));
        assert_eq!(model.asked(), 0);
        assert_eq!(
            title_of(&e, &clip(HORSES, None), &[]),
            "Kentucky Horse Park Visit"
        );
        // a model with nothing to say
        let silent = TitlingEnricher::new(Some(Fake::new(" ")));
        assert_eq!(title_of(&silent, &clip(HORSES, Some("en")), &[]), first);
        let none = TitlingEnricher::new(None);
        assert_eq!(none.id(), "heuristic-v2");
        assert_eq!(title_of(&none, &clip(HORSES, Some("en")), &[]), first);
    }

    #[test]
    fn filler_is_not_shown_to_the_model() {
        let r = Rules::new();
        assert_eq!(
            r.tidy("Yeah. Mm-hmm. So, um, we went to the lake. Oh. It was, uh, really cold there."),
            "We went to the lake. It was, really cold there."
        );
    }

    #[test]
    fn a_flan_t5_folder_in_the_models_directory_is_the_title_model() {
        let dir = tempfile::tempdir().unwrap();
        let models = crate::ModelManager::new(dir.path()).unwrap();
        assert!(load(&models, "my-flan-t5").is_none());
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny-t5");
        std::fs::create_dir(dir.path().join("my-flan-t5")).unwrap();
        for f in ["model.gguf", "config.json", "tokenizer.json"] {
            std::fs::copy(fixture.join(f), dir.path().join("my-flan-t5").join(f)).unwrap();
        }
        let model = load(&models, "my-flan-t5").unwrap();
        assert_eq!(model.id(), "my-flan-t5");
        assert_eq!(model.reading(), Reading::default());
        // the folder says how its model reads; a file Lake cannot follow, and no titles from it
        let reading = dir.path().join("my-flan-t5").join(READING_FILE);
        std::fs::write(
            &reading,
            r#"{"voice": "letter", "press": "^", "tidy": false}"#,
        )
        .unwrap();
        let marked = load(&models, "my-flan-t5").unwrap().reading();
        assert_eq!((marked.voice, marked.tidy), (VoiceMark::Letter, false));
        std::fs::write(&reading, r#"{"voice": "letter", "wearer": "me"}"#).unwrap();
        assert!(load(&models, "my-flan-t5").is_none());
        std::fs::remove_file(&reading).unwrap();
        // a name, never a path out of the models directory
        let outside = format!(
            "../{}/my-flan-t5",
            dir.path().file_name().unwrap().to_string_lossy()
        );
        assert!(dir.path().join(&outside).join("model.gguf").exists());
        assert!(load(&models, &outside).is_none());
        let absolute = dir.path().join("my-flan-t5");
        assert!(load(&models, &absolute.to_string_lossy()).is_none());
    }
}
