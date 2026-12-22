//! Acting: take an event, let every rule that listens judge the same
//! snapshot, do what the ones that hold ask, and record it. The same code
//! runs for real off the log (`drain`) and on paper for `lake rules test`.
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use anyhow::Result;
use jiff::tz::TimeZone;
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::compile::{Act, Action, RuleSet};
use super::eval::{Facts, Judge};
use super::{load, read_state, write_state, CONSUMER};
use crate::events::{self, Event};
use crate::index::Index;
use crate::library::Library;
use crate::memory::{Memory, Run};
use crate::transcript::Transcript;

/// What one event set in motion.
#[derive(Debug, Serialize)]
pub struct Step {
    pub event: Event,
    pub fired: Vec<Fired>,
}

/// A rule whose condition held, and how each of its actions went.
#[derive(Debug, Serialize)]
pub struct Fired {
    pub rule: String,
    pub acted: Vec<Acted>,
}

#[derive(Debug, Serialize)]
pub struct Acted {
    pub action: String,
    pub ok: bool,
    /// What it did, or why it could not.
    pub note: String,
    /// The events that follow from it, for other rules to pick up.
    pub emitted: Vec<(String, Value)>,
}

/// A memory (or none), the library's state, and whether acting changed them.
struct World {
    dir: Option<PathBuf>,
    memory: Option<Memory>,
    transcript: Option<Transcript>,
    text: String,
    library: Map<String, Value>,
    memory_changed: bool,
    library_changed: bool,
}

impl World {
    fn new(
        dir: Option<PathBuf>,
        memory: Option<Memory>,
        transcript: Option<Transcript>,
        library: Map<String, Value>,
    ) -> World {
        World {
            dir,
            memory,
            text: transcript
                .as_ref()
                .map(Transcript::text)
                .unwrap_or_default(),
            transcript,
            library,
            memory_changed: false,
            library_changed: false,
        }
    }

    fn facts<'a>(&'a self, event: &'a Event, zone: &'a TimeZone) -> Facts<'a> {
        Facts {
            event,
            memory: self.memory.as_ref(),
            text: &self.text,
            library: &self.library,
            zone,
        }
    }
}

/// Where the engine reads and writes: the library, or a copy in memory.
trait Host {
    fn world(&mut self, memory_id: Option<&str>) -> Result<World>;
    fn save(&mut self, world: &mut World) -> Result<()>;
    fn event(&self, seq: i64) -> Result<Option<Event>>;
    /// Whether `rule` already acted in the chain that began with `root`.
    fn acted(&self, rule: &str, root: i64) -> Result<bool>;
    /// Write an event caused by `cause`: the next step of the chain when
    /// `step`, a record of this one otherwise.
    fn emit(&mut self, cause: &Event, step: bool, kind: &str, by: &str, data: Value) -> Result<()>;
}

/// An action with its `{{ … }}` filled in, ready to be done.
enum Deed {
    Emit(String, Value),
    State {
        library: bool,
        key: String,
        value: Value,
    },
    Tag(String),
    Label(String),
}

fn plan(action: &Action, facts: &Facts, captures: &BTreeMap<String, String>) -> Deed {
    match &action.act {
        Act::Emit { event, data } => Deed::Emit(
            event.clone(),
            Value::Object(
                data.iter()
                    .map(|(k, v)| (k.clone(), v.value(facts, captures)))
                    .collect(),
            ),
        ),
        Act::SetState {
            library,
            key,
            value,
        } => Deed::State {
            library: *library,
            key: key.clone(),
            value: value.value(facts, captures),
        },
        Act::AddTag(tag) => Deed::Tag(tag.render(facts, captures).trim().to_string()),
        Act::AddLabel(label) => Deed::Label(label.clone()),
    }
}

