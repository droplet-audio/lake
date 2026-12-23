//! Titles from a tiny language model (5.8M parameters, a 4 to 7 MB file, CPU).
//!
//! The model reads a passage of about a hundred words and writes three to
//! eight words. It is small enough to invent a name now and then, so Lake
//! never takes its word alone:
//!
//! 1. the clip's own words are tidied (no "Yeah." sentences, no "um") and the
//!    model titles the opening;
//! 2. a title is refused when it holds a name or a number that was never said
//!    (`said_check`), a filler word, or the same word twice; the model then
//!    titles a few passages further into the clip, and the first title that
//!    passes is taken;
//! 3. nothing passes, a short clip, or words that are not English (the
//!    recogniser's language, or too few ordinary English words): the
//!    first-sentence title of `HeuristicEnricher` stays.
//!
//! Picking the candidate closest to the clip by the router's vectors was
//! measured on real speech and gained nothing over this order at six times
//! the work, so it is not here.
//!
//! A fine-tuned flan-t5 in a folder (`title_t5.rs`) is a title model too.
//! It is large enough that step 2 does harm: of 140 titles it wrote for
//! real speech the check refused twelve, eight of them good and one bad. So
//! its title of the opening is taken as written, and step 3 still holds.
//!
//! A title typed by hand is never replaced; the pipeline sees to that.
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use lake_core::engines::{EnrichInput, Enricher, Enrichment};
use regex::Regex;

use crate::enrich::{own_text, HeuristicEnricher};
use crate::title_t5::T5Titler;

/// Clips with fewer of the wearer's words than this keep their first sentence:
/// it is the whole clip, and nothing reads better.
pub const MIN_WORDS: usize = 40;
/// Words in a passage handed to the model (it reads 256 tokens at most).
const PASSAGE_WORDS: usize = 110;
/// Passages tried after the opening, spread evenly from the clip's start to
/// its end.
const PASSAGES: usize = 4;
/// Words of the clip's opening, titled first.
const OPENING_WORDS: usize = 170;

/// Ordinary English words (lower case), one a line: the words a title may use
/// although nobody said them ("discussion", "plans"). Names are not in it.
const ORDINARY: &str = include_str!("ordinary_words.txt");

/// Writes a title for a passage.
pub trait TitleModel: Send + Sync {
    fn id(&self) -> &str;
    fn title(&self, passage: &str) -> Result<String>;
    /// Whether its titles are checked against what was said (see the top of
    /// this file). The tiny model's are. A fine-tuned flan-t5's are not: on
    /// real speech the check refused more of its good titles than bad ones.
    fn checked(&self) -> bool {
        true
    }
}

/// The titler model file (GGUF), run on the CPU in pure Rust.
pub struct Titler {
    id: String,
    inner: titler::Titler,
}

impl Titler {
    pub fn open(id: &str, gguf: &Path) -> Result<Titler> {
        let inner =
            titler::Titler::from_path(gguf).map_err(|e| anyhow!("{}: {e}", gguf.display()))?;
        Ok(Titler {
            id: id.to_string(),
            inner,
        })
    }
}

/// The title model of this library: one of the manifest when it is
/// downloaded (`lake models pull <id>`), or a flan-t5 folder of that name
/// somebody put in the models directory (`title_t5.rs`). None otherwise, and
/// titles stay first sentences.
pub fn load(models: &crate::ModelManager, id: &str) -> Option<Arc<dyn TitleModel>> {
    if models.spec(id).is_none() {
        // a folder in the models directory, not a path to anywhere
        let mut parts = Path::new(id).components();
        let plain = matches!(parts.next(), Some(std::path::Component::Normal(_)));
        let dir = models.path(id);
        if !plain || parts.next().is_some() || !T5Titler::is_folder(&dir) {
            return None;
        }
        return match T5Titler::open(id, &dir) {
            Ok(t) => Some(Arc::new(t)),
            Err(e) => {
                tracing::warn!("title model: {e:#}");
                None
            }
        };
    }
    if !models.installed(id) {
        return None;
    }
    let file = models.spec(id)?.files.get("model")?;
    match Titler::open(id, &models.path(id).join(file)) {
        Ok(t) => Some(Arc::new(t)),
        Err(e) => {
            tracing::warn!("title model: {e:#}");
            None
        }
    }
}

