//! Heuristic enrichment for the MVP: title from the first sentence, a short
//! summary, action items from cue phrases. A local LLM replaces this later
//! behind the same trait.
use anyhow::Result;
use lake_core::engines::{Enricher, Enrichment};
use lake_core::transcript::Transcript;
use regex::Regex;

pub struct HeuristicEnricher {
    action: Regex,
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
            action: Regex::new(r"(?i)\b(need to|needs to|have to|has to|should|must|remind me|remember to|don't forget|let's|todo|to do|action item|follow up|make sure|i'll|we'll|i will|we will)\b").unwrap(),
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
        let title = sents
            .iter()
            .find(|s| s.split_whitespace().count() >= 3)
            .map(|s| clip(s.trim_end_matches(['.', '!', '?']), 60))
            .unwrap_or_default();
        let summary = if sents.is_empty() {
            None
        } else {
            Some(clip(
                &sents.iter().take(3).cloned().collect::<Vec<_>>().join(" "),
                320,
            ))
        };
        let mut actions: Vec<String> = sents
            .iter()
            .filter(|s| self.action.is_match(s))
            .map(|s| clip(s, 140))
            .take(8)
            .collect();
        actions.dedup();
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
