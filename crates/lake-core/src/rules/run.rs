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
use crate::memory::{Added, Memory, Run};
use crate::plugins::{self, Plugin};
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
    /// Run the program behind a plugin's action for the world's memory.
    /// `told` goes to the program with the memory.
    fn program(&mut self, action: &str, told: Value, world: &mut World) -> Result<Did, String>;
    fn lib(&self) -> &Library;
    /// Nothing outside the world in hand may be touched.
    fn dry(&self) -> bool;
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
    Plugin {
        id: String,
        args: Value,
    },
}

fn plan(action: &Action, facts: &Facts, captures: &BTreeMap<String, String>) -> Deed {
    let filled = |pairs: &[(String, super::compile::Arg)]| {
        Value::Object(
            pairs
                .iter()
                .map(|(k, v)| (k.clone(), v.value(facts, captures)))
                .collect(),
        )
    };
    match &action.act {
        Act::Emit { event, data } => Deed::Emit(event.clone(), filled(data)),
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
        Act::Plugin { id, args } => Deed::Plugin {
            id: id.clone(),
            args: filled(args),
        },
    }
}

/// What doing a deed came to.
#[derive(Default)]
struct Did {
    note: String,
    /// What the memory gained. Each addition is logged as `memory.changed`.
    added: Added,
    /// Other events that follow.
    emitted: Vec<(String, Value)>,
}

fn noted(note: String) -> Result<Did, String> {
    Ok(Did {
        note,
        ..Default::default()
    })
}

const NO_MEMORY: &str = "this event is about no memory";

/// Do one of Lake's own actions, or say why it could not be done.
fn apply(deed: Deed, world: &mut World) -> Result<Did, String> {
    match deed {
        Deed::Emit(event, data) => Ok(Did {
            note: format!("emitted {event}"),
            emitted: vec![(event, data)],
            ..Default::default()
        }),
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
            noted(note)
        }
        Deed::State {
            library: false,
            key,
            value,
        } => {
            let m = world.memory.as_mut().ok_or(NO_MEMORY)?;
            let note = format!("set state.{key} to {value}");
            if m.state.get(&key) == Some(&value) {
                return noted(note);
            }
            m.state.insert(key.clone(), value.clone());
            world.memory_changed = true;
            let changed = json!({ "field": "state", "key": key, "value": value });
            Ok(Did {
                note,
                emitted: vec![(events::MEMORY_CHANGED.to_string(), changed)],
                ..Default::default()
            })
        }
        Deed::Tag(tag) => {
            let m = world.memory.as_mut().ok_or(NO_MEMORY)?;
            if tag.is_empty() {
                return Err("the tag came out empty".into());
            }
            if m.tags.contains(&tag) {
                return noted(format!("already tagged {tag}"));
            }
            m.tags.push(tag.clone());
            Ok(Did {
                note: format!("tagged {tag}"),
                added: Added {
                    tags: vec![tag],
                    ..Default::default()
                },
                ..Default::default()
            })
        }
        Deed::Label(label) => {
            let m = world.memory.as_mut().ok_or(NO_MEMORY)?;
            if m.label_overrides.get(&label) == Some(&false) {
                return noted(format!("left {label} off, as you turned it off"));
            }
            if m.labels.contains(&label) {
                return noted(format!("already labelled {label}"));
            }
            m.hook_labels.push(label.clone());
            m.settle_labels();
            Ok(Did {
                note: format!("labelled {label}"),
                added: Added {
                    labels: vec![label],
                    ..Default::default()
                },
                ..Default::default()
            })
        }
        Deed::Plugin { id, .. } => Err(format!("{id} is a plugin's action")),
    }
}

