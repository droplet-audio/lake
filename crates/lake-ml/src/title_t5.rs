//! Titles from a fine-tuned flan-t5: an encoder-decoder of a few hundred
//! million parameters, run on the CPU by candle from a GGUF file.
//!
//! Lake has no download for such a model. It is a folder somebody put in the
//! library's `models` directory and named in `[models] titler`:
//!
//! - `model.gguf`: the weights, quantized or not;
//! - `config.json` and `tokenizer.json`: as transformers saved them.
//!
//! - `input.json`, if the model was not taught on plain tidied words: how it
//!   reads a clip, which marks it may never write, and whether it is kept
//!   from writing a word twice (`title::Reading`).
//!
//! The model reads its prefix ("Title this transcript: " unless `input.json`
//! names another) and the passage, 400 tokens at most, and writes at most 20
//! tokens: the best of four candidates grown side by side (beam search).
//! These are the settings it was trained and graded with; `title.rs` makes
//! the passage as the model's `Reading` says, and takes its title as written.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

use anyhow::{anyhow, bail, Context, Result};
use candle_core::{Device, Tensor, D};
use t5_quantized as t5;
use tokenizers::{Tokenizer, TruncationParams};

use crate::title::{Reading, TitleModel};

const MODEL_FILE: &str = "model.gguf";
const CONFIG_FILE: &str = "config.json";
const TOKENIZER_FILE: &str = "tokenizer.json";

const MAX_INPUT_TOKENS: usize = 400;
const MAX_NEW_TOKENS: usize = 20;
const BEAMS: usize = 4;

/// A flan-t5 title model in a folder.
pub struct T5Titler {
    id: String,
    reading: Reading,
    tokenizer: Tokenizer,
    /// candle's T5 wants `&mut self`; one title is written at a time.
    model: Mutex<t5::T5ForConditionalGeneration>,
    start: u32,
    eos: u32,
    /// `reading.banned` as the tokens the model would write them with.
    banned: Vec<Vec<u32>>,
    /// `reading.no_repeat`: the words a title holds are closed to it.
    repeats: Option<Repeats>,
}

impl T5Titler {
    /// Whether `dir` holds the three files of a flan-t5 title model.
    pub fn is_folder(dir: &Path) -> bool {
        [MODEL_FILE, CONFIG_FILE, TOKENIZER_FILE]
            .iter()
            .all(|f| dir.join(f).is_file())
    }

