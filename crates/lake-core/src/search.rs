//! Search that answers with a moment: the sentence, who said it and when in
//! the recording, not only the memory it is in.
//!
//! Each transcript is cut into overlapping passages (`PASSAGE_WORDS` long, a
//! new one every `PASSAGE_STRIDE`), kept in `lake.sqlite` with the time of
//! every word. A memory's title is one more passage. A query is ranked by how
//! many of its words a passage holds, rare words counting more. Nothing here
//! is the truth: `lake reindex` rebuilds all of it from the files.
use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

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
/// The score is `KEYWORD_WEIGHT` x the keyword rank (0..1, best passage 1)
/// plus the rest x coverage squared.
const KEYWORD_WEIGHT: f64 = 0.3;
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
"#;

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
    conn.execute(
        &format!("DELETE FROM passage_fts WHERE rowid IN (SELECT id FROM passages WHERE {which})"),
        params![m.id],
    )?;
    conn.execute(
        &format!("DELETE FROM passages WHERE {which}"),
        params![m.id],
    )?;
    let add = |seq: i64, start_ms: u32, end_ms: u32, marks: &Marks, text: &str| -> Result<()> {
        conn.execute(
            "INSERT INTO passages (memory_id, seq, start_ms, end_ms, marks) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![m.id, seq, start_ms, end_ms, serde_json::to_string(marks)?],
        )?;
        conn.execute(
            "INSERT INTO passage_fts (rowid, text) VALUES (?1, ?2)",
            params![conn.last_insert_rowid(), text],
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
    conn.execute(
        "DELETE FROM passage_fts WHERE rowid IN (SELECT id FROM passages WHERE memory_id = ?1)",
        params![id],
    )?;
    conn.execute("DELETE FROM passages WHERE memory_id = ?1", params![id])?;
    Ok(())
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

/// A passage that fits, before its quote is cut.
struct Scored {
    id: i64,
    memory_id: String,
    seq: i64,
    score: f64,
    coverage: f64,
    /// Coverage from the passage's own text, without the title's help.
    own: f64,
}

/// One memory in the results: its best moment, then others worth a look.
pub(crate) struct Found {
    pub memory_id: String,
    pub best: Moment,
    pub more: Vec<Moment>,
}

/// The `limit` memories that fit `query` best, each with its best moment.
pub(crate) fn search(conn: &Connection, query: &str, limit: usize) -> Result<Vec<Found>> {
    let words = query_words(query);
    if words.is_empty() || limit == 0 {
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
    let mut seen: HashSet<i64> = HashSet::new();
    for ids in &holders {
        seen.extend(ids);
    }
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
            let at = st.query_row(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            place.insert(*id, at);
        }
    }
    let mut own: HashMap<i64, f64> = HashMap::new();
    let mut lent: HashMap<i64, f64> = HashMap::new();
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

    // The keyword rank (BM25) orders passages that hold the same words.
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
            let keyword = match bm25.get(&id) {
                Some(b) if best > worst => (b - worst) / (best - worst),
                Some(_) => 1.0,
                None => 0.0,
            };
            Scored {
                id,
                memory_id,
                seq,
                score: KEYWORD_WEIGHT * keyword + (1.0 - KEYWORD_WEIGHT) * coverage * coverage,
                coverage,
                own,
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
            more.push(moment(conn, s, &marked)?);
        }
        out.push(Found {
            memory_id,
            best: moment(conn, group[0], &marked)?,
            more,
        });
    }
    Ok(out)
}

/// Cut the quote of a scored passage around the words that matched.
fn moment(conn: &Connection, s: &Scored, any: &str) -> Result<Moment> {
    const OPEN: char = '\u{1}';
    const CLOSE: char = '\u{2}';
    let (start_ms, end_ms, marks): (u32, u32, String) = conn.query_row(
        "SELECT start_ms, end_ms, marks FROM passages WHERE id = ?1",
        params![s.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let marks: Marks = serde_json::from_str(&marks).unwrap_or_default();
    // FTS5 marks the words it matched, stems and all; a passage found through
    // its memory's title, or by everyday words alone, has none to mark.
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
    let words: Vec<(String, bool)> = text
        .split_whitespace()
        .map(|w| {
            let hit = w.contains(OPEN);
            (w.replace([OPEN, CLOSE], ""), hit)
        })
        .collect();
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
    if s.seq == TITLE_SEQ || marks.ms.len() != words.len() {
        return Ok(Moment {
            start_ms,
            end_ms,
            snippet: show(0, words.len()),
            speaker: None,
            score: s.score,
            all_words,
            in_title: s.seq == TITLE_SEQ,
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
    })
}
