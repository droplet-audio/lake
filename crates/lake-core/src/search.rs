//! Search that answers with a moment: the sentence, who said it and when in
//! the recording, not only the memory it is in.
//!
//! Each transcript is cut into overlapping passages (`PASSAGE_WORDS` long, a
//! new one every `PASSAGE_STRIDE`), kept in `lake.sqlite` with the time of
//! every word. A memory's title is one more passage. A query is ranked by how
//! many of its words a passage holds, rare words counting more. A word the
//! library has never heard (a slip of the finger, or a name the recogniser
//! spelled its own way) stands for the words one or two letters away from it,
//! or failing that is looked up by its letter triples. Where the meaning
//! model is installed every passage also has a vector, so a description finds
//! a moment that shares none of its words. Nothing here
//! is the truth: `lake reindex` rebuilds all of it from the files.
use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::engines::Embedder;
use crate::memory::Memory;
use crate::transcript::Transcript;

/// Words in one passage, and how far the next one starts after it. Chosen on
/// real conversations transcribed by Lake's recogniser.
pub const PASSAGE_WORDS: usize = 60;
pub const PASSAGE_STRIDE: usize = 30;
/// `seq` of the passage that holds a memory's title.
const TITLE_SEQ: i64 = -1;
/// The longest quote a result shows, in words.
const QUOTE_WORDS: usize = 30;
/// A quote that starts this close after a sentence's first word starts on it.
const SNAP_WORDS: usize = 8;
/// Other moments of the same memory listed under its best one.
const MORE_MOMENTS: usize = 3;
/// The score is `KEYWORD_WEIGHT` x closeness (0..1, best passage 1) plus the
/// rest x coverage squared. Closeness is closeness in meaning where passages
/// have vectors, and the keyword rank where they do not.
const KEYWORD_WEIGHT: f64 = 0.3;
/// How many of the passages closest in meaning are candidates. The last of
/// them has closeness 0.
const CLOSEST: usize = 200;
/// Passages embedded in one go.
const EMBED_BATCH: usize = 64;
/// A word no passage holds counts, for `NEAR_WORTH` of its weight, in the
/// passages that hold a word one letter away from it (two for words of
/// `TWO_SLIPS` letters or more; a swap of neighbours is one). When no such
/// word was ever said it is looked up by its letter triples: the
/// `NEAR_PASSAGES` passages that share the most of them count as holding it,
/// the first for `NEAR_WORTH` of the word's weight, the last for nearly none.
const TWO_SLIPS: usize = 7;
const NEAR_PASSAGES: usize = 50;
const NEAR_WORTH: f64 = 0.8;
/// How alike (0..1, shared letter triples) a word of a passage must be to the
/// typed word to be marked in the quote as the one that was meant.
const NEAR_ALIKE: f64 = 0.3;
/// The same for likeness counted in letters changed (1 = the same word).
const NEAR_LETTERS: f64 = 0.6;
/// A word of the search that more than this share of all passages hold
/// ("the", "and") is not marked in a quote when the search has rarer words.
const EVERYDAY: f64 = 0.2;
/// ... and at least this many passages, so a small library has none.
const EVERYDAY_AT_LEAST: f64 = 20.0;

pub(crate) const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS passages (
    id INTEGER PRIMARY KEY,
    memory_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    start_ms INTEGER NOT NULL,
    end_ms INTEGER NOT NULL,
    marks TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS passages_memory ON passages(memory_id, seq);
CREATE VIRTUAL TABLE IF NOT EXISTS passage_fts USING fts5(text, tokenize='porter unicode61 remove_diacritics 2');
CREATE VIRTUAL TABLE IF NOT EXISTS passage_tri USING fts5(text, tokenize='trigram', detail='none');
CREATE TABLE IF NOT EXISTS passage_words (word TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS passage_vectors (
    memory_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    text_hash INTEGER NOT NULL,
    embedder TEXT NOT NULL,
    vec BLOB NOT NULL,
    PRIMARY KEY (memory_id, seq)
) WITHOUT ROWID;
"#;

/// Why a result is listed, strongest reason first. Results are ordered by it
/// before their score, and the app puts each kind under its own heading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// Every typed word is there.
    #[default]
    Words,
    /// Every typed word is there once near spellings count ("least" for a
    /// typed "lease"). One near spelling beside a missing word is `Some`.
    Near,
    /// Some of the typed words are missing.
    Some,
    /// None of the typed words is there: close in meaning.
    Meaning,
}

/// One place in a memory that fits a search.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Moment {
    /// Where the quote starts and ends in the recording, on the clock of the
    /// transcript's word times. Both 0 when the match is in the title.
    pub start_ms: u32,
    pub end_ms: u32,
    /// What was said, matched words wrapped in `[` and `]`, `…` where it is cut.
    pub snippet: String,
    /// Who said the first matched word, as the transcript shows it.
    #[serde(default)]
    pub speaker: Option<String>,
    /// 0..1, higher fits better. Comparable within one search only.
    pub score: f64,
    /// Every word of the search is in this passage or in the memory's title.
    pub all_words: bool,
    /// The match is the memory's title, not something that was said.
    #[serde(default)]
    pub in_title: bool,
    /// No word of the search is here: the passage is close to it in meaning.
    #[serde(default)]
    pub by_meaning: bool,
    /// Words of the quote that stand for a typed word nobody said as typed:
    /// the nearest spellings ("least" for "lease"). They are marked in the
    /// snippet like any match.
    #[serde(default)]
    pub near: Vec<String>,
    /// Why it is listed. Results come ordered by this, then by `score`.
    #[serde(default)]
    pub fit: Fit,
}

