//! What a screen or a terminal shows about rules: the list, and what they did.
use std::collections::HashMap;

use anyhow::Result;
use serde::Serialize;

use super::builder::tables;
use super::compile::Cond;
use super::{load, sources, Problem, Simple, APP_FILE};
use crate::index::Index;
use crate::memory::Memory;
use crate::{events, plugins, Library};

/// One action of a rule: its name, and the title its plugin gives it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Then {
    pub action: String,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuleView {
    pub id: String,
    pub title: String,
    /// The file it is in, or "built in".
    pub file: String,
    pub on: bool,
    pub when: Vec<String>,
    /// Its condition on one line, as written; empty when it always holds.
    pub cond: String,
    pub then: Vec<Then>,
    /// The rule as a form can hold it; `None` for one with more to it.
    pub simple: Option<Simple>,
    /// Made in the app, so the app may change or remove it.
    pub editable: bool,
    /// Memories it acted on in the last seven days, and when it last did.
    pub ran_week: usize,
    pub last_ran: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Listing {
    pub folder: String,
    pub rules: Vec<RuleView>,
    /// What is wrong in the rule files. A rule with an error is not in `rules`.
    pub problems: Vec<Problem>,
}

/// A condition on one line: `a and (b or c)`.
fn say(cond: &Cond, inner: bool) -> String {
    let join = |items: &[Cond], word: &str| {
        let parts: Vec<String> = items.iter().map(|c| say(c, items.len() > 1)).collect();
        let line = parts.join(word);
        if inner && items.len() > 1 {
            format!("({line})")
        } else {
            line
        }
    };
    match cond {
        Cond::All(items) => join(items, " and "),
        Cond::Any(items) => join(items, " or "),
        Cond::Not(c) => format!("not {}", say(c, true)),
        Cond::Test { text, .. } => text.clone(),
    }
}

/// Every rule that loaded, in the order they are tried, with what is wrong
/// in the files.
pub fn list(lib: &Library, index: &Index) -> Result<Listing> {
    let set = load(lib)?;
    let all = plugins::load(lib);
    let week = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24 * 7);
    let ran: HashMap<String, (usize, String)> = index
        .rule_counts(&week.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())?
        .into_iter()
        .map(|(rule, n, last)| (rule, (n, last)))
        .collect();
    let written: HashMap<String, Simple> = sources(lib)?
        .0
        .iter()
        .flat_map(|(_, text)| tables(text))
        .filter_map(|t| Simple::from_table(&t))
        .map(|s| (s.id.clone(), s))
        .collect();
    let rules = set
        .rules
        .iter()
        .map(|r| RuleView {
            id: r.id.clone(),
            title: r.title.clone(),
            file: r.file.clone(),
            on: r.on,
            when: r.when.clone(),
            cond: say(&r.cond, false),
            then: r
                .then
                .iter()
                .map(|a| Then {
                    action: a.name.clone(),
                    title: plugins::action(&all, &a.name).map(|p| p.title.clone()),
                })
                .collect(),
            simple: written.get(&r.id).cloned(),
            editable: r.file == APP_FILE,
            ran_week: ran.get(&r.id).map_or(0, |r| r.0),
            last_ran: ran.get(&r.id).map(|r| r.1.clone()),
        })
        .collect();
    let mut problems = set.problems.clone();
    problems.extend(set.pattern_problems());
    Ok(Listing {
        folder: lib.rules_dir().to_string_lossy().into_owned(),
        rules,
        problems,
    })
}

/// How one action of a rule went.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Did {
    /// Which of the rule's actions, from 1.
    pub step: usize,
    pub action: String,
    pub ok: bool,
    pub note: String,
    /// For a step of a rule with steps: `done`, `waiting`, `failed`, …
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The exact values a step sent out, or would once the person says yes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<super::made::Field>,
}

/// One time a rule acted: on which memory, what it did, and whether that can
/// still be taken back.
#[derive(Debug, Clone, Serialize)]
pub struct Activity {
    pub at: String,
    pub memory_id: Option<String>,
    pub memory_title: String,
    pub rule: String,
    pub rule_title: String,
    pub did: Vec<Did>,
    pub undone: bool,
    pub can_undo: bool,
}

/// What rules did, newest first: in one memory, or in the whole library. A
/// memory that is gone is left out.
pub fn activity(
    lib: &Library,
    index: &Index,
    memory: Option<&str>,
    limit: usize,
) -> Result<Vec<Activity>> {
    let set = load(lib)?;
    let mut memories: HashMap<String, Option<Memory>> = HashMap::new();
    let mut out: Vec<(Option<i64>, Activity)> = Vec::new();
    for e in index.actions(memory, limit.saturating_mul(4))? {
        let rule = e.data["rule"].as_str().unwrap_or("").to_string();
        // the values are read from the memory's folder: the log never holds them
        let values = || {
            let dir = lib.find_dir(e.memory_id.as_deref()?)?;
            let n = e.data["n"].as_u64()?;
            let run = Library::read_memory(&dir).ok()?;
            let rel = run.runs.get(&format!("rule:{rule}/{n}"))?.values.clone()?;
            super::made::read_fields(&dir, &rel).ok()
        };
        let state = e.data["state"].as_str().map(str::to_string);
        let did = Did {
            step: e.data["n"].as_u64().unwrap_or(0) as usize,
            action: e.data["action"].as_str().unwrap_or("").to_string(),
            ok: e.kind == events::ACTION_RAN,
            note: e.data["note"].as_str().unwrap_or("").to_string(),
            values: state.as_ref().and_then(|_| values()).unwrap_or_default(),
            state,
        };
        // a rule's actions for one event are one entry, in the order they ran
        if let Some((cause, last)) = out.last_mut() {
            if *cause == e.cause && last.rule == rule && last.memory_id == e.memory_id {
                // a step that waited or failed and then ran shows as it ended
                if did.state.is_none() || last.did.iter().all(|d| d.step != did.step) {
                    last.did.insert(0, did);
                }
                continue;
            }
        }
        if out.len() == limit {
            break;
        }
        let m = match &e.memory_id {
            None => None,
            Some(id) => {
                let read = || Library::read_memory(&lib.find_dir(id)?).ok();
                match memories.entry(id.clone()).or_insert_with(read) {
                    Some(m) => Some(&*m),
                    None => continue,
                }
            }
        };
        let key = format!("rule:{rule}/");
        let runs = || {
            m.into_iter()
                .flat_map(|m| &m.runs)
                .filter(|(k, _)| k.starts_with(&key))
                .map(|(_, run)| run)
        };
        let open = runs().any(|r| r.undone.is_none() && !r.added.is_empty());
        out.push((
            e.cause,
            Activity {
                at: e.at,
                memory_title: m.map_or(String::new(), |m| m.title.clone()),
                memory_id: e.memory_id,
                rule_title: set.rule(&rule).map_or(String::new(), |r| r.title.clone()),
                rule,
                did: vec![did],
                undone: !open && runs().any(|r| r.undone.is_some()),
                can_undo: open,
            },
        ));
    }
    Ok(out.into_iter().map(|(_, a)| a).collect())
}