/// Do it. Says what was done and which events follow, or why it could not be.
fn apply(deed: Deed, world: &mut World) -> Result<(String, Vec<(String, Value)>), String> {
    let changed = |field: &str, key: &str, value: Value| {
        vec![(
            events::MEMORY_CHANGED.to_string(),
            json!({ "field": field, key: value }),
        )]
    };
    let no_memory = "this event is about no memory";
    Ok(match deed {
        Deed::Emit(event, data) => (format!("emitted {event}"), vec![(event, data)]),
        Deed::State {
            library: true,
            key,
            value,
        } => {
            let note = format!("set library.{key} to {value}");
            if world.library.get(&key) != Some(&value) {
                world.library.insert(key, value);
                world.library_changed = true;
            }
            (note, Vec::new())
        }
        Deed::State {
            library: false,
            key,
            value,
        } => {
            let m = world.memory.as_mut().ok_or(no_memory)?;
            let note = format!("set state.{key} to {value}");
            if m.state.get(&key) == Some(&value) {
                return Ok((note, Vec::new()));
            }
            m.state.insert(key.clone(), value.clone());
            world.memory_changed = true;
            (
                note,
                vec![(
                    events::MEMORY_CHANGED.to_string(),
                    json!({ "field": "state", "key": key, "value": value }),
                )],
            )
        }
        Deed::Tag(tag) => {
            let m = world.memory.as_mut().ok_or(no_memory)?;
            if tag.is_empty() {
                return Err("the tag came out empty".into());
            }
            if m.tags.contains(&tag) {
                return Ok((format!("already tagged {tag}"), Vec::new()));
            }
            m.tags.push(tag.clone());
            world.memory_changed = true;
            (format!("tagged {tag}"), changed("tags", "tag", json!(tag)))
        }
        Deed::Label(label) => {
            let m = world.memory.as_mut().ok_or(no_memory)?;
            if m.label_overrides.get(&label) == Some(&false) {
                return Ok((
                    format!("left {label} off, as you turned it off"),
                    Vec::new(),
                ));
            }
            if m.labels.contains(&label) {
                return Ok((format!("already labelled {label}"), Vec::new()));
            }
            m.hook_labels.push(label.clone());
            m.settle_labels();
            world.memory_changed = true;
            (
                format!("labelled {label}"),
                changed("labels", "label", json!(label)),
            )
        }
    })
}

fn handle(set: &RuleSet, host: &mut dyn Host, event: &Event, zone: &TimeZone) -> Result<Step> {
    let mut world = host.world(event.memory_id.as_deref())?;
    // every rule judges the event against the same snapshot
    let held: Vec<_> = {
        let facts = world.facts(event, zone);
        let judge = Judge::new(set, &facts);
        set.listening(&event.kind)
            .filter(|r| judge.holds(&r.cond))
            .map(|r| (r, judge.captures(r)))
            .collect()
    };
    // Without a memory to keep the record, "once" is once per chain of events.
    let root = match (&world.memory, held.is_empty()) {
        (None, false) => {
            let mut first = event.clone();
            while let Some(parent) = first
                .cause
                .map(|seq| host.event(seq))
                .transpose()?
                .flatten()
            {
                first = parent;
            }
            Some(first.seq)
        }
        _ => None,
    };
    let mut fired = Vec::new();
    for (rule, captures) in held {
        let key = format!("rule:{}/", rule.id);
        let before = match (&world.memory, root) {
            (Some(m), _) => m.runs.keys().any(|k| k.starts_with(&key)),
            (None, Some(root)) => host.acted(&rule.id, root)?,
            (None, None) => false,
        };
        if before {
            continue;
        }
        let mut acted = Vec::new();
        for (n, action) in rule.then.iter().enumerate() {
            let deed = plan(action, &world.facts(event, zone), &captures);
            let (ok, note, emitted) = match apply(deed, &mut world) {
                Ok((note, emitted)) => (true, note, emitted),
                Err(why) => (false, why, Vec::new()),
            };
            if let Some(m) = &mut world.memory {
                let run = Run {
                    at: crate::now_rfc3339(),
                    ok,
                    error: (!ok).then(|| note.clone()),
                };
                m.runs.insert(format!("{key}{}", n + 1), run);
                world.memory_changed = true;
            }
            acted.push(Acted {
                action: action.name.clone(),
                ok,
                note,
                emitted,
            });
            if !ok && !action.keep_going {
                break;
            }
        }
        fired.push(Fired {
            rule: rule.id.clone(),
            acted,
        });
    }
    // the memory is saved before anything hears about it
    host.save(&mut world)?;
    for f in &fired {
        let by = format!("rule:{}", f.rule);
        for (n, a) in f.acted.iter().enumerate() {
            let kind = if a.ok {
                events::ACTION_RAN
            } else {
                events::ACTION_FAILED
            };
            let mut data =
                json!({ "rule": f.rule, "action": a.action, "n": n + 1, "note": a.note });
            if let Some(root) = root {
                data["root"] = json!(root);
            }
            host.emit(event, false, kind, &by, data)?;
            for (kind, data) in &a.emitted {
                if event.depth >= events::MAX_DEPTH {
                    let stopped = json!({ "rule": f.rule, "event": kind });
                    host.emit(event, false, events::RULE_LOOP, &by, stopped)?;
                } else {
                    host.emit(event, true, kind, &by, data.clone())?;
                }
            }
        }
    }
    Ok(Step {
        event: event.clone(),
        fired,
    })
}