impl TitleModel for Titler {
    fn id(&self) -> &str {
        &self.id
    }
    fn title(&self, passage: &str) -> Result<String> {
        self.inner
            .title(passage)
            .map_err(|e| anyhow!("titler: {e}"))
    }
}

/// `HeuristicEnricher`, with the title written by a model when one is
/// installed and its title passes the checks.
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

    /// The model's title for `text`, or None when no title passes.
    fn model_title(&self, model: &dyn TitleModel, text: &str) -> Option<String> {
        let tidy = self.rules.tidy(text);
        let words: Vec<&str> = tidy.split_whitespace().collect();
        if words.len() < MIN_WORDS {
            return None;
        }
        let mut passages = vec![words[..words.len().min(OPENING_WORDS)].join(" ")];
        if words.len() > OPENING_WORDS {
            passages.extend(spread(&words, PASSAGES, PASSAGE_WORDS));
        }
        // the recogniser does not always name the language, so the words decide
        if !self.rules.reads_as_english(&words) {
            return None;
        }
        if !model.checked() {
            // the opening's title as the model wrote it
            return match model.title(&passages[0]) {
                Ok(t) => Some(t.trim().to_string()).filter(|t| !t.is_empty()),
                Err(e) => {
                    tracing::warn!("{e:#}");
                    None
                }
            };
        }
        let said = said_words(text);
        for p in &passages {
            match model.title(p) {
                Ok(t) => match self.rules.said_check(t.trim(), &said) {
                    None => return Some(t.trim().to_string()),
                    Some(why) => tracing::debug!("title {t:?} refused: {why}"),
                },
                Err(e) => {
                    tracing::warn!("{e:#}");
                    return None;
                }
            }
        }
        None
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

/// `n` passages of `size` words, spread evenly over `words`.
fn spread(words: &[&str], n: usize, size: usize) -> Vec<String> {
    if words.len() <= size {
        return vec![words.join(" ")];
    }
    let step = (words.len() - size) as f32 / (n.max(2) - 1) as f32;
    (0..n)
        .map(|i| {
            let at = (i as f32 * step) as usize;
            words[at..at + size].join(" ")
        })
        .collect()
}

const STOP: [&str; 24] = [
    "a", "an", "the", "and", "or", "nor", "but", "for", "of", "in", "on", "at", "to", "vs", "via",
    "with", "from", "by", "is", "are", "as", "it", "its", "this",
];

/// Words that give a title away as an echo of small talk.
const FILLER: [&str; 15] = [
    "yeah", "yep", "mm", "hmm", "mm-hmm", "uh", "um", "oh", "okay", "ok", "alright", "pretty",
    "really", "just", "gonna",
];

fn title_words(title: &str) -> impl Iterator<Item = &str> {
    title
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '$' || c == '-'))
        .map(|w| w.trim_matches(['\'', '-']))
        .filter(|w| !w.is_empty())
}

/// A word without its ending, so "Complications" was said when
/// "complication" was.
fn stem(word: &str) -> String {
    let w = word
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    let w = w.strip_suffix("'s").unwrap_or(&w);
    let long = |rest: &str| rest.chars().count() >= 3;
    for suffix in ["ing", "ed", "ly"] {
        if let Some(rest) = w.strip_suffix(suffix).filter(|r| long(r)) {
            return rest.to_string();
        }
    }
    if let Some(rest) = w.strip_suffix("ies").filter(|r| long(r)) {
        return format!("{rest}y");
    }
    if let Some(rest) = w.strip_suffix("es").filter(|r| long(r)) {
        if ["ss", "x", "z", "ch", "sh"]
            .iter()
            .any(|e| rest.ends_with(e))
        {
            return rest.to_string();
        }
    }
    match w.strip_suffix('s').filter(|r| long(r) && !r.ends_with('s')) {
        Some(rest) => rest.to_string(),
        None => w.to_string(),
    }
}