/// A memory's time marks for one passage: when each word starts, and where a
/// new segment (and so perhaps a new speaker) begins.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Marks {
    ms: Vec<u32>,
    /// `(index of the segment's first word in the passage, speaker)`.
    segs: Vec<(usize, Option<String>)>,
}

struct TimedWord<'a> {
    text: &'a str,
    start_ms: u32,
    end_ms: u32,
    /// Index of the word's segment in the transcript.
    seg: usize,
}

/// Every word of a transcript with its time. A segment without word times
/// has its words spread evenly over it.
fn timed_words(t: &Transcript) -> Vec<TimedWord<'_>> {
    let mut out = Vec::new();
    for (si, seg) in t.segments.iter().enumerate() {
        if !seg.words.is_empty() {
            for w in &seg.words {
                // one recogniser token can hold several words ("New York")
                for part in w.text.split_whitespace() {
                    out.push(TimedWord {
                        text: part,
                        start_ms: w.start_ms,
                        end_ms: w.end_ms,
                        seg: si,
                    });
                }
            }
            continue;
        }
        let parts: Vec<&str> = seg.text.split_whitespace().collect();
        let span = seg.end_ms.saturating_sub(seg.start_ms) as u64;
        let n = parts.len() as u64;
        for (i, part) in parts.into_iter().enumerate() {
            let at = |k: u64| seg.start_ms + (span * k / n) as u32;
            out.push(TimedWord {
                text: part,
                start_ms: at(i as u64),
                end_ms: at(i as u64 + 1),
                seg: si,
            });
        }
    }
    out
}

/// Replace what the index holds for this memory's title and, when a
/// transcript is given, for what was said in it. Without a transcript the
/// passages already there stay: the caller did not read the words, which is
/// not the same as there being none.
pub(crate) fn index_memory(conn: &Connection, m: &Memory, t: Option<&Transcript>) -> Result<()> {
    let which = if t.is_some() {
        "memory_id = ?1"
    } else {
        "memory_id = ?1 AND seq = -1"
    };
    for table in ["passage_fts", "passage_tri"] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE rowid IN (SELECT id FROM passages WHERE {which})"),
            params![m.id],
        )?;
    }
    conn.execute(
        &format!("DELETE FROM passages WHERE {which}"),
        params![m.id],
    )?;
    let add = |seq: i64, start_ms: u32, end_ms: u32, marks: &Marks, text: &str| -> Result<()> {
        conn.execute(
            "INSERT INTO passages (memory_id, seq, start_ms, end_ms, marks) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![m.id, seq, start_ms, end_ms, serde_json::to_string(marks)?],
        )?;
        let id = conn.last_insert_rowid();
        // every word ever said, so a typed word can be compared with them
        // (never pruned: a word no passage holds any more finds nothing)
        for w in query_words(text) {
            conn.execute(
                "INSERT OR IGNORE INTO passage_words (word) VALUES (?1)",
                params![w],
            )?;
        }
        conn.execute(
            "INSERT INTO passage_fts (rowid, text) VALUES (?1, ?2)",
            params![id, text],
        )?;
        conn.execute(
            "INSERT INTO passage_tri (rowid, text) VALUES (?1, ?2)",
            params![id, text],
        )?;
        Ok(())
    };
    // the title, and the tags with it: both are the person's (or Lake's) name
    // for the whole memory
    let mut title = m.title.trim().to_string();
    for tag in &m.tags {
        title.push_str(" #");
        title.push_str(tag);
    }
    add(TITLE_SEQ, 0, 0, &Marks::default(), &title)?;
    let Some(t) = t else {
        return Ok(());
    };
    let words = timed_words(t);
    let mut from = 0;
    let mut seq = 0;
    while from < words.len() {
        let to = (from + PASSAGE_WORDS).min(words.len());
        let part = &words[from..to];
        let mut marks = Marks::default();
        let mut text = String::new();
        for (i, w) in part.iter().enumerate() {
            if i == 0 || part[i - 1].seg != w.seg {
                marks.segs.push((
                    i,
                    t.segments[w.seg].speaker.clone().filter(|s| !s.is_empty()),
                ));
            }
            marks.ms.push(w.start_ms);
            if i > 0 {
                text.push(' ');
            }
            text.push_str(w.text);
        }
        add(
            seq,
            part[0].start_ms,
            part[part.len() - 1].end_ms,
            &marks,
            &text,
        )?;
        if to == words.len() {
            break;
        }
        from += PASSAGE_STRIDE;
        seq += 1;
    }
    Ok(())
}