struct Live<'a> {
    lib: &'a Library,
    index: &'a Index,
}

impl Live<'_> {
    fn world_of(&self, memory_id: Option<&str>) -> Result<World> {
        let dir = memory_id.and_then(|id| crate::edit::locate(self.lib, self.index, id).ok());
        let (memory, transcript) = match &dir {
            Some(d) => (Some(Library::read_memory(d)?), Library::read_transcript(d)?),
            None => (None, None),
        };
        Ok(World::new(dir, memory, transcript, read_state(self.lib)?))
    }
}

impl Host for Live<'_> {
    fn world(&mut self, memory_id: Option<&str>) -> Result<World> {
        self.world_of(memory_id)
    }

    fn save(&mut self, world: &mut World) -> Result<()> {
        if let (true, Some(dir), Some(m)) = (world.memory_changed, &world.dir, &mut world.memory) {
            crate::pipeline::refresh_outputs(
                self.lib,
                self.index,
                dir,
                m,
                world.transcript.as_ref(),
            )?;
        }
        if world.library_changed {
            write_state(self.lib, &world.library)?;
        }
        Ok(())
    }

    fn event(&self, seq: i64) -> Result<Option<Event>> {
        self.index.event(seq)
    }

    fn acted(&self, rule: &str, root: i64) -> Result<bool> {
        self.index.rule_acted(rule, root)
    }

    fn emit(&mut self, cause: &Event, step: bool, kind: &str, by: &str, data: Value) -> Result<()> {
        let memory_id = cause.memory_id.as_deref();
        if step {
            self.index.emit_from(cause, kind, memory_id, by, data)?;
        } else {
            self.index.note_from(cause, kind, memory_id, by, data)?;
        }
        Ok(())
    }
}

/// Hand every event the rules have not seen to the rules that listen for
/// it, oldest first, until the log is quiet. Returns how many rules fired.
/// An event is handed out once: if Lake stops halfway through one, that
/// event's rules are not run a second time.
pub fn drain(lib: &Library, index: &Index) -> Result<usize> {
    let set = load(lib)?;
    if set.rules.is_empty() {
        index.claim(CONSUMER, index.last_event_seq()?)?;
        return Ok(0);
    }
    for p in set.errors() {
        let rule = p.rule.as_deref().unwrap_or("");
        tracing::warn!("rules: {} {rule} is left out: {}", p.file, p.message);
    }
    let zone = TimeZone::system();
    let mut host = Live { lib, index };
    let mut fired = 0;
    loop {
        let batch = index.events_after(index.cursor(CONSUMER)?, 256)?;
        if batch.is_empty() {
            return Ok(fired);
        }
        for event in batch {
            if !index.claim(CONSUMER, event.seq)? || set.listening(&event.kind).next().is_none() {
                continue;
            }
            match handle(&set, &mut host, &event, &zone) {
                Ok(step) => fired += step.fired.len(),
                Err(e) => tracing::warn!("rules: event {} ({}): {e:#}", event.seq, event.kind),
            }
        }
    }
}

/// One memory's world held in memory, with a log of its own.
struct Paper {
    world: (Option<PathBuf>, Memory, Option<Transcript>),
    library: Map<String, Value>,
    log: Vec<Event>,
    waiting: VecDeque<Event>,
}

impl Host for Paper {
    fn world(&mut self, memory_id: Option<&str>) -> Result<World> {
        let (dir, memory, transcript) = self.world.clone();
        Ok(if memory_id == Some(memory.id.as_str()) {
            World::new(dir, Some(memory), transcript, self.library.clone())
        } else {
            World::new(None, None, None, self.library.clone())
        })
    }

    fn save(&mut self, world: &mut World) -> Result<()> {
        if let Some(m) = &world.memory {
            self.world.1 = m.clone();
        }
        self.library = world.library.clone();
        Ok(())
    }

