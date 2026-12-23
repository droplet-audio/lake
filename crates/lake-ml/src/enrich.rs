//! Heuristic enrichment for the MVP: title from the first sentence that says
//! something, a short summary, action items from cue phrases. A local LLM
//! replaces this later behind the same trait.
//!
//! The parts of a clip that are a film or the radio (`EnrichInput::media`) are
//! someone else's words. The title and the summary come from the wearer's own
//! words when there are any, and action items and names always do.
use anyhow::Result;
use lake_core::engines::{EnrichInput, Enricher, Enrichment, TimeRange};
use lake_core::transcript::Transcript;
use regex::Regex;

/// Longest title, in characters; a longer sentence is cut at a word.
const TITLE_CHARS: usize = 72;
/// Fewer own words than this and the clip is all programme: its title may
/// quote the programme.
const MIN_OWN_WORDS: usize = 3;

pub struct HeuristicEnricher {
    /// A commitment or an instruction: "I'll", "need to", "remember to"…
    commitment: Regex,
    /// A deadline word: "due", "by Friday", "expires"…
    deadline: Regex,
    /// A sentence that opens with a verb in the imperative.
    imperative: Regex,
    /// A question, small talk, a feeling or a goodbye: nothing anyone will act on.
    not_action: Regex,
    /// "Let's see", "let's make sure it works": doing it now, not a task for later.
    doing_now: Regex,
    /// Filler to strip from the front of an action: "Okay, ", "And then ".
    filler: Regex,
    /// Openers that make a poor title: "let's get started", "can you hear me".
    small_talk: Regex,
    /// Sounds that are not words: humming, "mm", "ta-tum".
    sound: Regex,
    name: Regex,
}

impl Default for HeuristicEnricher {
    fn default() -> Self {
        Self::new()
    }
}

impl HeuristicEnricher {
    pub fn new() -> Self {
        HeuristicEnricher {
            commitment: Regex::new(
                r"(?i)\b(i'll|i will|we'll|we will|i'm going to|we're going to|i am going to|we are going to|i need to|we need to|you need to|needs to|i have to|we have to|you have to|has to|got to|gotta|i should|we should|you should|i must|we must|you must|remind me|reminder to|remember to|don't forget|do not forget|make sure|be sure to|todo|to-do|action item|follow up|follow-up|get back to)\b",
            )
            .unwrap(),
            deadline: Regex::new(
                r"(?i)\b(due|deadline|expires?|(by|before) (monday|tuesday|wednesday|thursday|friday|saturday|sunday|tomorrow|tonight|next week|next month|the end of|end of|the \d+(st|nd|rd|th)|\d+(st|nd|rd|th)))\b",
            )
            .unwrap(),
            imperative: Regex::new(
                r"(?i)^(pick up|book|call|send|return|buy|email|text|schedule|review|write|fix|order|check|pay|finish|submit|prepare|set up|update|ask|bring|cancel|confirm|renew|ship|sketch|draft|print|sign|read|reply|respond|look into|look up|find|get|grab|drop off|clean|wash|take|move|post|push|merge|test|measure|print|file|fill|register|apply|install|upload|download|back up|charge|water|feed|pack|plan|invite|remind|tell|talk to|meet|visit)\b",
            )
            .unwrap(),
            not_action: Regex::new(
                r"(?i)(\?\s*$|^(hello|hi|hey|yeah|yes|no|okay|ok|alright|whatever|bye|thanks|thank you|sure|right|well)\b[^a-z]*$|^(should we|shall we|can we|could you|can you|could we|would you|do we|do you|did you|is it|are we|are you|what|when|where|who|why|how|which)\b|\b(i'll|i will|we'll|we will) (see|catch|talk to|speak to) (you|ya|you all|you guys|you both)\b|\b(i'll|i will|we'll|we will|i'm going to|we're going to) (be|feel|get) (really |so |very |pretty |quite |too |a bit |a little )*(sad|happy|glad|fine|okay|ok|sorry|honest|mad|angry|upset|sick|tired|bored|surprised|shocked|amazed|damned|dead|rich|famous|lucky)\b)",
            )
            .unwrap(),
            doing_now: Regex::new(
                r"(?i)^let's (just )?(see|make sure|try|test|check|find out|hope|go|do (it|this|that))\b",
            )
            .unwrap(),
            filler: Regex::new(
                r"(?i)^((okay|ok|alright|so|and|then|also|well|anyway|but|yeah|right|oh|um|uh|now|next|plus|first|second|third|finally|lastly)[,\s]+)+",
            )
            .unwrap(),
            small_talk: Regex::new(
                r"(?i)^(let's (get started|begin|start|go)|(hello|hi|hey)\b|can you hear me|good (morning|afternoon|evening)[.,!]?$|quick (standup|check-in|update)[.,!]?$|testing[, ]|thanks|thank you|is this (thing )?on|one[, ]+two[, ]+three)",
            )
            .unwrap(),
            sound: Regex::new(
                r"(?i)^(da|ba|la|na|ta|pa|dum|dun|mun|tum|bum|pum|bom|doo|dee|tat|tra|hm+|m+|mhm|uh|um|ah|oh|ooh|eh|sh+)$",
            )
            .unwrap(),
            name: Regex::new(r"\b([A-Z][a-z]{2,})\b").unwrap(),
        }
    }
}

