//! Tier-1 classifier for the MVP: hashed bag of words (unigrams + bigrams +
//! shape tokens) and one sparse centroid per category, seeded from the
//! category description and updated from every correction. Replaceable by an
//! embedding model behind the same trait.
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use lake_core::config::Category;
use lake_core::engines::{Classifier, ClassifyInput, Scored};
use serde::{Deserialize, Serialize};

const DIMS: u64 = 1 << 20;
const SEED_WEIGHT: f32 = 1.0;
const EXAMPLE_WEIGHT: f32 = 2.0;
/// How much the clip's shape (length, pace, speakers) can add to the word
/// score once a category has examples: a nudge, never a verdict.
const SHAPE_BONUS: f32 = 0.05;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Centroid {
    /// Word features: the seed plus every confirmed example.
    weights: HashMap<u32, f32>,
    /// How many examples carried each shape token.
    #[serde(default)]
    shape: HashMap<u32, f32>,
    examples: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Learned {
    version: u32,
    categories: BTreeMap<String, Centroid>,
}

pub struct BowClassifier {
    path: PathBuf,
    learned: Learned,
}

fn hash(s: &str) -> u32 {
    // FNV-1a 64 folded to DIMS
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    (h % DIMS) as u32
}

const STOP: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "of", "to", "in", "on", "at", "for", "with", "is", "are",
    "was", "were", "be", "it", "that", "this", "i", "you", "we", "they", "he", "she", "so", "um",
    "uh", "yeah", "like", "just", "do", "did", "have", "has", "not", "no",
];

fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|t| t.trim_matches('\'').to_lowercase())
        .filter(|t| t.len() > 1 && !STOP.contains(&t.as_str()))
        .collect()
}

/// Sparse, L2-normalised feature vector of the words (unigrams, bigrams).
pub fn featurize(input: &ClassifyInput) -> HashMap<u32, f32> {
    let toks = tokens(input.text);
    let mut counts: HashMap<u32, f32> = HashMap::new();
    for t in &toks {
        *counts.entry(hash(t)).or_insert(0.0) += 1.0;
    }
    for w in toks.windows(2) {
        *counts
            .entry(hash(&format!("{} {}", w[0], w[1])))
            .or_insert(0.0) += 0.5;
    }
    // sub-linear term frequency, then L2 norm
    let mut norm = 0.0f32;
    for v in counts.values_mut() {
        *v = 1.0 + v.ln();
        norm += *v * *v;
    }
    let norm = norm.sqrt().max(1e-6);
    for v in counts.values_mut() {
        *v /= norm;
    }
    counts
}

/// The structure of the clip, not its words: three tokens for length, pace
/// and speaker count. Kept apart from the words so that one learned example
/// cannot make its category win every clip of the same shape.
pub fn shape_tokens(input: &ClassifyInput) -> Vec<u32> {
    let minutes = input.duration_ms as f32 / 60_000.0;
    let dur = if minutes < 1.0 {
        "dur_under1"
    } else if minutes < 5.0 {
        "dur_1to5"
    } else if minutes < 20.0 {
        "dur_5to20"
    } else {
        "dur_over20"
    };
    let wpm = if minutes > 0.05 {
        input.word_count as f32 / minutes
    } else {
        0.0
    };
    let pace = if wpm < 40.0 {
        "pace_sparse"
    } else if wpm < 120.0 {
        "pace_normal"
    } else {
        "pace_dense"
    };
    let spk = match input.speakers {
        0 => "spk_unknown",
        1 => "spk_one",
        2 => "spk_two",
        _ => "spk_many",
    };
    [dur, pace, spk]
        .iter()
        .map(|s| hash(&format!("__{s}__")))
        .collect()
}

fn dot(a: &HashMap<u32, f32>, b: &HashMap<u32, f32>) -> f32 {
    let (small, big) = if a.len() < b.len() { (a, b) } else { (b, a) };
    small
        .iter()
        .map(|(k, v)| v * big.get(k).copied().unwrap_or(0.0))
        .sum()
}

fn norm(a: &HashMap<u32, f32>) -> f32 {
    a.values().map(|v| v * v).sum::<f32>().sqrt().max(1e-6)
}

impl BowClassifier {
    /// Load `learned/categories.json`, seeding any category that has no
    /// centroid yet from its description.
    pub fn open(learned_dir: &Path, categories: &[Category]) -> Result<Self> {
        std::fs::create_dir_all(learned_dir)?;
        let path = learned_dir.join("categories.json");
        let mut learned: Learned = if path.exists() {
            serde_json::from_str(&std::fs::read_to_string(&path)?).unwrap_or_default()
        } else {
            Learned::default()
        };
        learned.version = 1;
        for c in categories {
            learned.categories.entry(c.name.clone()).or_insert_with(|| {
                let seed = ClassifyInput {
                    text: &format!("{} {}", c.name, c.description),
                    duration_ms: 0,
                    word_count: 0,
                    speakers: 0,
                };
                let mut f = featurize(&seed);
                for v in f.values_mut() {
                    *v *= SEED_WEIGHT;
                }
                Centroid {
                    weights: f,
                    shape: HashMap::new(),
                    examples: 0,
                }
            });
        }
        Ok(BowClassifier { path, learned })
    }

