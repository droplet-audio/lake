//! Heuristic enrichment for the MVP: title from the first sentence, a short
//! summary, action items from cue phrases. A local LLM replaces this later
//! behind the same trait.
use anyhow::Result;
use lake_core::engines::{Enricher, Enrichment};
use lake_core::transcript::Transcript;
use regex::Regex;

pub struct HeuristicEnricher {
    /// A commitment or an instruction: "I'll", "need to", "remember to"…
    commitment: Regex,
    /// A deadline word: "due", "by Friday", "expires"…
    deadline: Regex,
    /// A sentence that opens with a verb in the imperative.
    imperative: Regex,
    /// A question, or small talk that no one will act on.
    not_action: Regex,
    /// Filler to strip from the front of an action: "Okay, ", "And then ".
    filler: Regex,
    /// Openers that make a poor title: "let's get started", "can you hear me".
    small_talk: Regex,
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
                r"(?i)(\?\s*$|^(hello|hi|hey|yeah|yes|no|okay|ok|alright|whatever|bye|thanks|thank you|sure|right|well)\b[^a-z]*$|^(should we|shall we|can we|could you|can you|could we|would you|do we|do you|did you|is it|are we|are you|what|when|where|who|why|how|which)\b)",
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
            name: Regex::new(r"\b([A-Z][a-z]{2,})\b").unwrap(),
        }
    }
}

fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if matches!(ch, '.' | '!' | '?') {
            let s = cur.trim().to_string();
            if !s.is_empty() {
                out.push(s);
            }
            cur.clear();
        }
    }
    let s = cur.trim().to_string();
    if !s.is_empty() {
        out.push(s);
    }
    out
}

impl HeuristicEnricher {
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
        let cued = self.commitment.is_match(body)
            || self.deadline.is_match(body)
            || self.imperative.is_match(body);
        if !cued {
            return None;
        }
        let mut item = body.trim_end_matches(['.', '!', ',', ';']).to_string();
        if let Some(first) = item.chars().next() {
            if first.is_lowercase() {
                item = first.to_uppercase().collect::<String>() + &item[first.len_utf8()..];
            }
        }
        Some(clip(&item, 140))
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
    format!("{cut}…")
}

impl Enricher for HeuristicEnricher {
    fn id(&self) -> &str {
        "heuristic-v1"
    }

    fn enrich(&self, t: &Transcript, _duration_ms: u64) -> Result<Enrichment> {
        let text = t.text();
        let sents = sentences(&text);
        // the first sentence that says something: not "Okay, let's get started"
        let title = sents
            .iter()
            .map(|s| self.filler.replace(s.trim(), "").trim().to_string())
            .find(|s| s.split_whitespace().count() >= 3 && !self.small_talk.is_match(s))
            .or_else(|| {
                sents
                    .iter()
                    .find(|s| s.split_whitespace().count() >= 3)
                    .cloned()
            })
            .map(|s| {
                let s = s.trim_end_matches(['.', '!', '?']);
                let mut t = s.to_string();
                if let Some(first) = t.chars().next() {
                    if first.is_lowercase() {
                        t = first.to_uppercase().collect::<String>() + &t[first.len_utf8()..];
                    }
                }
                clip(&t, 60)
            })
            .unwrap_or_default();
        let summary = if sents.is_empty() {
            None
        } else {
            Some(clip(
                &sents.iter().take(3).cloned().collect::<Vec<_>>().join(" "),
                320,
            ))
        };
        let mut actions: Vec<String> = Vec::new();
        for s in &sents {
            if let Some(a) = self.action_item(s) {
                if !actions.iter().any(|x| x.eq_ignore_ascii_case(&a)) {
                    actions.push(a);
                }
            }
            if actions.len() == 8 {
                break;
            }
        }
        // capitalised words that are not sentence starts and recur: people or places
        let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
        for s in &sents {
            for (i, w) in s.split_whitespace().enumerate() {
                if i == 0 {
                    continue;
                }
                if let Some(c) = self.name.captures(w) {
                    *counts.entry(c[1].to_string()).or_insert(0) += 1;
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
        let e = HeuristicEnricher::new().enrich(&t, 1000).unwrap();
        assert_eq!(e.title, "Quick standup for the Droplet firmware");
        let t = Transcript {
            segments: vec![seg("Testing, testing one, two, three.")],
            ..Default::default()
        };
        let e = HeuristicEnricher::new().enrich(&t, 1000).unwrap();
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