/// The sentences of `text`, by the router's rule ("Dr. Halloran" is one name,
/// not the end of a sentence).
fn sentences(text: &str) -> Vec<String> {
    crate::router::sentences(text)
        .into_iter()
        .map(|(a, b)| text[a..b].to_string())
        .collect()
}

/// The transcript's text with the media parts left out: the words said
/// outside every range of `media`.
pub(crate) fn own_text(t: &Transcript, media: &[TimeRange]) -> String {
    let quiet = |ms: u32| media.iter().any(|r| r.holds(ms));
    let mut out: Vec<String> = Vec::new();
    for seg in &t.segments {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = text.split_whitespace().collect();
        if seg.words.len() == tokens.len() {
            let kept: Vec<&str> = tokens
                .iter()
                .zip(&seg.words)
                .filter(|(_, w)| !quiet(w.start_ms))
                .map(|(tok, _)| *tok)
                .collect();
            if !kept.is_empty() {
                out.push(kept.join(" "));
            }
        } else if !quiet(seg.start_ms) {
            out.push(text.to_string());
        }
    }
    out.join(" ")
}

/// A word of the clip as it was heard.
pub(crate) struct Heard<'a> {
    pub text: &'a str,
    /// When it was said; of a sentence without word times, when that began.
    pub start_ms: u32,
    /// Whose voice (`Segment::speaker_id`), where the voices were told apart.
    pub voice: Option<&'a str>,
}

/// The clip's words one by one, the media parts left out as in `own_text`,
/// with when and by whom each was said. A sentence without word times gives
/// its words the time it began.
pub(crate) fn own_words<'a>(t: &'a Transcript, media: &[TimeRange]) -> Vec<Heard<'a>> {
    let quiet = |ms: u32| media.iter().any(|r| r.holds(ms));
    let mut out = Vec::new();
    for seg in &t.segments {
        let voice = seg.speaker_id.as_deref();
        let timed = seg.words.iter().map(|w| (w.text.trim(), w.start_ms));
        let untimed = seg.text.split_whitespace().map(|w| (w, seg.start_ms));
        let words: Vec<(&str, u32)> = if seg.words.is_empty() {
            untimed.collect()
        } else {
            timed.collect()
        };
        for (text, start_ms) in words {
            if !text.is_empty() && !quiet(start_ms) {
                out.push(Heard {
                    text,
                    start_ms,
                    voice,
                });
            }
        }
    }
    out
}