pub(crate) fn forget_memory(conn: &Connection, id: &str) -> Result<()> {
    for table in ["passage_fts", "passage_tri"] {
        conn.execute(
            &format!(
                "DELETE FROM {table} WHERE rowid IN (SELECT id FROM passages WHERE memory_id = ?1)"
            ),
            params![id],
        )?;
    }
    conn.execute("DELETE FROM passages WHERE memory_id = ?1", params![id])?;
    conn.execute(
        "DELETE FROM passage_vectors WHERE memory_id = ?1",
        params![id],
    )?;
    Ok(())
}

/// What tells one passage text from another, so a vector is only used for
/// the words it was made from.
fn text_hash(text: &str) -> i64 {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(text.as_bytes());
    i64::from_le_bytes(h[..8].try_into().expect("eight bytes"))
}

/// A unit vector as one signed byte per value: a search ranks the same with
/// it, and a year of speech stays tens of megabytes.
fn pack(v: &[f32]) -> Vec<u8> {
    v.iter()
        .map(|x| (x * 127.0).round().clamp(-127.0, 127.0) as i8 as u8)
        .collect()
}

/// How many passages of what was said have no vector from this embedder yet.
pub(crate) fn without_vectors(conn: &Connection, embedder: &str) -> Result<usize> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM passages p WHERE p.seq >= 0 AND NOT EXISTS
           (SELECT 1 FROM passage_vectors v WHERE v.memory_id = p.memory_id AND v.seq = p.seq AND v.embedder = ?1)",
        params![embedder],
        |r| r.get::<_, i64>(0),
    )? as usize)
}

/// A passage and the vector it has, if any: memory, seq, text, then the hash
/// of the text that vector was made from and the embedder that made it.
type Unembedded = (String, i64, String, Option<i64>, Option<String>);

/// Give every passage of `memory` (or of the whole library) the vector it
/// lacks, and drop vectors whose passage is gone or says something else now.
/// Returns how many were made. `tick` hears (done, of) after every batch.
pub(crate) fn embed_passages(
    conn: &Connection,
    embedder: &dyn Embedder,
    memory: Option<&str>,
    tick: &mut dyn FnMut(usize, usize),
) -> Result<usize> {
    let only = memory.unwrap_or("");
    let rows: Vec<Unembedded> = conn
        .prepare(
            "SELECT p.memory_id, p.seq, f.text, v.text_hash, v.embedder
             FROM passages p JOIN passage_fts f ON f.rowid = p.id
             LEFT JOIN passage_vectors v ON v.memory_id = p.memory_id AND v.seq = p.seq
             WHERE p.seq >= 0 AND (?1 = '' OR p.memory_id = ?1)",
        )?
        .query_map(params![only], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let todo: Vec<&Unembedded> = rows
        .iter()
        .filter(|(_, _, text, hash, by)| {
            *hash != Some(text_hash(text)) || by.as_deref() != Some(embedder.id())
        })
        .collect();
    let mut made = 0;
    for batch in todo.chunks(EMBED_BATCH) {
        let texts: Vec<&str> = batch.iter().map(|r| r.2.as_str()).collect();
        let vectors = embedder.embed_passages(&texts)?;
        for (row, v) in batch.iter().zip(vectors) {
            conn.execute(
                "INSERT OR REPLACE INTO passage_vectors (memory_id, seq, text_hash, embedder, vec) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![row.0, row.1, text_hash(&row.2), embedder.id(), pack(&v)],
            )?;
        }
        made += batch.len();
        tick(made, todo.len());
    }
    // a transcript that got shorter leaves vectors past its end
    conn.execute(
        "DELETE FROM passage_vectors WHERE (?1 = '' OR memory_id = ?1) AND NOT EXISTS
           (SELECT 1 FROM passages p WHERE p.memory_id = passage_vectors.memory_id AND p.seq = passage_vectors.seq)",
        params![only],
    )?;
    Ok(made)
}

/// The passages closest in meaning to `query`, closest first, each with its
/// closeness scaled so the first is 1 and the last of `CLOSEST` is 0.
/// A stretch of time a search is kept to, by when a memory was recorded.
/// Either end may be open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Period {
    /// From this moment on.
    pub since: Option<jiff::Timestamp>,
    /// Before this moment.
    pub until: Option<jiff::Timestamp>,
}