    pub fn open(id: &str, dir: &Path) -> Result<T5Titler> {
        let at = |f: &str| dir.join(f);
        let reading = Reading::of_folder(dir)?;
        let vb = t5::VarBuilder::from_gguf(at(MODEL_FILE), &Device::Cpu)
            .with_context(|| at(MODEL_FILE).display().to_string())?;
        let config = std::fs::read_to_string(at(CONFIG_FILE))
            .with_context(|| at(CONFIG_FILE).display().to_string())?;
        let mut config: serde_json::Value =
            serde_json::from_str(&config).with_context(|| at(CONFIG_FILE).display().to_string())?;
        // flan-t5 has an output layer of its own and does not scale what goes
        // into it. candle reads both from `tie_word_embeddings`, which
        // transformers 5 saves as true for every T5, so the weights and the
        // newer flag decide. A T5 of the first kind is not run: candle
        // scales its output the wrong way.
        let scales = match config.get("scale_decoder_outputs") {
            Some(scales) => scales.as_bool(),
            None => config
                .get("tie_word_embeddings")
                .map_or(Some(true), |t| t.as_bool()),
        };
        if scales != Some(false) || !vb.contains_key("lm_head.weight") {
            bail!("{}: not a flan-t5", dir.display());
        }
        config["tie_word_embeddings"] = false.into();
        let mut config: t5::Config = serde_json::from_value(config)
            .with_context(|| at(CONFIG_FILE).display().to_string())?;
        // the decoder keeps its work between steps and reads only each
        // candidate's newest token
        config.use_cache = true;
        let model = t5::T5ForConditionalGeneration::load(vb, &config)
            .with_context(|| at(MODEL_FILE).display().to_string())?;

        let mut tokenizer = Tokenizer::from_file(at(TOKENIZER_FILE))
            .map_err(|e| anyhow!("{}: {e}", at(TOKENIZER_FILE).display()))?;
        // a fine-tune leaves the length of its titles in the saved file
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: MAX_INPUT_TOKENS,
                ..Default::default()
            }))
            .map_err(|e| anyhow!("{}: {e}", at(TOKENIZER_FILE).display()))?;
        tokenizer.with_padding(None);
        let mut banned = vec![];
        for mark in &reading.banned {
            let tokens = tokenizer
                .encode(mark.as_str(), false)
                .map_err(|e| anyhow!("{}: {e}", at(TOKENIZER_FILE).display()))?;
            if tokens.get_ids().is_empty() {
                bail!("{}: nothing to ban in {mark:?}", dir.display());
            }
            banned.push(tokens.get_ids().to_vec());
        }
        let repeats = reading.no_repeat.then(|| {
            let marks: HashSet<u32> = tokenizer
                .get_added_tokens_decoder()
                .into_iter()
                .filter(|(_, token)| token.special)
                .map(|(id, _)| id)
                .collect();
            let vocab = tokenizer.get_vocab(true);
            Repeats::new(vocab.into_iter().filter(|(_, id)| !marks.contains(id)))
        });
        Ok(T5Titler {
            id: id.to_string(),
            reading,
            tokenizer,
            model: Mutex::new(model),
            start: config.decoder_start_token_id.unwrap_or(config.pad_token_id) as u32,
            eos: config.eos_token_id as u32,
            banned,
            repeats,
        })
    }
}

impl TitleModel for T5Titler {
    fn id(&self) -> &str {
        &self.id
    }

    fn reading(&self) -> Reading {
        self.reading.clone()
    }

    fn title(&self, passage: &str) -> Result<String> {
        let input = self
            .tokenizer
            .encode(format!("{}{passage}", self.reading.prefix), true)
            .map_err(|e| anyhow!("{}: {e}", self.id))?;
        let mut model = self
            .model
            .lock()
            .map_err(|_| anyhow!("{}: a title failed earlier", self.id))?;
        let device = Device::Cpu;
        let read = model.encode(&Tensor::new(input.get_ids(), &device)?.unsqueeze(0)?)?;
        model.clear_kv_cache();
        let search = Search {
            start: self.start,
            eos: self.eos,
            beams: BEAMS,
            max_new: MAX_NEW_TOKENS,
            banned: &self.banned,
            repeats: self.repeats.as_ref(),
        };
        let tokens = beam_search(&search, |grown| {
            let (from, newest): (Vec<u32>, Vec<u32>) = grown
                .iter()
                .map(|&(from, token)| (from as u32, token))
                .unzip();
            let n = newest.len();
            model.reorder_kv_cache(&from)?;
            let logits = model.decode(&Tensor::from_vec(newest, (n, 1), &device)?, &read)?;
            Ok(candle_nn::ops::log_softmax(&logits, D::Minus1)?.to_vec2()?)
        });
        model.clear_kv_cache();
        let tokens = tokens?;
        let title = self
            .tokenizer
            .decode(&tokens, true)
            .map_err(|e| anyhow!("{}: {e}", self.id))?;
        Ok(title.trim().trim_matches('"').trim().to_string())
    }
}

/// What a beam search is run with.
struct Search<'a> {
    start: u32,
    eos: u32,
    beams: usize,
    max_new: usize,
    /// Token sequences no candidate may hold: a candidate that ends with all
    /// but the last token of one is not grown with that last token.
    banned: &'a [Vec<u32>],
    /// A candidate is not grown with a token that would write a word it
    /// already holds.
    repeats: Option<&'a Repeats>,
}

/// Words a title may hold more than once.
const GLUE: &[&str] = &[
    "a", "an", "the", "of", "to", "in", "on", "for", "and", "with", "about", "at", "from", "by",
    "vs", "or", "is", "as", "it's", "its", "into", "over", "after", "before", "than", "how",
    "what", "why", "when", "who", "where", "not", "no", "my", "your", "our", "his", "her", "their",
];