impl HeuristicEnricher {
    fn is_sound(&self, word: &str) -> bool {
        let w = word.trim_matches(|c: char| !c.is_alphanumeric());
        !w.is_empty() && w.split('-').all(|part| self.sound.is_match(part))
    }

    /// A sentence without the humming at its front; None if nothing is left
    /// ("Da ba da da da.", "Mm.", "Ta-tum.").
    fn without_sounds(&self, sentence: &str) -> Option<String> {
        let words: Vec<&str> = sentence.split_whitespace().collect();
        let lead = words.iter().take_while(|w| self.is_sound(w)).count();
        let rest = &words[lead..];
        let sounds = rest.iter().filter(|w| self.is_sound(w)).count();
        // mostly humming with a stray word in it is still humming
        if rest.is_empty() || (rest.len() >= 5 && sounds * 5 >= rest.len() * 4) {
            return None;
        }
        Some(rest.join(" "))
    }

    /// A sentence that someone will act on, tidied into a list item; or None.
    fn action_item(&self, sentence: &str) -> Option<String> {
        let s = sentence.trim();
        if self.not_action.is_match(s) {
            return None;
        }
        // "Reminder. Call the dentist" -> the cue is a sentence of its own
        let body = self.filler.replace(s, "").into_owned();
        let body = body.trim();
        if body.split_whitespace().count() < 3 {
            return None;
        }
        let dated = self.deadline.is_match(body);
        if self.doing_now.is_match(body) && !dated {
            return None;
        }
        let cued = self.commitment.is_match(body) || dated || self.imperative.is_match(body);
        if !cued {
            return None;
        }
        let item = body.trim_end_matches(['.', '!', ',', ';']);
        Some(clip(&capitalised(item), 140))
    }

    /// The title: the first sentence that says something.
    fn title(&self, sents: &[String]) -> String {
        let tidy: Vec<String> = sents
            .iter()
            .map(|s| self.filler.replace(s.trim(), "").trim().to_string())
            .collect();
        let long = |s: &&String| s.split_whitespace().count() >= 3;
        let pick = tidy
            .iter()
            .filter(long)
            .find(|s| !self.small_talk.is_match(s))
            .or_else(|| tidy.iter().find(long))
            .cloned()
            // a few words in all ("Testing. Testing"): they are the title
            .unwrap_or_else(|| sents.join(" "));
        let pick = pick.trim().trim_end_matches(['.', '!', '?', ',', ';', ':']);
        clip(&capitalised(pick), TITLE_CHARS)
    }
}