    fn event(&self, seq: i64) -> Result<Option<Event>> {
        Ok(self.log.iter().find(|e| e.seq == seq).cloned())
    }

    fn acted(&self, rule: &str, root: i64) -> Result<bool> {
        Ok(self
            .log
            .iter()
            .any(|e| e.data["rule"] == rule && e.data["root"] == root))
    }

    fn emit(&mut self, cause: &Event, step: bool, kind: &str, by: &str, data: Value) -> Result<()> {
        let event = Event {
            seq: self.log.len() as i64 + 1,
            at: crate::now_rfc3339(),
            kind: kind.to_string(),
            memory_id: cause.memory_id.clone(),
            by: by.to_string(),
            cause: Some(cause.seq),
            depth: cause.depth + u32::from(step),
            data,
        };
        self.log.push(event.clone());
        if step {
            self.waiting.push_back(event);
        }
        Ok(())
    }
}

/// What the rules would do if `kind` happened to this memory now, as if
/// none had acted on it yet. Nothing is written anywhere.
pub fn test(lib: &Library, index: &Index, memory_id: &str, kind: &str) -> Result<Vec<Step>> {
    let set = load(lib)?;
    let live = Live { lib, index }.world_of(Some(memory_id))?;
    let Some(mut memory) = live.memory else {
        anyhow::bail!("memory {memory_id} not found");
    };
    memory.runs.retain(|key, _| !key.starts_with("rule:"));
    let first = Event {
        seq: 1,
        at: crate::now_rfc3339(),
        kind: kind.to_string(),
        memory_id: Some(memory.id.clone()),
        by: events::BY_LAKE.to_string(),
        cause: None,
        depth: 0,
        data: json!({}),
    };
    let mut paper = Paper {
        world: (live.dir, memory, live.transcript),
        library: live.library,
        log: vec![first.clone()],
        waiting: VecDeque::from([first]),
    };
    let (zone, mut steps) = (TimeZone::system(), Vec::new());
    while let Some(event) = paper.waiting.pop_front() {
        steps.push(handle(&set, &mut paper, &event, &zone)?);
    }
    Ok(steps)
}

/// A rule held against a memory: what it did there, and whether and why its
/// condition holds now.
#[derive(Debug, Serialize)]
pub struct Explained {
    pub rule: String,
    pub on: bool,
    pub holds: bool,
    /// The condition as a tree, a line per part, each marked yes or no.
    pub why: String,
    /// Its actions on this memory: the action and how it went.
    pub ran: Vec<(String, Run)>,
}

/// Why rules did or did not act on a memory. With `only`, that rule; without,
/// every rule that acted on it or whose condition holds for it now.
pub fn explain(
    lib: &Library,
    index: &Index,
    memory_id: &str,
    only: Option<&str>,
) -> Result<Vec<Explained>> {
    let set = load(lib)?;
    if let Some(id) = only.filter(|id| set.rule(id).is_none()) {
        anyhow::bail!("there is no rule {id}; `lake rules` lists them");
    }
    let world = Live { lib, index }.world_of(Some(memory_id))?;
    let Some(memory) = &world.memory else {
        anyhow::bail!("memory {memory_id} not found");
    };
    let event = Event {
        seq: 0,
        at: crate::now_rfc3339(),
        kind: events::MEMORY_READY.to_string(),
        memory_id: Some(memory.id.clone()),
        by: events::BY_LAKE.to_string(),
        cause: None,
        depth: 0,
        data: json!({}),
    };
    let zone = TimeZone::system();
    let facts = world.facts(&event, &zone);
    let judge = Judge::new(&set, &facts);
    let mut out = Vec::new();
    for rule in &set.rules {
        let key = format!("rule:{}/", rule.id);
        let ran: Vec<(String, Run)> = memory
            .runs
            .iter()
            .filter_map(|(k, run)| {
                let n: usize = k.strip_prefix(&key)?.parse().ok()?;
                let action = rule
                    .then
                    .get(n.checked_sub(1)?)
                    .map_or("?", |a| a.name.as_str());
                Some((action.to_string(), run.clone()))
            })
            .collect();
        let holds = judge.holds(&rule.cond);
        if only.map_or(holds || !ran.is_empty(), |id| id == rule.id) {
            out.push(Explained {
                rule: rule.id.clone(),
                on: rule.on,
                holds,
                why: judge.explain(&rule.cond),
                ran,
            });
        }
    }
    Ok(out)
}