/// Every word of `text`, stemmed.
fn said_words(text: &str) -> HashSet<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '$'))
        .filter(|w| !w.is_empty())
        .map(stem)
        .collect()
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

    /// None when `title` may stand, else why not. Every word of a title was
    /// said in the clip, or is an ordinary word. A name or a number that was
    /// never said fails: "Puerto Rico Horse Park" for a clip about the
    /// Kentucky Horse Park.
    fn said_check(&self, title: &str, said: &HashSet<String>) -> Option<String> {
        let words: Vec<&str> = title_words(title).collect();
        if words.len() < 2 {
            return Some("too short".into());
        }
        let mut seen: HashSet<String> = HashSet::new();
        for w in &words {
            let lower = w.to_lowercase();
            let bare = lower.trim_end_matches("'s").trim_end_matches('s');
            if FILLER.contains(&lower.as_str()) || FILLER.contains(&bare) {
                return Some(format!("filler: {w}"));
            }
            if STOP.contains(&lower.as_str()) {
                continue;
            }
            if !seen.insert(stem(w)) {
                return Some(format!("twice: {w}"));
            }
            // "Utao-Inspired": each part is checked
            for part in w.split('-').filter(|p| !p.is_empty()) {
                if said.contains(&stem(part)) {
                    continue;
                }
                if part.chars().any(|c| c.is_ascii_digit()) {
                    return Some(format!("number never said: {part}"));
                }
                if !self.ordinary.contains(part.to_lowercase().as_str()) {
                    return Some(format!("never said: {part}"));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lake_core::engines::TimeRange;
    use lake_core::transcript::{Segment, Transcript};

    /// A model that answers each passage from a list, by a word it holds.
    struct Fake(Vec<(&'static str, &'static str)>);
    impl TitleModel for Fake {
        fn id(&self) -> &str {
            "fake-titler"
        }
        fn title(&self, passage: &str) -> Result<String> {
            let hit = self.0.iter().find(|(key, _)| passage.contains(key));
            Ok(hit.map_or("Nothing To Say Here", |(_, t)| t).to_string())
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
    fn a_name_that_was_never_said_is_refused() {
        let r = Rules::new();
        let said = said_words(HORSES);
        assert_eq!(
            r.said_check("Puerto Rico Horse Park", &said),
            Some("never said: Puerto".into())
        );
        assert_eq!(r.said_check("Kentucky Horse Park Visit", &said), None);
        // an ordinary word nobody said is fine; a number nobody said is not
        assert_eq!(r.said_check("Family Trip to the Horse Park", &said), None);
        assert_eq!(
            r.said_check("Horse Park Tickets for 650", &said),
            Some("number never said: 650".into())
        );
        assert_eq!(
            r.said_check("Yeah and the Horse Park", &said),
            Some("filler: Yeah".into())
        );
        assert_eq!(
            r.said_check("Horses and the Horse Park", &said),
            Some("twice: Horse".into())
        );
    }

    #[test]
    fn the_model_writes_the_title_when_it_passes() {
        let fake = Fake(vec![("Kentucky", "Kentucky Horse Park Visit")]);
        let e = TitlingEnricher::new(Some(Arc::new(fake)));
        assert_eq!(e.id(), "heuristic-v2+fake-titler");
        assert_eq!(
            title_of(&e, &clip(HORSES, Some("en")), &[]),
            "Kentucky Horse Park Visit"
        );
    }

    #[test]
    fn a_made_up_name_falls_back_to_the_first_sentence() {
        let fake = Fake(vec![("Kentucky", "Puerto Rico Horse Park")]);
        let e = TitlingEnricher::new(Some(Arc::new(fake)));
        assert_eq!(
            title_of(&e, &clip(HORSES, None), &[]),
            "We drove down to the Kentucky Horse Park on Saturday with the kids"
        );
    }

    #[test]
    fn short_clips_other_languages_and_no_model_keep_the_first_sentence() {
        let fake = || Fake(vec![("", "Kentucky Horse Park Visit")]);
        let e = TitlingEnricher::new(Some(Arc::new(fake())));
        let short = "Remember to call the dentist on Thursday about the Kentucky trip.";
        assert_eq!(
            title_of(&e, &clip(short, Some("en")), &[]),
            "Remember to call the dentist on Thursday about the Kentucky trip"
        );
        let first = "We drove down to the Kentucky Horse Park on Saturday with the kids";
        assert_eq!(title_of(&e, &clip(HORSES, Some("hu")), &[]), first);
        // the recogniser named no language: the words decide
        let magyar = "Szóval tegnap elmentünk a piacra és vettünk egy csomó zöldséget, mert a hétvégén jönnek a nagyszülők. Anyám azt mondta, hogy főzzünk valami rendeset, nem csak tésztát, mint mindig. Aztán a gyerekek is segítettek pakolni, és este még süteményt is sütöttünk a szomszédoknak, akik nagyon örültek neki.";
        let any = TitlingEnricher::new(Some(Arc::new(Fake(vec![("", "Csomó Zöldséget Vettünk")]))));
        assert!(title_of(&any, &clip(magyar, None), &[]).starts_with("Szóval tegnap"));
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
    fn a_refused_opening_title_gives_way_to_a_later_passage() {
        // the start is about the lease, the rest about the garden
        let lease = "The lease on the flat runs through August and they want more rent. ";
        let garden = "The tomatoes in the garden need water and the beans need a taller frame. ";
        let text = format!("{}{}", lease.repeat(14), garden.repeat(40));
        let fake = Fake(vec![
            ("lease", "Santiago Lease Renewal"),
            ("garden", "Tomatoes and Beans in the Garden"),
        ]);
        let e = TitlingEnricher::new(Some(Arc::new(fake)));
        assert_eq!(
            title_of(&e, &clip(&text, Some("en")), &[]),
            "Tomatoes and Beans in the Garden"
        );
    }

    /// A model whose titles are not checked.
    struct Trusted(&'static str, std::sync::Mutex<usize>);
    impl TitleModel for Trusted {
        fn id(&self) -> &str {
            "trusted"
        }
        fn title(&self, _passage: &str) -> Result<String> {
            *self.1.lock().unwrap() += 1;
            Ok(self.0.to_string())
        }
        fn checked(&self) -> bool {
            false
        }
    }

    #[test]
    fn a_model_that_is_not_checked_titles_the_opening_and_is_taken_at_its_word() {
        // a word twice and a word nobody said: the tiny model's title would go
        let model = Arc::new(Trusted("Draft Horses and Carriage Horses", 0.into()));
        let e = TitlingEnricher::new(Some(model.clone()));
        let long = HORSES.repeat(6);
        assert_eq!(
            title_of(&e, &clip(&long, Some("en")), &[]),
            "Draft Horses and Carriage Horses"
        );
        assert_eq!(*model.1.lock().unwrap(), 1);
        // no title, a short clip or another language: the first sentence
        let silent = TitlingEnricher::new(Some(Arc::new(Trusted(" ", 0.into()))));
        let first = title_of(&TitlingEnricher::new(None), &clip(&long, Some("en")), &[]);
        assert_eq!(title_of(&silent, &clip(&long, Some("en")), &[]), first);
        let short = "We drove down to the Kentucky Horse Park on Saturday.";
        title_of(&e, &clip(short, Some("en")), &[]);
        title_of(&e, &clip(&long, Some("de")), &[]);
        assert_eq!(*model.1.lock().unwrap(), 1);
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
        assert!(!model.checked());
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

    /// The real model through Lake's wrapper:
    /// `LAKE_TITLER_GGUF=<file> cargo test -p lake-ml -- --ignored real_model`.
    #[test]
    #[ignore = "needs the model file in LAKE_TITLER_GGUF"]
    fn real_model_titles_a_clip() {
        let path = std::env::var("LAKE_TITLER_GGUF").expect("LAKE_TITLER_GGUF");
        let model = Titler::open("titler-v2", Path::new(&path)).unwrap();
        let e = TitlingEnricher::new(Some(Arc::new(model)));
        let title = title_of(&e, &clip(HORSES, Some("en")), &[]);
        println!("{title}");
        // the model's title when it passes, else the first sentence: both
        // hold only what was said
        assert_eq!(Rules::new().said_check(&title, &said_words(HORSES)), None);
    }
}