fn capitalised(s: &str) -> String {
    match s.chars().next() {
        Some(first) if first.is_lowercase() => {
            first.to_uppercase().collect::<String>() + &s[first.len_utf8()..]
        }
        _ => s.to_string(),
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut cut: String = s.chars().take(max).collect();
    if let Some(i) = cut.rfind(' ') {
        cut.truncate(i);
    }
    let cut = cut.trim_end_matches([',', ';', ':', '.']);
    format!("{cut}…")
}

impl Enricher for HeuristicEnricher {
    fn id(&self) -> &str {
        "heuristic-v2"
    }

    fn enrich(&self, input: &EnrichInput) -> Result<Enrichment> {
        let all = input.transcript.text();
        let own = own_text(input.transcript, input.media);
        let has_own = own.split_whitespace().count() >= MIN_OWN_WORDS;
        // What the memory is about: the wearer's words, or, when the clip is
        // nothing but a programme, the programme.
        let about = if has_own { &own } else { &all };
        let said: Vec<String> = sentences(about)
            .iter()
            .filter_map(|s| self.without_sounds(s))
            .collect();
        let title = if said.is_empty() {
            // nothing but humming: better than a file name
            let raw = all.trim().trim_end_matches(['.', '!', '?', ',']);
            clip(&capitalised(raw), TITLE_CHARS)
        } else {
            self.title(&said)
        };
        // A summary that only repeats the title is noise.
        let plain = |s: &str| -> String {
            s.chars()
                .filter(|c| c.is_alphanumeric() || c.is_whitespace())
                .flat_map(char::to_lowercase)
                .collect()
        };
        let summary = Some(clip(
            &said.iter().take(3).cloned().collect::<Vec<_>>().join(" "),
            320,
        ))
        .filter(|s| plain(s) != plain(&title));
        let mut actions: Vec<String> = Vec::new();
        let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
        if has_own || input.media.is_empty() {
            let mine: Vec<String> = sentences(&own)
                .iter()
                .filter_map(|s| self.without_sounds(s))
                .collect();
            for s in &mine {
                if actions.len() < 8 {
                    if let Some(a) = self.action_item(s) {
                        if !actions.iter().any(|x| x.eq_ignore_ascii_case(&a)) {
                            actions.push(a);
                        }
                    }
                }
                // capitalised words that are not sentence starts and recur:
                // people or places
                for (i, w) in s.split_whitespace().enumerate() {
                    if i == 0 {
                        continue;
                    }
                    if let Some(c) = self.name.captures(w) {
                        *counts.entry(c[1].to_string()).or_insert(0) += 1;
                    }
                }
            }
        }
        let people: Vec<String> = counts
            .into_iter()
            .filter(|(_, n)| *n >= 2)
            .map(|(w, _)| w)
            .take(6)
            .collect();
        Ok(Enrichment {
            title,
            summary,
            actions,
            tags: Vec::new(),
            people,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enrich(t: &Transcript, media: &[TimeRange]) -> Enrichment {
        HeuristicEnricher::new()
            .enrich(&EnrichInput {
                transcript: t,
                duration_ms: t.segments.last().map_or(0, |s| s.end_ms as u64),
                media,
                press_ms: None,
            })
            .unwrap()
    }

    #[test]
    fn the_words_of_a_clip_come_with_their_times_and_voices() {
        let mut t = clip_of(&[
            (0, "They came up with a price."),
            (10, "It was on the radio."),
            (20, "Nobody timed this one."),
        ]);
        // the recogniser wrote two of its words as one in the sentence
        t.segments[0].text = "They came up witha price.".into();
        t.segments[0].speaker_id = Some("S1".into());
        t.segments[2].words.clear();
        let radio = [TimeRange {
            start_ms: 10_000,
            end_ms: 13_000,
        }];
        let heard: Vec<(&str, u32, Option<&str>)> = own_words(&t, &radio)
            .iter()
            .map(|w| (w.text, w.start_ms, w.voice))
            .collect();
        assert_eq!(
            heard,
            [
                ("They", 0, Some("S1")),
                ("came", 1_000, Some("S1")),
                ("up", 2_000, Some("S1")),
                ("with", 3_000, Some("S1")),
                ("a", 4_000, Some("S1")),
                ("price.", 5_000, Some("S1")),
                // the first three words fell in the programme
                ("the", 13_000, None),
                ("radio.", 14_000, None),
                // no word times: the sentence's start for each
                ("Nobody", 20_000, None),
                ("timed", 20_000, None),
                ("this", 20_000, None),
                ("one.", 20_000, None),
            ]
        );
    }

    /// Segments of (start in seconds, text), a word a second.
    fn clip_of(parts: &[(u32, &str)]) -> Transcript {
        use lake_core::transcript::{Segment, Word};
        Transcript {
            segments: parts
                .iter()
                .map(|&(at, text)| {
                    let words: Vec<Word> = text
                        .split_whitespace()
                        .enumerate()
                        .map(|(i, w)| Word {
                            start_ms: (at + i as u32) * 1000,
                            end_ms: (at + i as u32) * 1000 + 800,
                            text: w.into(),
                            confidence: None,
                        })
                        .collect();
                    Segment {
                        start_ms: at * 1000,
                        end_ms: (at + words.len() as u32) * 1000,
                        text: text.into(),
                        speaker: None,
                        speaker_id: None,
                        words,
                    }
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn humming_is_not_a_title() {
        let t = clip_of(&[
            (12, "Da ba da da da da da. This is a long recording to try the new board. Let's make sure the memory holds up and nothing breaks."),
            (61, "Oh"),
            (90, "Mm."),
            (111, "Ta-tum."),
        ]);
        let e = enrich(&t, &[]);
        assert_eq!(e.title, "This is a long recording to try the new board");
        assert_eq!(
            e.summary.as_deref(),
            Some("This is a long recording to try the new board. Let's make sure the memory holds up and nothing breaks.")
        );
        // trying it out now is not a task for later
        assert!(e.actions.is_empty(), "{:?}", e.actions);

        let t = clip_of(&[
            (15, "Dum dum dum dum dum dum dum dum dum."),
            (23, "One, two, three Oh wait, I didn't press it. Okay."),
            (30, "One, two, three, three."),
        ]);
        assert_eq!(
            enrich(&t, &[]).title,
            "One, two, three Oh wait, I didn't press it"
        );
        // humming at the front of a sentence goes; the sentence stays
        let t = clip_of(&[(0, "Da da dum, where did I leave the charger.")]);
        assert_eq!(enrich(&t, &[]).title, "Where did I leave the charger");
        // nothing but humming is still better than a file name
        let t = clip_of(&[(0, "La la la."), (4, "Mm.")]);
        assert_eq!(enrich(&t, &[]).title, "La la la. Mm");
    }

    #[test]
    fn a_few_words_are_their_own_title_and_need_no_summary() {
        let t = clip_of(&[(32, "Testing."), (35, "Testing")]);
        let e = enrich(&t, &[]);
        assert_eq!(e.title, "Testing. Testing");
        assert_eq!(e.summary, None, "it would only repeat the title");
        let t = clip_of(&[(35, "Hello test test test.")]);
        let e = enrich(&t, &[]);
        assert_eq!(e.title, "Hello test test test");
        assert_eq!(e.summary, None, "it would only repeat the title");
    }

    #[test]
    fn a_title_keeps_its_doctor() {
        let t = clip_of(&[(
            0,
            "Marlow and his friend in blue here, Dr. Halloran, are customers. And they are guests, Edwin.",
        )]);
        assert_eq!(
            enrich(&t, &[]).title,
            "Marlow and his friend in blue here, Dr. Halloran, are customers"
        );
        // a long sentence is cut at a word, with no comma left hanging
        let t = clip_of(&[(
            0,
            "The quarterly numbers for the northern region came in lower than anyone, including finance, had expected this year.",
        )]);
        let title = enrich(&t, &[]).title;
        assert!(
            title.chars().count() <= TITLE_CHARS + 1 && title.ends_with('…'),
            "{title}"
        );
        assert!(!title.contains(",…"), "{title}");
    }

    #[test]
    fn a_film_gives_no_action_items_and_no_people() {
        // the wearer speaks, then a film plays from 0:40
        let t = clip_of(&[
            (
                5,
                "Okay, long clip test. I need to email Marta about the enclosure by Friday.",
            ),
            (
                40,
                "Where is the ledger, Desmond? I promise you will regret this, Desmond.",
            ),
            (
                60,
                "I'll see you around. You need to tell Victor the inspectors are coming, Victor.",
            ),
        ]);
        let film = [TimeRange {
            start_ms: 39_000,
            end_ms: 90_000,
        }];
        let e = enrich(&t, &film);
        assert_eq!(e.title, "Long clip test");
        assert_eq!(
            e.actions,
            ["I need to email Marta about the enclosure by Friday"]
        );
        assert!(e.people.is_empty(), "{:?}", e.people);
        // without the media parts the film leaks in: this is what the parts are for
        let leak = enrich(&t, &[]);
        assert!(leak.actions.len() > 1 && leak.people.contains(&"Desmond".to_string()));

        // nothing but the film: the title may quote it, the rest stays empty
        let all = [TimeRange {
            start_ms: 0,
            end_ms: u32::MAX,
        }];
        let e = enrich(&t, &all);
        assert_eq!(e.title, "Long clip test");
        assert!(e.actions.is_empty() && e.people.is_empty());
    }

    #[test]
    fn feelings_and_goodbyes_are_not_actions() {
        let a = actions(
            "I'll be really sad if it breaks. I'll see you around. We'll talk to you guys later. \
             I'm going to be so happy when this ships. Let's see if it works. Let's make sure it records.",
        );
        assert!(a.is_empty(), "{a:?}");
        let a = actions(
            "I'll be at the dentist at three, remind me to bring the form. Let's make sure the invoice goes out by Friday. I'll see the landlord about the boiler.",
        );
        assert_eq!(
            a,
            [
                "I'll be at the dentist at three, remind me to bring the form",
                "Let's make sure the invoice goes out by Friday",
                "I'll see the landlord about the boiler",
            ]
        );
    }

    fn actions(text: &str) -> Vec<String> {
        let e = HeuristicEnricher::new();
        sentences(text)
            .iter()
            .filter_map(|s| e.action_item(s))
            .collect()
    }

    #[test]
    fn questions_and_small_talk_are_not_actions() {
        let a = actions(
            "Hello? Hey, can you hear me? Should we bring anything? How's we got to do it? \
             Okay. Thanks everyone. Whatever. We have a bunch of the came more than that.",
        );
        assert!(a.is_empty(), "{a:?}");
    }

    #[test]
    fn errands_become_a_list() {
        let a = actions(
            "Okay, things to do before the weekend. Pick up the dry cleaning on Elm Street, it closes at six. \
             Groceries: eggs, oat milk, two lemons. Then book the dentist for sometime in the first week of December. \
             And return the library books, they're due on Monday.",
        );
        assert_eq!(
            a,
            [
                "Pick up the dry cleaning on Elm Street, it closes at six",
                "Book the dentist for sometime in the first week of December",
                "Return the library books, they're due on Monday",
            ]
        );
    }

    #[test]
    fn commitments_in_a_meeting() {
        let a = actions(
            "Okay, let's get started. Quick standup for the Droplet firmware. \
             I have a fix on a branch, it needs review before Thursday. Good. I'll review it tomorrow morning. \
             We ship firmware zero point four on Friday with the pairing fix. And I'll write up the release notes. \
             Anything else? No? Thanks everyone.",
        );
        assert_eq!(
            a,
            [
                "I have a fix on a branch, it needs review before Thursday",
                "I'll review it tomorrow morning",
                "I'll write up the release notes",
            ]
        );
    }

    #[test]
    fn titles_skip_openers() {
        use lake_core::transcript::{Segment, Transcript};
        let seg = |text: &str| Segment {
            start_ms: 0,
            end_ms: 1000,
            text: text.into(),
            speaker: None,
            speaker_id: None,
            words: Vec::new(),
        };
        let t = Transcript {
            segments: vec![seg(
                "Okay, let's get started. Quick standup for the Droplet firmware. Flo, where are we on the pairing bug?",
            )],
            ..Default::default()
        };
        let e = enrich(&t, &[]);
        assert_eq!(e.title, "Quick standup for the Droplet firmware");
        let t = Transcript {
            segments: vec![seg("Testing, testing one, two, three.")],
            ..Default::default()
        };
        let e = enrich(&t, &[]);
        assert_eq!(e.title, "Testing, testing one, two, three");
    }

    #[test]
    fn a_reminder_keeps_its_deadline() {
        let a = actions(
            "Reminder. Call the dentist's office Monday morning and ask whether the insurance covers the night guard. \
             Also, the car inspection sticker expires at the end of the month.",
        );
        assert_eq!(
            a,
            [
                "Call the dentist's office Monday morning and ask whether the insurance covers the night guard",
                "The car inspection sticker expires at the end of the month",
            ]
        );
    }
}