    pub fn examples(&self) -> BTreeMap<String, u32> {
        self.learned
            .categories
            .iter()
            .map(|(k, v)| (k.clone(), v.examples))
            .collect()
    }
}

impl Classifier for BowClassifier {
    fn id(&self) -> &str {
        "bow-centroid-v1"
    }

    fn classify(&self, input: &ClassifyInput) -> Result<Vec<Scored>> {
        let f = featurize(input);
        let shape = shape_tokens(input);
        let mut scored: Vec<Scored> = self
            .learned
            .categories
            .iter()
            .map(|(name, c)| {
                let words = dot(&f, &c.weights) / norm(&c.weights);
                // fraction of this clip's shape seen in the category's examples
                let seen: f32 = if c.examples > 0 {
                    shape
                        .iter()
                        .map(|k| c.shape.get(k).copied().unwrap_or(0.0) / c.examples as f32)
                        .sum::<f32>()
                        / shape.len().max(1) as f32
                } else {
                    0.0
                };
                Scored {
                    category: name.clone(),
                    score: words + SHAPE_BONUS * seen,
                }
            })
            .collect();
        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // softmax-ish confidence so the UI can show "not sure"
        if let Some(max) = scored.first().map(|s| s.score) {
            let exps: Vec<f32> = scored
                .iter()
                .map(|s| ((s.score - max) * 12.0).exp())
                .collect();
            let sum: f32 = exps.iter().sum();
            for (s, e) in scored.iter_mut().zip(exps) {
                s.score = e / sum;
            }
        }
        Ok(scored)
    }

    fn learn(&mut self, input: &ClassifyInput, category: &str) -> Result<()> {
        let f = featurize(input);
        let c = self
            .learned
            .categories
            .entry(category.to_string())
            .or_default();
        for (k, v) in f {
            *c.weights.entry(k).or_insert(0.0) += v * EXAMPLE_WEIGHT;
        }
        for k in shape_tokens(input) {
            *c.shape.entry(k).or_insert(0.0) += 1.0;
        }
        c.examples += 1;
        Ok(())
    }

    /// Take back an example that was learned under the wrong category.
    fn unlearn(&mut self, input: &ClassifyInput, category: &str) -> Result<()> {
        let Some(c) = self.learned.categories.get_mut(category) else {
            return Ok(());
        };
        if c.examples == 0 {
            return Ok(());
        }
        for (k, v) in featurize(input) {
            if let Some(w) = c.weights.get_mut(&k) {
                *w = (*w - v * EXAMPLE_WEIGHT).max(0.0);
            }
        }
        for k in shape_tokens(input) {
            if let Some(w) = c.shape.get_mut(&k) {
                *w = (*w - 1.0).max(0.0);
            }
        }
        c.examples -= 1;
        Ok(())
    }

    fn save(&self) -> Result<()> {
        let text = serde_json::to_string(&self.learned)?;
        lake_core::library::write_atomic(&self.path, text.as_bytes())
            .context("save learned categories")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lake_core::config::default_categories;

    fn input(text: &str, minutes: f32, speakers: usize) -> ClassifyInput<'_> {
        ClassifyInput {
            text,
            duration_ms: (minutes * 60_000.0) as u64,
            word_count: text.split_whitespace().count(),
            speakers,
        }
    }

    #[test]
    fn seeds_rank_sensibly_and_learn() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = BowClassifier::open(dir.path(), &default_categories()).unwrap();
        let meeting = "ok let's go through the agenda, status on the rev A3 boards, decisions and next steps for the project deadline";
        let top = c.classify(&input(meeting, 14.0, 3)).unwrap();
        assert_eq!(
            top[0].category,
            "Meeting",
            "{:?}",
            top.iter()
                .take(3)
                .map(|s| (&s.category, s.score))
                .collect::<Vec<_>>()
        );
        let memo = "remember to buy milk and call the dentist tomorrow, also the parcel";
        let before = c.classify(&input(memo, 0.3, 1)).unwrap();
        c.learn(&input(memo, 0.3, 1), "Note to self").unwrap();
        let after = c
            .classify(&input("remember the parcel and the dentist", 0.3, 1))
            .unwrap();
        assert_eq!(
            after[0].category, "Note to self",
            "before {:?} after {:?}",
            before[0], after[0]
        );
        c.save().unwrap();
        let again = BowClassifier::open(dir.path(), &default_categories()).unwrap();
        assert_eq!(again.examples()["Note to self"], 1);
    }

    #[test]
    fn one_correction_does_not_claim_every_clip_of_that_shape() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = BowClassifier::open(dir.path(), &default_categories()).unwrap();
        let chat = "it's been ages, how was the trip, the food was wonderful, there was this little place by the harbour, the roses finally bloomed";
        c.learn(&input(chat, 0.45, 1), "Conversation").unwrap();
        let errands = "things to do before the weekend. pick up the dry cleaning, groceries: eggs, oat milk, lemons, book the dentist, return the library books, they're due on Monday";
        let top = c.classify(&input(errands, 0.2, 1)).unwrap();
        assert_eq!(
            top[0].category,
            "Task",
            "{:?}",
            top.iter()
                .take(3)
                .map(|s| (&s.category, s.score))
                .collect::<Vec<_>>()
        );
        // and taking the example back restores the seed
        c.unlearn(&input(chat, 0.45, 1), "Conversation").unwrap();
        assert_eq!(c.examples()["Conversation"], 0);
    }
}