/// The `memory.changed` events that say what a memory gained.
fn changes(added: &Added) -> Vec<(String, Value)> {
    let each = |field: &str, key: &str, items: &[String]| -> Vec<(String, Value)> {
        items
            .iter()
            .map(|item| {
                let data = json!({ "field": field, key: item });
                (events::MEMORY_CHANGED.to_string(), data)
            })
            .collect()
    };
    [
        each("tags", "tag", &added.tags),
        each("labels", "label", &added.labels),
        each("needs", "text", &added.needs),
        each("properties", "name", &added.properties),
    ]
    .concat()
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
        let by = format!("rule:{}", rule.id);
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
            let did = match plan(action, &world.facts(event, zone), &captures) {
                Deed::Plugin { id, args } => {
                    let told = json!({ "args": args, "rule": rule.id, "trigger": event });
                    let inside = match (&world.dir, &mut world.memory) {
                        (Some(dir), Some(m)) => {
                            let ctx = plugins::Ctx {
                                lib: host.lib(),
                                dir,
                                by: &by,
                                dry: host.dry(),
                                told: &told,
                            };
                            plugins::built_in(&id, &args, &ctx, m)
                        }
                        _ => Some(Err(NO_MEMORY.to_string())),
                    };
                    match inside {
                        Some(done) => done.map(|(note, added)| Did {
                            note,
                            added,
                            ..Default::default()
                        }),
                        None => host.program(&id, told, &mut world),
                    }
                }
                deed => apply(deed, &mut world),
            };
            let (ok, note, added, mut emitted) = match did {
                Ok(did) => (true, did.note, did.added, did.emitted),
                Err(why) => (false, why, Added::default(), Vec::new()),
            };
            emitted.extend(changes(&added));
            if let Some(m) = &mut world.memory {
                let run = Run {
                    at: crate::now_rfc3339(),
                    ok,
                    error: (!ok).then(|| note.clone()),
                    added,
                    undone: None,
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
    plugins: Vec<Plugin>,
}

impl<'a> Live<'a> {
    fn new(lib: &'a Library, index: &'a Index) -> Self {
        Live {
            lib,
            index,
            plugins: plugins::load(lib),
        }
    }
}

/// The memory an event is about, as it is on disk, with the library's state.
fn world_of(lib: &Library, index: &Index, memory_id: Option<&str>) -> Result<World> {
    let dir = memory_id.and_then(|id| crate::edit::locate(lib, index, id).ok());
    let (memory, transcript) = match &dir {
        Some(d) => (Some(Library::read_memory(d)?), Library::read_transcript(d)?),
        None => (None, None),
    };
    Ok(World::new(dir, memory, transcript, read_state(lib)?))
}

impl Host for Live<'_> {
    fn world(&mut self, memory_id: Option<&str>) -> Result<World> {
        world_of(self.lib, self.index, memory_id)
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

    fn lib(&self) -> &Library {
        self.lib
    }

    fn dry(&self) -> bool {
        false
    }

    fn program(&mut self, id: &str, told: Value, world: &mut World) -> Result<Did, String> {
        let action = plugins::action(&self.plugins, id)
            .ok_or_else(|| format!("the plugin that offers {id} is not installed any more"))?;
        let (Some(run), Some(dir), Some(m)) = (&action.run, &world.dir, &mut world.memory) else {
            return Err(NO_MEMORY.to_string());
        };
        let seconds = self.lib.config().map_or(60, |c| c.hooks.timeout_seconds);
        let timeout = std::time::Duration::from_secs(seconds);
        let (note, added) = plugins::run_program(self.lib, action, run, told, dir, m, timeout)?;
        Ok(Did {
            note,
            added,
            ..Default::default()
        })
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
    let mut host = Live::new(lib, index);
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
struct Paper<'a> {
    lib: &'a Library,
    world: (Option<PathBuf>, Memory, Option<Transcript>),
    library: Map<String, Value>,
    log: Vec<Event>,
    waiting: VecDeque<Event>,
}

impl Host for Paper<'_> {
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

    fn lib(&self) -> &Library {
        self.lib
    }

    fn dry(&self) -> bool {
        true
    }

    fn program(&mut self, id: &str, _told: Value, _world: &mut World) -> Result<Did, String> {
        noted(format!("run {id} (a plugin's program: not run in a test)"))
    }
}

/// What the rules would do if `kind` happened to this memory now, as if
/// none had acted on it yet. Nothing is written anywhere.
pub fn test(lib: &Library, index: &Index, memory_id: &str, kind: &str) -> Result<Vec<Step>> {
    let set = load(lib)?;
    let live = world_of(lib, index, Some(memory_id))?;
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
        lib,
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
    let world = world_of(lib, index, Some(memory_id))?;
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

/// Take back what a rule added to a memory: its tags, labels, properties and
/// Needs-you items, and what its plugins did elsewhere, where they say how.
/// The rule has still acted on the memory and does not act on it again.
pub fn undo(lib: &Library, index: &Index, memory_id: &str, rule: &str) -> Result<Memory> {
    let mut world = world_of(lib, index, Some(memory_id))?;
    let (Some(dir), Some(m)) = (world.dir.take(), world.memory.take()) else {
        anyhow::bail!("memory {memory_id} not found");
    };
    let mut m = m;
    let key = format!("rule:{rule}/");
    let open: Vec<String> = m
        .runs
        .iter()
        .filter(|(k, run)| k.starts_with(&key) && run.undone.is_none() && !run.added.is_empty())
        .map(|(k, _)| k.clone())
        .collect();
    if open.is_empty() {
        anyhow::bail!("{rule} added nothing to this memory that is still there to take back");
    }
    let set = load(lib)?;
    let all = plugins::load(lib);
    let seconds = lib.config()?.hooks.timeout_seconds;
    for k in open {
        let added = std::mem::take(&mut m.runs.get_mut(&k).expect("listed above").added);
        // what the plugin did outside Lake first: if that fails, nothing is taken back
        if let Some(token) = &added.undo {
            let n: usize = k[key.len()..].parse().unwrap_or(0);
            let name = set.rule(rule).and_then(|r| r.then.get(n.wrapping_sub(1)));
            let action = name.and_then(|a| plugins::action(&all, &a.name));
            if let Some((action, program)) = action.and_then(|a| Some((a, a.undo.as_ref()?))) {
                let told = json!({ "undo": token, "rule": rule });
                let timeout = std::time::Duration::from_secs(seconds);
                if let Err(why) =
                    plugins::run_program(lib, action, program, told, &dir, &mut m, timeout)
                {
                    m.runs.get_mut(&k).expect("listed above").added = added;
                    anyhow::bail!("{} could not take it back: {why}", action.id);
                }
            }
        }
        m.tags.retain(|t| !added.tags.contains(t));
        m.hook_labels.retain(|l| !added.labels.contains(l));
        m.needs.retain(|n| !added.needs.contains(&n.text));
        plugins::remove_lines(lib, &added.notes);
        m.extra.retain(|name, _| !added.properties.contains(name));
        m.runs.get_mut(&k).expect("listed above").undone = Some(crate::now_rfc3339());
    }
    m.settle_labels();
    crate::pipeline::refresh_outputs(lib, index, &dir, &mut m, world.transcript.as_ref())?;
    let data = json!({ "field": "undo", "rule": rule });
    index.emit(events::MEMORY_CHANGED, Some(&m.id), events::BY_USER, data)?;
    if super::settle(lib, index) {
        m = Library::read_memory(&dir)?;
    }
    Ok(m)
}