/// The mark sentencepiece puts on a piece that starts a word.
const WORD_START: char = '\u{2581}';

/// Keeps a title from holding a word twice ("Reading slump + reading
/// slump"), which small models write often. It looks only at the title being
/// written, never at the clip.
///
/// Words are compared in lower case, without punctuation at their ends,
/// without "'s" and without a plural "s" (`plain`), and the words in `GLUE`
/// and pieces without a letter or digit ("+") are always free. A candidate
/// may not start a word with a piece that alone is a word it holds, and may
/// not carry the word it is writing on to within two letters of one. This is
/// `NoRepeatWord` of `ml-training` (`tinysummary-routes/scripts/norepeat.py`),
/// which wrote the summaries the rule was measured on.
struct Repeats {
    /// Each piece: whether it starts a word, and its letters.
    pieces: HashMap<u32, (bool, String)>,
    /// A word as `plain` writes it: the word-start pieces that alone are it.
    whole: HashMap<String, Vec<u32>>,
    /// Letters in lower case: the pieces that go on a word with them.
    tails: HashMap<String, Vec<u32>>,
}

/// A word as the repeat rule compares it.
fn plain(word: &str) -> String {
    let lower = word.to_lowercase();
    let mut word = lower.trim_matches(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()));
    word = word.strip_suffix("'s").unwrap_or(word);
    if word.chars().count() > 3 && word.ends_with('s') && !word.ends_with("ss") {
        word = &word[..word.len() - 1];
    }
    word.to_string()
}

impl Repeats {
    /// From the model's pieces and their tokens, its marks left out.
    fn new(vocab: impl IntoIterator<Item = (String, u32)>) -> Repeats {
        let mut repeats = Repeats {
            pieces: HashMap::new(),
            whole: HashMap::new(),
            tails: HashMap::new(),
        };
        for (piece, token) in vocab {
            let starts = piece.starts_with(WORD_START);
            let letters = piece.strip_prefix(WORD_START).unwrap_or(&piece).to_string();
            if starts {
                let word = plain(&letters);
                if !word.is_empty() && !GLUE.contains(&word.as_str()) {
                    repeats.whole.entry(word).or_default().push(token);
                }
            } else if !letters.is_empty() {
                let tail = letters.to_lowercase();
                repeats.tails.entry(tail).or_default().push(token);
            }
            repeats.pieces.insert(token, (starts, letters));
        }
        repeats
    }

    /// The tokens a candidate that holds `tokens` may not be grown with.
    fn closed(&self, tokens: &[u32]) -> BTreeSet<u32> {
        // the words the candidate has finished, and the one it is writing
        let mut finished: Vec<String> = vec![];
        let mut writing: Option<String> = None;
        for token in tokens {
            let Some((starts, letters)) = self.pieces.get(token) else {
                continue;
            };
            if *starts {
                finished.extend(writing.take());
                writing = Some(letters.clone());
            } else if let Some(word) = writing.as_mut() {
                word.push_str(letters);
            }
        }
        let counts = |word: &String| !word.is_empty() && !GLUE.contains(&word.as_str());
        let held: HashSet<String> = finished.iter().map(|w| plain(w)).filter(counts).collect();
        let mut closed = BTreeSet::new();
        // no word starts with a piece that is a held word, or the word being
        // written as far as it has come
        let so_far = writing.as_deref().map(plain).filter(counts);
        for word in held.iter().chain(&so_far) {
            closed.extend(self.whole.get(word).into_iter().flatten());
        }
        // the word being written is not carried on into a held one: closed
        // once it would come within two letters of it, so that the model
        // turns off early and does not end on a stump
        let Some(writing) = writing else {
            return closed;
        };
        let so_far: Vec<char> = writing.to_lowercase().chars().collect();
        for word in &held {
            let near = word.chars().count().saturating_sub(2);
            for end in ["", "s", "'s"] {
                let full: Vec<char> = word.chars().chain(end.chars()).collect();
                if !full.starts_with(&so_far) {
                    continue;
                }
                for upto in (so_far.len() + 1).max(4).max(near)..=full.len() {
                    let tail: String = full[so_far.len()..upto].iter().collect();
                    closed.extend(self.tails.get(&tail).into_iter().flatten());
                }
            }
        }
        closed
    }
}

