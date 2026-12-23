//! Rules: when this happens and this holds, do that (docs/RULES.md).
//!
//! `compile` turns the rule files into a `RuleSet`, `eval` judges one event
//! against it, and `run` takes events off the log, acts, and writes down
//! what was done: in the memory, so nothing is done twice, and in the log,
//! so other rules can follow.
mod builder;
mod compile;
mod eval;
mod fold;
pub mod made;
mod run;
#[cfg(test)]
mod tests;
mod view;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde_json::{Map, Value};

pub use builder::{delete, save, Simple, SimpleAct, SimpleCond, SimpleField, APP_FILE};
pub use compile::{compile, Offered, Problem, Rule, RuleSet};
pub use fold::fold;
pub use run::{
    approve, ask_again, drain, explain, mark_done, queue, reject, resume, retry, set_value, test,
    undo, waiting_values, work, Acted, Explained, Fired, Step,
};
pub use run::{try_rule, Tried};
pub use view::{activity, list, Activity, Did, Listing, RuleView, Then};

use crate::library::Library;

/// The file name the rules that ship inside Lake go by.
pub const BUILT_IN: &str = "built in";

/// The rules every library starts with. They can be switched off
/// (`lake rules off`), not edited: a rule file of your own does that.
pub const DEFAULT_RULES: &str = r#"
[[rule]]
id = "default.remind-me"
title = "\"Remind me\" is labelled Reminder"
if = { text.any_of = ["remind me", "set a reminder", "don't let me forget"] }
then = [{ action = "label.add", label = "reminder" }]

[[rule]]
id = "default.reminders"
title = "Reminders show in Needs you"
when = ["memory.ready", "memory.changed"]
if = { labels.has = "reminder" }
then = [{ action = "needs-you.add" }]

[[rule]]
id = "default.reading-list"
title = "Research goes on the Reading list"
when = ["memory.ready", "memory.changed"]
if = { labels.has = "research" }
then = [{ action = "note.append", note = "Reading list" }]

[[rule]]
id = "default.ideas"
title = "\"Note to self\" is labelled Notes to self"
if = { text.any_of = ["note to self"] }
then = [{ action = "label.add", label = "notes-to-self" }]
"#;

/// The ids of the rules in `DEFAULT_RULES`.
pub const DEFAULT_IDS: [&str; 4] = [
    "default.remind-me",
    "default.reminders",
    "default.reading-list",
    "default.ideas",
];

/// The log consumer rules read events as.
pub const CONSUMER: &str = "rules";

impl Library {
    /// The person's rule files, `*.toml`.
    pub fn rules_dir(&self) -> PathBuf {
        self.root.join("rules")
    }

    /// Word lists rules share, `<name>.txt` with a phrase per line.
    pub fn rule_lists_dir(&self) -> PathBuf {
        self.rules_dir().join("lists")
    }

    /// State that rules keep for the whole library.
    pub fn state_path(&self) -> PathBuf {
        self.root.join("state.json")
    }
}

/// Files with this ending in a folder, by name, with when each last changed.
fn files(dir: &std::path::Path, ending: &str) -> Vec<(PathBuf, SystemTime, u64)> {
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == ending))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((e.path(), meta.modified().ok()?, meta.len()))
        })
        .collect();
    found.sort();
    found
}

/// What a compiled set was made from: its files as they were, and the rules switched off.
type Stamp = (
    Vec<(PathBuf, SystemTime, u64)>,
    Vec<String>,
    Offered,
    Vec<crate::labels::Label>,
);
type Loaded = HashMap<PathBuf, (Stamp, Arc<RuleSet>)>;

/// The library's rules, compiled. Compiled again only when a rule file, a
/// word list or the list of switched-off rules has changed.
pub fn load(lib: &Library) -> Result<Arc<RuleSet>> {
    static LOADED: OnceLock<Mutex<Loaded>> = OnceLock::new();
    let rule_files = files(&lib.rules_dir(), "toml");
    let list_files = files(&lib.rule_lists_dir(), "txt");
    let cfg = lib.config()?;
    let off = cfg.rules.off;
    let labels = crate::labels::all(&cfg.labels);
    let offered = crate::plugins::offered(&crate::plugins::load(lib));
    let stamp: Stamp = (
        rule_files.iter().chain(&list_files).cloned().collect(),
        off.clone(),
        offered.clone(),
        labels.clone(),
    );
    let mut loaded = LOADED.get_or_init(Mutex::default).lock().unwrap();
    if let Some((was, set)) = loaded.get(&lib.root) {
        if *was == stamp {
            return Ok(set.clone());
        }
    }
    let (sources, lists) = sources_of(&rule_files, &list_files)?;
    let set = Arc::new(compile(&sources, lists, &off, &offered, &labels));
    loaded.insert(lib.root.clone(), (stamp, set.clone()));
    Ok(set)
}

type Sources = (Vec<(String, String)>, BTreeMap<String, Vec<String>>);
type Files = [(PathBuf, SystemTime, u64)];

/// The rule files as text, Lake's own first, and the word lists.
fn sources_of(rule_files: &Files, list_files: &Files) -> Result<Sources> {
    let name = |p: &PathBuf, stem: bool| {
        let part = if stem { p.file_stem() } else { p.file_name() };
        part.unwrap_or_default().to_string_lossy().into_owned()
    };
    let read =
        |p: &PathBuf| std::fs::read_to_string(p).with_context(|| format!("read {}", p.display()));
    let mut sources = vec![(BUILT_IN.to_string(), DEFAULT_RULES.to_string())];
    for (path, ..) in rule_files {
        sources.push((name(path, false), read(path)?));
    }
    let mut lists = BTreeMap::new();
    for (path, ..) in list_files {
        let phrases = read(path)?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect();
        lists.insert(name(path, true), phrases);
    }
    Ok((sources, lists))
}

pub(crate) fn sources(lib: &Library) -> Result<Sources> {
    sources_of(
        &files(&lib.rules_dir(), "toml"),
        &files(&lib.rule_lists_dir(), "txt"),
    )
}

/// Switch a rule on or off. The rule file is the person's and is not touched:
/// what is off is kept in `lake.toml`.
pub fn set_on(lib: &Library, id: &str, on: bool) -> Result<()> {
    if load(lib)?.rule(id).is_none() {
        anyhow::bail!("there is no rule {id}; `lake rules` lists them");
    }
    let mut cfg = lib.config()?;
    cfg.rules.off.retain(|r| r != id);
    if !on {
        cfg.rules.off.push(id.to_string());
        cfg.rules.off.sort();
    }
    cfg.save(&lib.config_path())
}

pub(crate) fn read_state(lib: &Library) -> Result<Map<String, Value>> {
    match crate::library::read(&lib.state_path()) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("parse {}", lib.state_path().display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(e).with_context(|| format!("read {}", lib.state_path().display())),
    }
}

pub(crate) fn write_state(lib: &Library, state: &Map<String, Value>) -> Result<()> {
    crate::library::write_atomic(&lib.state_path(), &serde_json::to_vec_pretty(state)?)
}

/// `drain` for callers that must not fail because a rule did: says whether
/// any rule fired, so a memory in hand can be read again.
pub fn settle(lib: &Library, index: &crate::index::Index) -> bool {
    match drain(lib, index) {
        Ok(fired) => fired > 0,
        Err(e) => {
            tracing::warn!("rules: {e:#}");
            false
        }
    }
}
