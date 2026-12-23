//! What the person searched for and which result they opened, kept on this
//! computer in `<library>/searches.jsonl` so search can be judged and tuned
//! by how it is really used. One JSON object per line, oldest first.
//!
//! Only the app writes here (`lake search` does not, so a script that
//! searches leaves no trace). Nothing reads it but `lake searches` and the
//! app's Settings: it is not part of a memory, so no export, hook, rule or
//! plugin is handed it. `[search] remember = false` in lake.toml stops the
//! writing; `clear` empties the file.
use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::Library;

pub const SEARCHES_FILE: &str = "searches.jsonl";
/// How many of the results a line names.
pub const SHOWN: usize = 10;

/// One result as it stood in the list, named as `lake search --json` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub id: String,
    pub start_ms: u32,
    #[serde(default)]
    pub end_ms: u32,
    /// The match is the title: there is no place in the recording.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_title: bool,
}

/// A result the person opened and stayed on (two seconds), or played.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    /// RFC 3339, UTC: when it was opened.
    pub at: String,
    pub id: String,
    pub start_ms: u32,
    pub end_ms: u32,
    /// Where the memory stood on the screen, from 0, top to bottom.
    pub rank: u32,
    /// 0 for the result's best moment, 1.. for one of its other moments.
    pub moment: u32,
    /// Audio played while this result was open.
    pub played: bool,
}

/// One line of the file: a search, and what was opened from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// RFC 3339, UTC: when the results stood.
    pub at: String,
    /// The Lake that gave these results: a rank only means something for its build.
    #[serde(default)]
    pub lake: String,
    /// The words as typed.
    pub query: String,
    /// The first results in the order of the screen, top to bottom, which is
    /// the order `lake search` prints.
    pub shown: Vec<Shown>,
    /// What was opened, in the order it happened. Empty: the search stood a
    /// while and nothing was opened.
    #[serde(default)]
    pub opened: Vec<Opened>,
    /// The results were made without the meaning model (it was not in memory).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_words: bool,
    /// The search was kept to memories recorded from this time on (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

pub fn path(lib: &Library) -> PathBuf {
    lib.root.join(SEARCHES_FILE)
}

/// Keeps a search, unless the person switched remembering off. Says whether
/// it was kept. The app notes a search again each time another result of it
/// is opened: a line with the same `at` and `query` as the last one replaces it.
pub fn note(
    lib: &Library,
    at: &str,
    query: &str,
    shown: &[Shown],
    opened: &[Opened],
    by_words: bool,
    since: Option<&str>,
) -> Result<bool> {
    let query = query.trim();
    if query.is_empty() || !lib.config()?.search.remember {
        return Ok(false);
    }
    let entry = Entry {
        at: at.to_string(),
        lake: crate::LAKE_VERSION.to_string(),
        query: query.to_string(),
        shown: shown.iter().take(SHOWN).cloned().collect(),
        opened: opened.to_vec(),
        by_words,
        since: since.map(str::to_string),
    };
    let mut all = list(lib)?;
    if all
        .last()
        .is_some_and(|l| l.at == entry.at && l.query == entry.query)
    {
        all.pop();
        all.push(entry);
        write_all(lib, &all)?;
        return Ok(true);
    }
    let mut line = serde_json::to_string(&entry)?;
    line.push('\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path(lib))?;
    f.write_all(line.as_bytes())?;
    Ok(true)
}

/// Every remembered search, oldest first. A line that cannot be read is skipped.
pub fn list(lib: &Library) -> Result<Vec<Entry>> {
    let text = match std::fs::read_to_string(path(lib)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}

fn write_all(lib: &Library, entries: &[Entry]) -> Result<()> {
    let p = path(lib);
    if entries.is_empty() {
        return match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let mut out = String::new();
    for e in entries {
        out.push_str(&serde_json::to_string(e)?);
        out.push('\n');
    }
    let tmp = p.with_extension("jsonl.tmp");
    std::fs::write(&tmp, out)?;
    std::fs::rename(tmp, p)?;
    Ok(())
}

/// Forgets every search. Returns how many there were.
pub fn clear(lib: &Library) -> Result<usize> {
    let n = list(lib)?.len();
    write_all(lib, &[])?;
    Ok(n)
}

/// A deleted memory leaves the history too: it is taken out of what every
/// line shows and opened, and a search that opened nothing else goes whole.
pub fn forget_memory(lib: &Library, id: &str) -> Result<()> {
    let before = list(lib)?;
    let names =
        |e: &Entry| e.shown.iter().any(|s| s.id == id) || e.opened.iter().any(|o| o.id == id);
    if !before.iter().any(names) {
        return Ok(());
    }
    let after: Vec<Entry> = before
        .into_iter()
        .filter_map(|mut e| {
            let had = !e.opened.is_empty();
            e.shown.retain(|s| s.id != id);
            e.opened.retain(|o| o.id != id);
            (!had || !e.opened.is_empty()).then_some(e)
        })
        .collect();
    write_all(lib, &after)
}