impl Period {
    pub fn is_open(&self) -> bool {
        self.since.is_none() && self.until.is_none()
    }

    fn holds(&self, when: &str) -> bool {
        // a memory whose time cannot be read is in no period
        let Ok(t) = when.parse::<jiff::Timestamp>() else {
            return false;
        };
        self.since.is_none_or(|s| t >= s) && self.until.is_none_or(|u| t < u)
    }
}

/// The memories recorded in a period; `None` when the period is open (all of them).
fn within(conn: &Connection, period: &Period) -> Result<Option<HashSet<String>>> {
    if period.is_open() {
        return Ok(None);
    }
    let mut st = conn.prepare("SELECT id, whenat FROM memories")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut ids = HashSet::new();
    for row in rows {
        let (id, when) = row?;
        if period.holds(&when) {
            ids.insert(id);
        }
    }
    Ok(Some(ids))
}

fn closest(
    conn: &Connection,
    embedder: &dyn Embedder,
    query: &str,
    only: Option<&HashSet<String>>,
) -> Result<Vec<(i64, f64)>> {
    let q = embedder.embed_query(query)?;
    let mut all: Vec<(f32, String, i64)> = Vec::new();
    let mut st =
        conn.prepare("SELECT memory_id, seq, vec FROM passage_vectors WHERE embedder = ?1")?;
    let mut rows = st.query(params![embedder.id()])?;
    while let Some(r) = rows.next()? {
        let vec = r.get_ref(2)?.as_blob()?;
        if vec.len() != q.len() {
            continue;
        }
        let memory_id: String = r.get(0)?;
        // the closest passages are picked among those of the period, not cut down to it after
        if only.is_some_and(|ids| !ids.contains(&memory_id)) {
            continue;
        }
        let dot: f32 = vec.iter().zip(&q).map(|(b, x)| (*b as i8) as f32 * x).sum();
        all.push((dot, memory_id, r.get(1)?));
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    all.truncate(CLOSEST);
    let (Some(first), Some(last)) = (all.first().map(|a| a.0), all.last().map(|a| a.0)) else {
        return Ok(Vec::new());
    };
    let span = (first - last).max(1e-9);
    let mut find = conn.prepare("SELECT id FROM passages WHERE memory_id = ?1 AND seq = ?2")?;
    let mut out = Vec::new();
    for (dot, memory_id, seq) in all {
        // a vector whose passage was cut anew since has no passage to show
        if let Some(id) = find
            .query_row(params![memory_id, seq], |r| r.get::<_, i64>(0))
            .optional()?
        {
            out.push((id, ((dot - last) / span) as f64));
        }
    }
    Ok(out)
}

/// The words of a query the way the index splits text: runs of letters and
/// digits, lower case, each once, in the order typed.
pub fn query_words(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let w = w.to_lowercase();
        if !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// The letter triples of a word, each once: what near spellings share.
fn triples(word: &str) -> Vec<String> {
    let letters: Vec<char> = word
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    let mut out: Vec<String> = Vec::new();
    for w in letters.windows(3) {
        let t: String = w.iter().collect();
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// How alike two words are, 0..1: the share of letter triples they have in
/// common (Dice). 1 for the same letters, 0 when nothing is shared.
fn alike(a: &[String], b: &str) -> f64 {
    let b = triples(b);
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = a.iter().filter(|t| b.contains(t)).count();
    2.0 * shared as f64 / (a.len() + b.len()) as f64
}

/// How many letters must change to turn `a` into `b`: one dropped, added or
/// wrong, or two neighbours swapped, each count once.
fn slips(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let same = a[i - 1] == b[j - 1];
            let mut best = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + usize::from(!same));
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = best;
        }
    }
    d[a.len()][b.len()]
}

/// A word as the index compares it: its letters and digits, lower case.
fn plain(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// A passage that fits, before its quote is cut.
struct Scored {
    id: i64,
    memory_id: String,
    seq: i64,
    score: f64,
    coverage: f64,
    /// Coverage from the passage's own text, without the title's help.
    own: f64,
    /// The typed words this passage only holds a near spelling of.
    near: Vec<String>,
    /// Coverage if a near spelling counted as the word itself.
    reach: f64,
}

/// One memory in the results: its best moment, then others worth a look.
pub(crate) struct Found {
    pub memory_id: String,
    pub best: Moment,
    pub more: Vec<Moment>,
}

/// The `limit` memories that fit `query` best, each with its best moment.
pub(crate) fn search(
    conn: &Connection,
    query: &str,
    limit: usize,
    embedder: Option<&dyn Embedder>,
    period: &Period,
) -> Result<Vec<Found>> {
    let words = query_words(query);
    if words.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let only = within(conn, period)?;
    if only.as_ref().is_some_and(|ids| ids.is_empty()) {
        return Ok(Vec::new());
    }
    // While a word is still being typed it finds the words that start with
    // it, as search did before passages.
    let typing = query.chars().last().is_some_and(|c| c.is_alphanumeric());
    let term = |i: usize| {
        let w = &words[i];
        if typing && i + 1 == words.len() {
            format!("(\"{w}\" OR \"{w}\"*)")
        } else {
            format!("\"{w}\"")
        }
    };
    let total: f64 =
        conn.query_row("SELECT COUNT(*) FROM passages", [], |r| r.get::<_, i64>(0))? as f64;

    // Which passages hold each word, and what the word is worth: the fewer
    // passages say it, the more.
    let mut holders: Vec<Vec<i64>> = Vec::new();
    let mut weights: Vec<f64> = Vec::new();
    let mut by_word = conn.prepare("SELECT rowid FROM passage_fts WHERE passage_fts MATCH ?1")?;
    for i in 0..words.len() {
        let ids: Vec<i64> = by_word
            .query_map(params![term(i)], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        weights.push((1.0 + total / ids.len().max(1) as f64).ln());
        holders.push(ids);
    }
    let all: f64 = weights.iter().sum();
    // A word nobody said as typed: the passages that share the most letter
    // triples with it, the rarer triples counting more, best first.
    let mut near: Vec<Vec<(usize, i64)>> = vec![Vec::new(); words.len()];
    // ... or, before that, the words one or two letters away from it: every
    // passage holding one counts alike.
    let mut close: Vec<Vec<i64>> = vec![Vec::new(); words.len()];
    {
        let mut said =
            conn.prepare("SELECT word FROM passage_words WHERE length(word) BETWEEN ?1 AND ?2")?;
        for (i, w) in words.iter().enumerate() {
            let len = w.chars().count();
            if !holders[i].is_empty() || len < 4 {
                continue;
            }
            let most = if len >= TWO_SLIPS { 2 } else { 1 };
            let candidates: Vec<String> = said
                .query_map(params![(len - most) as i64, (len + most) as i64], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut ids: HashSet<i64> = HashSet::new();
            for c in candidates.iter().filter(|c| slips(w, c) <= most) {
                ids.extend(
                    by_word
                        .query_map(params![format!("\"{c}\"")], |r| r.get::<_, i64>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?,
                );
            }
            close[i] = ids.into_iter().collect();
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT rowid FROM passage_tri WHERE passage_tri MATCH ?1 ORDER BY rank LIMIT ?2",
        )?;
        let mut text_of = conn.prepare("SELECT text FROM passage_fts WHERE rowid = ?1")?;
        for (i, w) in words.iter().enumerate() {
            let parts = triples(w);
            if !holders[i].is_empty() || !close[i].is_empty() || parts.is_empty() {
                continue;
            }
            let any = parts
                .iter()
                .map(|t| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(" OR ");
            let found: Vec<i64> = st
                .query_map(params![any, NEAR_PASSAGES as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            // Sharing a few triples is not enough ("wants" is no "restaurant"):
            // a word of the passage, or two side by side, has to be like the
            // typed one. The passage keeps its place in the order.
            for (place, id) in found.into_iter().enumerate() {
                let text: String = text_of.query_row(params![id], |r| r.get(0))?;
                let said: Vec<String> = text.split_whitespace().map(plain).collect();
                let like = (0..said.len()).any(|k| {
                    alike(&parts, &said[k]) >= NEAR_ALIKE
                        || (k + 1 < said.len()
                            && alike(&parts, &format!("{}{}", said[k], said[k + 1])) >= NEAR_ALIKE)
                });
                if like {
                    near[i].push((place, id));
                }
            }
        }
    }
    let mut seen: HashSet<i64> = HashSet::new();
    for ids in holders.iter().chain(&close) {
        seen.extend(ids);
    }
    for ids in &near {
        seen.extend(ids.iter().map(|(_, id)| id));
    }
    // What is close in meaning, where there are vectors to compare.
    let meaning: HashMap<i64, f64> = match embedder {
        Some(e) => closest(conn, e, query, only.as_ref())?
            .into_iter()
            .collect(),
        None => HashMap::new(),
    };
    seen.extend(meaning.keys());
    if seen.is_empty() {
        return Ok(Vec::new());
    }

    // Where each of those passages is, and the other passages of a memory
    // whose title holds a word: a word of the title counts for every moment
    // of its memory ("lunch with Santiago" plus a word said during it).
    let mut place: HashMap<i64, (String, i64)> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT memory_id, seq FROM passages WHERE id = ?1")?;
        for id in &seen {
            let at: (String, i64) = st.query_row(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if only.as_ref().is_none_or(|ids| ids.contains(&at.0)) {
                place.insert(*id, at);
            }
        }
    }
    if only.is_some() {
        // passages of memories outside the period take no further part
        for ids in holders.iter_mut().chain(close.iter_mut()) {
            ids.retain(|id| place.contains_key(id));
        }
        for ids in near.iter_mut() {
            ids.retain(|(_, id)| place.contains_key(id));
        }
    }
    let mut own: HashMap<i64, f64> = HashMap::new();
    let mut lent: HashMap<i64, f64> = HashMap::new();
    let mut nearly: HashMap<i64, Vec<String>> = HashMap::new();
    // what a near spelling falls short of the word itself, per passage
    let mut short: HashMap<i64, f64> = HashMap::new();
    for ((ids, w), word) in near.iter().zip(&weights).zip(&words) {
        for (place, id) in ids {
            let fade = 1.0 - *place as f64 / NEAR_PASSAGES as f64;
            *own.entry(*id).or_default() += w * NEAR_WORTH * fade;
            *short.entry(*id).or_default() += w * (1.0 - NEAR_WORTH * fade);
            nearly.entry(*id).or_default().push(word.clone());
        }
    }
    for ((ids, w), word) in close.iter().zip(&weights).zip(&words) {
        for id in ids {
            *own.entry(*id).or_default() += w * NEAR_WORTH;
            *short.entry(*id).or_default() += w * (1.0 - NEAR_WORTH);
            nearly.entry(*id).or_default().push(word.clone());
        }
    }
    {
        let mut siblings =
            conn.prepare("SELECT id, seq FROM passages WHERE memory_id = ?1 AND seq >= 0")?;
        for (ids, w) in holders.iter().zip(&weights) {
            let has: HashSet<i64> = ids.iter().copied().collect();
            for id in ids {
                *own.entry(*id).or_default() += w;
                if place[id].1 != TITLE_SEQ {
                    continue;
                }
                let memory_id = place[id].0.clone();
                let rows: Vec<(i64, i64)> = siblings
                    .query_map(params![memory_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                for (sib, seq) in rows {
                    if !has.contains(&sib) {
                        *lent.entry(sib).or_default() += w;
                        place.entry(sib).or_insert((memory_id.clone(), seq));
                    }
                }
            }
        }
    }

    // The keyword rank (BM25) orders passages that hold the same words where
    // there are no vectors to say which is closer in meaning.
    let any = (0..words.len()).map(term).collect::<Vec<_>>().join(" OR ");
    // What a quote marks: the same, without the everyday words.
    let rare: Vec<usize> = (0..words.len())
        .filter(|i| (holders[*i].len() as f64) <= (EVERYDAY * total).max(EVERYDAY_AT_LEAST))
        .collect();
    let marked = if rare.is_empty() {
        any.clone()
    } else {
        rare.into_iter().map(term).collect::<Vec<_>>().join(" OR ")
    };
    let mut bm25: HashMap<i64, f64> = HashMap::new();
    {
        let mut st = conn.prepare(
            "SELECT rowid, bm25(passage_fts) FROM passage_fts WHERE passage_fts MATCH ?1",
        )?;
        let rows = st.query_map(params![any], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
        })?;
        for row in rows {
            let (id, rank) = row?;
            bm25.insert(id, -rank); // SQLite's is negative, better = lower
        }
    }
    let best = bm25.values().copied().fold(f64::MIN, f64::max);
    let worst = bm25.values().copied().fold(f64::MAX, f64::min);

    let mut scored: Vec<Scored> = place
        .into_iter()
        .map(|(id, (memory_id, seq))| {
            let own = own.get(&id).copied().unwrap_or(0.0) / all;
            let coverage = own + lent.get(&id).copied().unwrap_or(0.0) / all;
            let keyword = if !meaning.is_empty() {
                meaning.get(&id).copied().unwrap_or(0.0)
            } else {
                match bm25.get(&id) {
                    Some(b) if best > worst => (b - worst) / (best - worst),
                    Some(_) => 1.0,
                    None => 0.0,
                }
            };
            Scored {
                id,
                memory_id,
                seq,
                score: KEYWORD_WEIGHT * keyword + (1.0 - KEYWORD_WEIGHT) * coverage * coverage,
                coverage,
                own,
                near: nearly.remove(&id).unwrap_or_default(),
                reach: coverage + short.get(&id).copied().unwrap_or(0.0) / all,
            }
        })
        .collect();
    // Best first. Among equals, something that was said before a title, then
    // the earlier passage, so the order never depends on a hash map.
    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then((a.seq == TITLE_SEQ).cmp(&(b.seq == TITLE_SEQ)))
            .then(a.memory_id.cmp(&b.memory_id))
            .then(a.seq.cmp(&b.seq))
    });

    // One entry per memory, in the order of its best passage.
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<&Scored>> = HashMap::new();
    for s in &scored {
        let g = groups.entry(s.memory_id.clone()).or_default();
        if g.is_empty() {
            if order.len() == limit {
                continue;
            }
            order.push(s.memory_id.clone());
        }
        g.push(s);
    }
    // A passage found by meaning alone has no word to cut its quote around.
    // Its neighbours share half its words each: the half the closer one
    // shares is where the moment most likely is.
    let score_at: HashMap<(&str, i64), f64> = scored
        .iter()
        .map(|s| ((s.memory_id.as_str(), s.seq), s.score))
        .collect();
    let mut last_seq = conn.prepare("SELECT MAX(seq) FROM passages WHERE memory_id = ?1")?;
    let mut late = |s: &Scored| -> Result<bool> {
        // a neighbour that is no candidate is far from the search
        let at = |seq: i64| {
            score_at
                .get(&(s.memory_id.as_str(), seq))
                .copied()
                .unwrap_or(0.0)
        };
        let last: i64 = last_seq.query_row(params![s.memory_id], |r| r.get(0))?;
        Ok(match (s.seq > 0, s.seq < last) {
            (true, true) => at(s.seq + 1) > at(s.seq - 1),
            // at an end of the recording one half is shared with nobody:
            // it is the place unless the one neighbour is nearly as close
            (true, false) => at(s.seq - 1) < s.score / 2.0,
            (false, true) => at(s.seq + 1) >= s.score / 2.0,
            (false, false) => false,
        })
    };
    let mut out = Vec::new();
    for memory_id in order {
        let group = &groups[&memory_id];
        let mut taken: Vec<i64> = vec![group[0].seq];
        let mut more = Vec::new();
        for s in &group[1..] {
            if more.len() == MORE_MOMENTS {
                break;
            }
            // a neighbour shares half its words with a passage already
            // shown, and a title or a passage only its title speaks for
            // adds nothing to its memory's best moment
            if s.seq == TITLE_SEQ || s.own == 0.0 || taken.iter().any(|t| (t - s.seq).abs() <= 1) {
                continue;
            }
            taken.push(s.seq);
            more.push(moment(conn, s, &marked, late(s)?)?);
        }
        out.push(Found {
            memory_id,
            best: moment(conn, group[0], &marked, late(group[0])?)?,
            more,
        });
    }
    Ok(out)
}

/// Cut the quote of a scored passage around the words that matched.
fn moment(conn: &Connection, s: &Scored, any: &str, late: bool) -> Result<Moment> {
    const OPEN: char = '\u{1}';
    const CLOSE: char = '\u{2}';
    let (start_ms, end_ms, marks): (u32, u32, String) = conn.query_row(
        "SELECT start_ms, end_ms, marks FROM passages WHERE id = ?1",
        params![s.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let marks: Marks = serde_json::from_str(&marks).unwrap_or_default();
    // FTS5 marks the words it matched, stems and all; a passage found through
    // its memory's title, through near spellings or by everyday words alone, has
    // none to mark.
    let marked: Option<String> = conn
        .query_row(
            "SELECT highlight(passage_fts, 0, char(1), char(2)) FROM passage_fts WHERE rowid = ?1 AND passage_fts MATCH ?2",
            params![s.id, any],
            |r| r.get(0),
        )
        .optional()?;
    let text: String = match marked {
        Some(text) => text,
        None => conn.query_row(
            "SELECT text FROM passage_fts WHERE rowid = ?1",
            params![s.id],
            |r| r.get(0),
        )?,
    };
    let mut words: Vec<(String, bool)> = text
        .split_whitespace()
        .map(|w| {
            let hit = w.contains(OPEN);
            (w.replace([OPEN, CLOSE], ""), hit)
        })
        .collect();
    // A typed word nobody said: mark what was most likely meant, one word or
    // two the recogniser split ("Santi ago").
    let mut heard: Vec<String> = Vec::new();
    for typed in &s.near {
        let parts = triples(typed);
        let letters = typed.chars().count();
        let mut best: Option<(f64, usize, usize)> = None;
        for i in 0..words.len() {
            for len in 1..=2.min(words.len() - i) {
                let said: String = words[i..i + len].iter().map(|w| plain(&w.0)).collect();
                let by_triples = alike(&parts, &said);
                let longer = letters.max(said.chars().count()).max(1);
                let by_letters = 1.0 - slips(typed, &said) as f64 / longer as f64;
                if by_triples < NEAR_ALIKE && by_letters < NEAR_LETTERS {
                    continue;
                }
                let a = by_triples.max(by_letters);
                if best.is_none_or(|b| a > b.0) {
                    best = Some((a, i, len));
                }
            }
        }
        if let Some((_, i, len)) = best {
            let said: Vec<&str> = words[i..i + len].iter().map(|w| w.0.as_str()).collect();
            let said = said
                .join(" ")
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_string();
            if !heard.contains(&said) {
                heard.push(said);
            }
            for w in &mut words[i..i + len] {
                w.1 = true;
            }
        }
    }
    let hits = |from: usize, to: usize| words[from..to].iter().filter(|w| w.1).count();
    let show = |from: usize, to: usize| {
        let mut out = String::new();
        if from > 0 {
            out.push('…');
        }
        for (i, (w, hit)) in words[from..to].iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            if *hit {
                out.push('[');
                out.push_str(w);
                out.push(']');
            } else {
                out.push_str(w);
            }
        }
        if to < words.len() {
            out.push('…');
        }
        out
    };
    let all_words = s.coverage > 0.999;
    let fit = if s.coverage == 0.0 {
        Fit::Meaning
    } else if all_words {
        Fit::Words
    } else if !s.near.is_empty() && s.reach > 0.999 {
        Fit::Near
    } else {
        Fit::Some
    };
    if s.seq == TITLE_SEQ || marks.ms.len() != words.len() {
        return Ok(Moment {
            start_ms,
            end_ms,
            snippet: show(0, words.len()),
            speaker: None,
            score: s.score,
            all_words,
            in_title: s.seq == TITLE_SEQ,
            by_meaning: s.coverage == 0.0,
            near: heard,
            fit,
        });
    }
    // The stretch with the most matched words, the earliest such.
    let len = QUOTE_WORDS.min(words.len());
    let mut from = 0;
    for start in 1..=words.len() - len {
        if hits(start, start + len) > hits(from, from + len) {
            from = start;
        }
    }
    if late && hits(0, words.len()) == 0 {
        from = words.len() - len;
    }
    // Let it begin two words before its first match, or where that sentence
    // begins if that is near, so the quote reads from a natural start.
    if let Some(first) = (from..from + len).find(|i| words[*i].1) {
        let lead = first.saturating_sub(2).max(from);
        let sentence = marks
            .segs
            .iter()
            .map(|(i, _)| *i)
            .rfind(|i| *i <= first && first - *i <= SNAP_WORDS);
        from = sentence.unwrap_or(lead);
    }
    let to = (from + len).min(words.len());
    let first = (from..to).find(|i| words[*i].1).unwrap_or(from);
    let speaker = marks
        .segs
        .iter()
        .rfind(|(i, _)| *i <= first)
        .and_then(|(_, who)| who.clone());
    Ok(Moment {
        start_ms: marks.ms[from],
        end_ms: marks.ms.get(to).copied().unwrap_or(end_ms),
        snippet: show(from, to),
        speaker,
        score: s.score,
        all_words,
        in_title: false,
        by_meaning: s.coverage == 0.0,
        near: heard,
        fit,
    })
}
