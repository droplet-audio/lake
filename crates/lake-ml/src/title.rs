//! Titles from a model on this computer.
//!
//! A title is the clip's first sentence (`HeuristicEnricher`) until a title
//! model is in the library's models directory: a fine-tuned flan-t5 in a
//! folder (`title_t5.rs`). Then, for a clip in English with at least 40 of
//! the wearer's own words:
//!
//! 1. the words are tidied (no "Yeah." sentences, no "um");
//! 2. the model titles the first 170 of them, and its title is taken as
//!    written.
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

use anyhow::Result;
use lake_core::engines::{EnrichInput, Enricher, Enrichment};
use regex::Regex;

use crate::enrich::{own_text, HeuristicEnricher};
use crate::title_t5::T5Titler;

/// Clips with fewer of the wearer's words than this keep their first sentence:
/// it is the whole clip, and nothing reads better.
pub const MIN_WORDS: usize = 40;
/// Words of the clip's opening that the model titles.
const OPENING_WORDS: usize = 170;

/// Ordinary English words (lower case), one a line, counted from captions
/// that write them in lower case. Names are not in it.
const ORDINARY: &str = include_str!("ordinary_words.txt");

/// Writes a title for a passage.
pub trait TitleModel: Send + Sync {
    fn id(&self) -> &str;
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

    /// The model's title for `text`, or None when it gets none.
    fn model_title(&self, model: &dyn TitleModel, text: &str) -> Option<String> {
        let tidy = self.rules.tidy(text);
        let words: Vec<&str> = tidy.split_whitespace().collect();
        if words.len() < MIN_WORDS {
            return None;
        }
        // the recogniser does not always name the language, so the words decide
        if !self.rules.reads_as_english(&words) {
            return None;
        }
        let opening = words[..words.len().min(OPENING_WORDS)].join(" ");
        match model.title(&opening) {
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
        let own = own_text(input.transcript, input.media);
        if let Some(title) = self.model_title(model, &own) {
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
    fn reads_as_english(&self, words: &[&str]) -> bool {
        let known = words
            .iter()
            .filter(|w| {
                let w = w
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase();
                self.ordinary.contains(w.as_str())
            })
            .count();
        known * 3 >= words.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lake_core::engines::TimeRange;
    use lake_core::transcript::{Segment, Transcript};

    /// A model with one title, that counts how often it is asked and keeps
    /// what it was last shown.
    struct Fake(&'static str, std::sync::Mutex<(usize, String)>);
    impl Fake {
        fn new(title: &'static str) -> Arc<Fake> {
            Arc::new(Fake(title, Default::default()))
        }
        fn asked(&self) -> usize {
            self.1.lock().unwrap().0
        }
    }
    impl TitleModel for Fake {
        fn id(&self) -> &str {
            "fake-titler"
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
        e.enrich(&EnrichInput {
            transcript: t,
            duration_ms: 60_000,
            media,
        })
        .unwrap()
        .title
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
        let shown = model.1.lock().unwrap().1.clone();
        assert!(shown.starts_with("We drove down to the Kentucky Horse Park"));
        assert_eq!(shown.split_whitespace().count(), OPENING_WORDS);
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
        assert_eq!(load(&models, "my-flan-t5").unwrap().id(), "my-flan-t5");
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