/// The best of `beams` candidates grown side by side, without `start` and
/// the end token.
///
/// `step` gets the live candidates, and gives for each the log-probability
/// of every next token. It is not handed what a candidate holds so far, only
/// its newest token and which candidate of the step before it grew out of
/// (its place in that step's list; the first step has `start` alone, grown
/// out of 0), so a model can keep its work on the earlier tokens.
/// A candidate's score is the sum of its tokens' log-probabilities over
/// their number. This is the beam search of transformers' `generate`
/// (`num_beams`, `length_penalty` 1, `early_stopping` false), which wrote
/// the titles the model was graded on, and `banned` is its `bad_words_ids`.
/// `repeats` closes tokens the same way, by what each candidate holds.
fn beam_search(
    search: &Search,
    mut step: impl FnMut(&[(usize, u32)]) -> Result<Vec<Vec<f32>>>,
) -> Result<Vec<u32>> {
    let &Search {
        start,
        eos,
        beams,
        max_new,
        banned,
        repeats,
    } = search;
    let by_score = |a: &(Vec<u32>, f32), b: &(Vec<u32>, f32)| b.1.total_cmp(&a.1);
    let mut live: Vec<(Vec<u32>, f32)> = vec![(vec![start], 0.0)];
    let mut grown_from: Vec<(usize, u32)> = vec![(0, start)];
    let mut done: Vec<(Vec<u32>, f32)> = vec![];
    for _ in 0..max_new {
        let len = live[0].0.len();
        let mut next: Vec<(usize, u32, f32)> = vec![];
        for (i, mut log_probs) in step(&grown_from)?.into_iter().enumerate() {
            for mark in banned {
                if let Some((&last, before)) = mark.split_last() {
                    if live[i].0.ends_with(before) && (last as usize) < log_probs.len() {
                        log_probs[last as usize] = f32::NEG_INFINITY;
                    }
                }
            }
            if let Some(repeats) = repeats {
                for token in repeats.closed(&live[i].0) {
                    if (token as usize) < log_probs.len() {
                        log_probs[token as usize] = f32::NEG_INFINITY;
                    }
                }
            }
            let mut order: Vec<usize> = (0..log_probs.len()).collect();
            order.sort_by(|a, b| log_probs[*b].total_cmp(&log_probs[*a]));
            for &token in order.iter().take(2 * beams) {
                if log_probs[token] == f32::NEG_INFINITY {
                    continue;
                }
                next.push((i, token as u32, live[i].1 + log_probs[token]));
            }
        }
        next.sort_by(|a, b| b.2.total_cmp(&a.2));
        // of the best 2 x beams continuations, one that ends is a finished
        // candidate only among the first `beams`; the others live on
        let mut grown = vec![];
        grown_from.clear();
        for (rank, (i, token, score)) in next.into_iter().take(2 * beams).enumerate() {
            if token == eos {
                if rank < beams {
                    done.push((live[i].0.clone(), score / len as f32));
                }
            } else if grown.len() < beams {
                let mut tokens = live[i].0.clone();
                tokens.push(token);
                grown.push((tokens, score));
                grown_from.push((i, token));
            }
        }
        live = grown;
        // enough finished, and no live candidate can still beat the worst
        if done.len() >= beams {
            done.sort_by(by_score);
            done.truncate(beams);
            let best_live = live
                .iter()
                .map(|(_, score)| score / (len + 1) as f32)
                .fold(f32::MIN, f32::max);
            if best_live <= done[beams - 1].1 {
                live.clear();
            }
        }
        if live.is_empty() {
            break;
        }
    }
    // out of tokens: what is still live counts as finished
    for (tokens, score) in live {
        let len = tokens.len() as f32;
        done.push((tokens, score / len));
    }
    done.sort_by(by_score);
    let best = done.into_iter().next().map(|(tokens, _)| tokens);
    Ok(best.map(|tokens| tokens[1..].to_vec()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use t5_quantized::relative_position_bucket;

    use super::*;

    fn search(start: u32, eos: u32, beams: usize, max_new: usize) -> Search<'static> {
        Search {
            start,
            eos,
            beams,
            max_new,
            banned: &[],
            repeats: None,
        }
    }

    /// T5's position buckets (32 of them, distances to 128) as the Python
    /// reference computes them. candle 0.11.1's quantized T5 gave the decoder
    /// the encoder's two-way buckets and let far distances run past the last
    /// bucket; `vendor/t5-quantized` is that file corrected.
    #[test]
    fn position_buckets_follow_the_reference() {
        let encoder = |query, key| relative_position_bucket(query, key, true, 32, 128);
        let decoder = |query, key| relative_position_bucket(query, key, false, 32, 128);
        // the encoder sees both ways: 16 buckets back, 16 ahead
        assert_eq!(encoder(5, 5), 0);
        assert_eq!(encoder(7, 0), 7);
        assert_eq!(encoder(0, 7), 23);
        assert_eq!(encoder(20, 0), 10);
        assert_eq!(encoder(0, 20), 26);
        assert_eq!(encoder(127, 0), 15);
        // further than 128 tokens back stays in the last bucket of its side
        assert_eq!(encoder(300, 0), 15);
        assert_eq!(encoder(0, 300), 31);
        // the decoder only looks back, with all 32 buckets for it
        assert_eq!(decoder(8, 0), 8);
        assert_eq!(decoder(15, 0), 15);
        assert_eq!(decoder(19, 0), 17);
        assert_eq!(decoder(40, 0), 23);
        assert_eq!(decoder(0, 19), 0);
        assert_eq!(decoder(300, 0), 31);
    }

    /// A model of three tokens whose likeliest first token leads nowhere:
    /// after 1 every next token is unlikely, after 2 the end is certain.
    #[test]
    fn beam_search_keeps_the_candidate_that_ends_better() {
        const END: u32 = 0;
        let step = |grown: &[(usize, u32)]| {
            Ok(grown
                .iter()
                .map(|(_, newest)| match newest {
                    9 => vec![f32::MIN, 0.6_f32.ln(), 0.4_f32.ln()],
                    1 => vec![0.34_f32.ln(), 0.33_f32.ln(), 0.33_f32.ln()],
                    _ => vec![1.0_f32.ln(), f32::MIN, f32::MIN],
                })
                .collect())
        };
        // one candidate follows the likeliest token each time
        assert_eq!(beam_search(&search(9, END, 1, 5), step).unwrap(), vec![1]);
        // two keep "2" alive, and "2, end" is likelier than "1, end"
        assert_eq!(beam_search(&search(9, END, 2, 5), step).unwrap(), vec![2]);
    }

    /// The same model as above, with marks it may not write.
    #[test]
    fn beam_search_never_writes_a_banned_mark() {
        const END: u32 = 0;
        let step = |grown: &[(usize, u32)]| {
            Ok(grown
                .iter()
                .map(|(_, newest)| match newest {
                    9 => vec![f32::MIN, 0.6_f32.ln(), 0.4_f32.ln()],
                    1 => vec![0.34_f32.ln(), 0.33_f32.ln(), 0.33_f32.ln()],
                    _ => vec![1.0_f32.ln(), f32::MIN, f32::MIN],
                })
                .collect())
        };
        let with = |banned: &[Vec<u32>]| {
            let search = Search {
                banned,
                ..search(9, END, 2, 5)
            };
            beam_search(&search, step).unwrap()
        };
        // without a ban the title is "2"
        assert_eq!(with(&[]), vec![2]);
        // a mark of one token is never written
        assert_eq!(with(&[vec![2]]), vec![1]);
        // a mark of two tokens bars the second only after the first: "1, 1"
        // may not be written, so after 1 the title ends or goes on with 2
        assert_eq!(with(&[vec![2], vec![1, 1]]), vec![1]);
        assert_eq!(with(&[vec![1, 1]]), vec![2]);
        // a token past the model's vocabulary bans nothing
        assert_eq!(with(&[vec![7]]), vec![2]);
    }

    /// A vocabulary of sentencepiece's kind: a piece that starts a word
    /// carries the mark, the others go on a word.
    fn pieces() -> Repeats {
        let pieces = [
            "<pad>",
            "</s>",
            "<unk>",
            "\u{2581}Reading",
            "\u{2581}reading",
            "\u{2581}slump",
            "\u{2581}+",
            "\u{2581}the",
            "\u{2581}Rent",
            "ing",
            "\u{2581}renting",
            "\u{2581}slumps",
            "\u{2581}rent",
            "al",
            "s",
            "\u{2581}Robbie",
            "'s",
            "\u{2581}read",
            "er",
            "\u{2581}Robbie's",
        ];
        let vocab = pieces.iter().enumerate().skip(2);
        Repeats::new(vocab.map(|(token, piece)| (piece.to_string(), token as u32)))
    }

    /// What `NoRepeatWord` in `ml-training` closes for the same pieces and
    /// candidates; token 0 is where a title starts.
    #[test]
    fn a_word_the_title_holds_is_closed_to_it() {
        let repeats = pieces();
        let closed = |tokens: &[u32]| repeats.closed(tokens).into_iter().collect::<Vec<u32>>();
        assert_eq!(closed(&[0]), Vec::<u32>::new());
        // glue words and "+" are free
        assert_eq!(closed(&[0, 7]), Vec::<u32>::new());
        // "Reading slump": neither word again, in either case or number
        assert_eq!(closed(&[0, 3, 5]), vec![3, 4, 5, 11]);
        assert_eq!(closed(&[0, 3, 5, 6]), vec![3, 4, 5, 11]);
        // "renting + Rent": not on to "renting", though "Rent" "al" is open
        assert_eq!(closed(&[0, 10, 6, 8]), vec![8, 9, 10, 12]);
        // a word written from two pieces is held as the whole word
        assert_eq!(closed(&[0, 8, 9, 6]), vec![10]);
        // "Reading read": not "read" "ing", though "read" "er" is open
        assert_eq!(closed(&[0, 17]), vec![17]);
        assert_eq!(closed(&[0, 3, 17]), vec![3, 4, 9, 17]);
        // "Robbie's + Robbie": the name is held, with and without "'s"
        assert_eq!(closed(&[0, 15, 6]), vec![15, 19]);
        assert_eq!(closed(&[0, 19, 6, 15]), vec![14, 15, 16, 19]);
    }

    /// A model that would write "slump" for ever, and "Reading" where it
    /// may not.
    #[test]
    fn beam_search_never_writes_a_word_twice() {
        const END: u32 = 1;
        let step = |grown: &[(usize, u32)]| {
            let mut next = vec![f32::MIN; 20];
            (next[5], next[3], next[END as usize]) = (0.5_f32.ln(), 0.3_f32.ln(), 0.2_f32.ln());
            Ok(vec![next; grown.len()])
        };
        let free = search(0, END, 1, 4);
        assert_eq!(beam_search(&free, step).unwrap(), vec![5, 5, 5, 5]);
        let repeats = pieces();
        let kept = Search {
            repeats: Some(&repeats),
            ..search(0, END, 1, 4)
        };
        // "slump", then "Reading", then nothing is left but the end
        assert_eq!(beam_search(&kept, step).unwrap(), vec![5, 3]);
    }

    #[test]
    fn beam_search_stops_at_the_token_limit() {
        let never_ends = |grown: &[(usize, u32)]| Ok(vec![vec![f32::MIN, 0.0]; grown.len()]);
        assert_eq!(
            beam_search(&search(9, 0, 4, 3), never_ends).unwrap(),
            vec![1, 1, 1]
        );
    }

    /// A model that keeps each candidate's tokens itself, as the decoder
    /// keeps its work on them, and is told only the newest token and the
    /// candidate it grew out of. Its next token depends on all it holds:
    /// after an even sum the likelier token is 1, after an odd sum 2, and it
    /// ends after four tokens. Kept rows that follow the wrong candidate
    /// give another title.
    #[test]
    fn beam_search_names_the_candidate_each_one_grew_out_of() {
        const END: u32 = 0;
        let model = |tokens: &[u32]| {
            let (likely, other) = (0.6_f32.ln(), 0.4_f32.ln());
            match (tokens.len(), tokens.iter().sum::<u32>() % 2) {
                (5, _) => vec![0.0, f32::MIN, f32::MIN],
                (_, 0) => vec![f32::MIN, likely, other],
                _ => vec![f32::MIN, other, likely],
            }
        };
        let mut kept: Vec<Vec<u32>> = vec![];
        let with_kept_rows = |grown: &[(usize, u32)]| {
            kept = grown
                .iter()
                .map(|&(from, newest)| {
                    let mut tokens = kept.get(from).cloned().unwrap_or_default();
                    tokens.push(newest);
                    tokens
                })
                .collect();
            Ok(kept.iter().map(|tokens| model(tokens)).collect())
        };
        // 8, then 1 (even sum), 2 (odd), 2 (odd), 2 (odd): the likelier each time
        assert_eq!(
            beam_search(&search(8, END, 3, 6), with_kept_rows).unwrap(),
            vec![1, 2, 2, 2]
        );
    }

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny-t5")
    }

    /// The fixture is a T5 of two layers with random weights and a
    /// vocabulary of 60 words, saved the way a fine-tuned flan-t5 is (see its
    /// README). `expected.json` holds what PyTorch writes for six passages of
    /// 12 to 500 words with the same settings; Lake must write the same.
    /// It does not when a position bucket is off, when the tokenizer keeps
    /// the 32 tokens it was saved with, or when the search differs.
    #[test]
    fn writes_what_pytorch_writes() {
        let dir = fixture();
        assert!(T5Titler::is_folder(&dir));
        let model = T5Titler::open("tiny-t5", &dir).unwrap();
        let expected = std::fs::read_to_string(dir.join("expected.json")).unwrap();
        let expected: Vec<serde_json::Value> = serde_json::from_str(&expected).unwrap();
        assert_eq!(expected.len(), 6);
        for case in expected {
            let passage = case["passage"].as_str().unwrap();
            assert_eq!(
                model.title(passage).unwrap(),
                case["title"].as_str().unwrap(),
                "{} input tokens",
                case["input_tokens"]
            );
        }
    }

    /// The fixture would end its last title with "outside". Its folder may
    /// name that a mark the model never writes.
    #[test]
    fn a_banned_mark_stays_out_of_the_title() {
        let dir = tempfile::tempdir().unwrap();
        for f in [MODEL_FILE, CONFIG_FILE, TOKENIZER_FILE] {
            std::fs::copy(fixture().join(f), dir.path().join(f)).unwrap();
        }
        let expected = std::fs::read_to_string(fixture().join("expected.json")).unwrap();
        let expected: Vec<serde_json::Value> = serde_json::from_str(&expected).unwrap();
        let case = expected.last().unwrap();
        let passage = case["passage"].as_str().unwrap();
        assert!(case["title"].as_str().unwrap().contains("outside"));
        let reading = dir.path().join(crate::title::READING_FILE);

        std::fs::write(&reading, r#"{"banned": ["outside"]}"#).unwrap();
        let model = T5Titler::open("x", dir.path()).unwrap();
        let title = model.title(passage).unwrap();
        assert!(!title.is_empty() && !title.contains("outside"), "{title}");

        // a mark the tokenizer makes nothing of cannot be kept out
        std::fs::write(&reading, r#"{"banned": [""]}"#).unwrap();
        let error = T5Titler::open("x", dir.path()).err().unwrap();
        assert!(error.to_string().contains("nothing to ban"), "{error}");
    }

    /// The fixture's titles are one word over and over. With `no_repeat` in
    /// its folder Lake must write what PyTorch writes under `NoRepeatWord`
    /// (`expected-no-repeat.json`, see the fixture's README). The rule tells
    /// words by sentencepiece's word-start mark, which the fixture's
    /// tokenizer does not use, so its words get the mark here; the tokens and
    /// the model stay the same.
    #[test]
    fn a_model_kept_from_repeating_writes_what_pytorch_writes() {
        let dir = tempfile::tempdir().unwrap();
        for f in [MODEL_FILE, CONFIG_FILE] {
            std::fs::copy(fixture().join(f), dir.path().join(f)).unwrap();
        }
        let tokenizer = std::fs::read_to_string(fixture().join(TOKENIZER_FILE)).unwrap();
        let mut tokenizer: serde_json::Value = serde_json::from_str(&tokenizer).unwrap();
        let words = tokenizer["model"]["vocab"].as_object().unwrap().clone();
        let marked = words
            .into_iter()
            .map(|(word, token)| match word.starts_with('<') {
                true => (word, token),
                false => (format!("{WORD_START}{word}"), token),
            });
        tokenizer["model"]["vocab"] = serde_json::Value::Object(marked.collect());
        let metaspace = serde_json::json!({"type": "Metaspace", "replacement": WORD_START,
            "prepend_scheme": "always", "split": true});
        tokenizer["pre_tokenizer"] = metaspace.clone();
        tokenizer["decoder"] = metaspace;
        std::fs::write(dir.path().join(TOKENIZER_FILE), tokenizer.to_string()).unwrap();
        let read = |file: &str| -> Vec<serde_json::Value> {
            serde_json::from_str(&std::fs::read_to_string(fixture().join(file)).unwrap()).unwrap()
        };
        let (free, kept) = (read("expected.json"), read("expected-no-repeat.json"));
        assert_eq!(kept.len(), 6);

        // the marks alone change nothing
        let model = T5Titler::open("x", dir.path()).unwrap();
        for case in &free {
            let passage = case["passage"].as_str().unwrap();
            assert_eq!(
                model.title(passage).unwrap(),
                case["title"].as_str().unwrap()
            );
        }
        let reading = dir.path().join(crate::title::READING_FILE);
        std::fs::write(reading, r#"{"no_repeat": true}"#).unwrap();
        let model = T5Titler::open("x", dir.path()).unwrap();
        let mut changed = 0;
        for (case, free) in kept.iter().zip(&free) {
            let passage = case["passage"].as_str().unwrap();
            assert_eq!(
                model.title(passage).unwrap(),
                case["title"].as_str().unwrap()
            );
            changed += usize::from(case["title"] != free["title"]);
        }
        assert!(changed >= 4, "the rule changed {changed} of 6 titles");
    }

    #[test]
    fn a_t5_that_scales_its_output_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for f in [MODEL_FILE, TOKENIZER_FILE] {
            std::fs::copy(fixture().join(f), dir.path().join(f)).unwrap();
        }
        let config = std::fs::read_to_string(fixture().join(CONFIG_FILE)).unwrap();
        let scaled = config.replace(
            "\"scale_decoder_outputs\": false",
            "\"scale_decoder_outputs\": true",
        );
        assert_ne!(scaled, config);
        std::fs::write(dir.path().join(CONFIG_FILE), scaled).unwrap();
        let error = T5Titler::open("x", dir.path()).err().unwrap();
        assert!(error.to_string().ends_with("not a flan-t5"), "{error}");
    }

    #[test]
    fn a_folder_without_the_files_is_not_a_model() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!T5Titler::is_folder(dir.path()));
        std::fs::copy(fixture().join(CONFIG_FILE), dir.path().join(CONFIG_FILE)).unwrap();
        assert!(!T5Titler::is_folder(dir.path()));
        assert!(T5Titler::open("x", dir.path()).is_err());
    }
}
