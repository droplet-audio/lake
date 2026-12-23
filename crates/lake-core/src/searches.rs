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

/// One result as it stood in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub id: String,
    pub start_ms: u32,
}

/// The result the person opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    pub id: String,
    pub start_ms: u32,
    pub end_ms: u32,
    /// Where the memory stood in the results, from 0.
    pub rank: u32,
    /// 0 for the result's best moment, 1.. for one of its other moments.
    pub moment: u32,
    /// The play button was used, not only a click.
    pub played: bool,
}

/// One line of the file: a search, and what was opened from it if anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// RFC 3339, UTC.
    pub at: String,
    /// The words as typed.
    pub query: String,
    /// The first results, in order.
    pub shown: Vec<Shown>,
    /// `None`: the search stood a while and nothing was opened.
    pub opened: Option<Opened>,
}

pub fn path(lib: &Library) -> PathBuf {
    lib.root.join(SEARCHES_FILE)
}

/// Adds a line, unless the person switched remembering off. Says whether it was kept.
pub fn note(lib: &Library, query: &str, shown: &[Shown], opened: Option<Opened>) -> Result<bool> {
    let query = query.trim();
    if query.is_empty() || !lib.config()?.search.remember {
        return Ok(false);
    }
    let entry = Entry {
        at: crate::now_rfc3339(),
        query: query.to_string(),
        shown: shown.iter().take(SHOWN).cloned().collect(),
        opened,
    };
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

/// A deleted memory leaves the history too: searches that opened it go, and
/// it is taken out of the results the other lines name.
pub fn forget_memory(lib: &Library, id: &str) -> Result<()> {
    let before = list(lib)?;
    if !before.iter().any(|e| {
        e.shown.iter().any(|s| s.id == id) || e.opened.as_ref().is_some_and(|o| o.id == id)
    }) {
        return Ok(());
    }
    let after: Vec<Entry> = before
        .into_iter()
        .filter(|e| e.opened.as_ref().is_none_or(|o| o.id != id))
        .map(|mut e| {
            e.shown.retain(|s| s.id != id);
            e
        })
        .collect();
    write_all(lib, &after)
}
