//! Acting: take an event, let every rule that listens judge the same
//! snapshot, do what the ones that hold ask, and record it. The same code
//! runs for real off the log (`drain`) and on paper for `lake rules test`.
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use anyhow::{Context, Result};
use jiff::tz::TimeZone;
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::compile::{Act, Action, Arg, Piece, Rule, RuleSet};
use super::eval::{Facts, Judge};
use super::made::{self, Made};
use super::{load, read_state, write_state, CONSUMER};
use crate::connections;
use crate::events::{self, Event};
use crate::index::Index;
use crate::library::Library;
use crate::memory::{
    Added, Ask, Memory, Need, Run, DECLINED, DONE, FAILED, QUEUED, STARTED, UNKNOWN, WAITING,
};
use crate::plugins::{self, Plugin, Reach};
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
    /// For a step of a rule that names results: `done`, `failed`, …
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The name its result goes by, and the result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub made: Option<Made>,
    /// On paper: the result is the one a real run made at this time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reused: Option<String>,
    /// For a step that sends something out: the exact values.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<made::Field>,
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
    /// What the steps so far of the rule being run made, by name.
    made: BTreeMap<String, Made>,
    /// On paper: what the rules really did to this memory before.
    kept: BTreeMap<String, Run>,
    /// Why the connection the last step used stopped it, and which one.
    stopped: Option<(String, String)>,
    /// The person's note about themselves (`{{ about_me }}`).
    about_me: String,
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
            made: BTreeMap::new(),
            kept: BTreeMap::new(),
            stopped: None,
            about_me: String::new(),
        }
    }

    fn facts<'a>(&'a self, event: &'a Event, zone: &'a TimeZone) -> Facts<'a> {
        Facts {
            event,
            memory: self.memory.as_ref(),
            text: &self.text,
            library: &self.library,
            zone,
            made: &self.made,
            about_me: &self.about_me,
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
    /// Do an action of a connection for a rule (docs/CONNECTIONS.md).
    fn connection(
        &mut self,
        action: &str,
        input: &Value,
        who: connections::For,
    ) -> Result<connections::Output, connections::Stop>;
    /// The exact values an action of a connection would send.
    fn proposal(
        &mut self,
        action: &str,
        input: &Value,
        who: connections::For,
    ) -> Result<Vec<made::Field>, connections::Stop>;
    fn lib(&self) -> &Library;
    /// A step that takes minutes is left for the background (`work`).
    fn defers(&self) -> bool {
        false
    }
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
    Title(String),
    Add {
        title: String,
        text: String,
        by: Option<String>,
    },
    Plugin {
        id: String,
        args: Value,
    },
}

/// The longest title a rule may set, in characters.
const TITLE_MAX: usize = 120;

/// A title: the first line that says something, without Markdown's heading
/// marks, cut at a word when it runs long.
fn one_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or_default().trim_start_matches('#').trim();
    if line.chars().count() <= TITLE_MAX {
        return line.to_string();
    }
    let cut: String = line.chars().take(TITLE_MAX).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end_matches([',', ';', ':', '.']))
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
        Act::SetTitle(title) => Deed::Title(one_line(&title.render(facts, captures))),
        Act::AddToMemory { title, text, by } => Deed::Add {
            by: by.clone(),
            title: one_line(
                &title
                    .as_ref()
                    .map_or(String::new(), |t| t.render(facts, captures)),
            ),
            text: text.render(facts, captures).trim().to_string(),
        },
        Act::Plugin { id, args } => Deed::Plugin {
            id: id.clone(),
            args: filled(args),
        },
    }
}

/// What doing a deed came to.
#[derive(Default)]
struct Did {
    /// Set when what it made is kept but the step still counts as failed.
    fail: Option<String>,
    note: String,
    /// What the memory gained. Each addition is logged as `memory.changed`.
    added: Added,
    /// Other events that follow.
    emitted: Vec<(String, Value)>,
    /// What it made, for the steps after it.
    made: Option<Made>,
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
        Deed::Title(title) => {
            let m = world.memory.as_mut().ok_or(NO_MEMORY)?;
            if title.is_empty() {
                return Err("the title came out empty".into());
            }
            if m.title_by.as_deref() == Some("user") {
                return noted("left the title as you wrote it".into());
            }
            if m.title == title {
                return noted("the title is already that".into());
            }
            let was = crate::memory::TitleWas {
                was: std::mem::replace(&mut m.title, title.clone()),
                was_by: m.title_by.replace("rule".into()),
                set: title.clone(),
            };
            world.memory_changed = true;
            Ok(Did {
                note: format!("titled it {title}"),
                added: Added {
                    title: Some(was),
                    ..Default::default()
                },
                ..Default::default()
            })
        }
        Deed::Add { title, text, by } => {
            let m = world.memory.as_mut().ok_or(NO_MEMORY)?;
            if text.is_empty() {
                return Err("there was nothing to add: the text came out empty".into());
            }
            let named = match title.is_empty() {
                true => "a text".to_string(),
                false => title.clone(),
            };
            if m.additions.iter().any(|a| a.text == text) {
                return noted(format!("{named} is already in the memory"));
            }
            let id = ulid::Ulid::generate().to_string();
            m.additions.push(crate::memory::Addition {
                id: id.clone(),
                title,
                text,
                at: crate::now_rfc3339(),
                by: by.clone(),
            });
            world.memory_changed = true;
            // "added by Claude: Powder skis", so two services' answers can be told apart
            let who = match by.as_deref() {
                Some("claude") => " by Claude",
                Some("chatgpt") => " by ChatGPT",
                _ => "",
            };
            Ok(Did {
                note: match who {
                    "" => format!("added {named} to the memory"),
                    who => format!("added{who}: {named}"),
                },
                added: Added {
                    additions: vec![id],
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
        each("additions", "id", &added.additions),
        match &added.title {
            Some(t) => vec![(
                events::MEMORY_CHANGED.to_string(),
                json!({ "field": "title", "title": t.set }),
            )],
            None => Vec::new(),
        },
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
        let before = match (&world.memory, root) {
            (Some(m), _) => m.runs.keys().any(|k| k.starts_with(&key)),
            (None, Some(root)) => host.acted(&rule.id, root)?,
            (None, None) => false,
        };
        if before {
            continue;
        }
        let acted = if rule.stepped() {
            advance(host, &mut world, rule, 0, None, event, zone, &captures)?
        } else {
            let mut acted = Vec::new();
            for (n, action) in rule.then.iter().enumerate() {
                let did = perform(host, &mut world, rule, action, None, event, zone, &captures);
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
                        ..Default::default()
                    };
                    m.runs.insert(format!("{key}{}", n + 1), run);
                    world.memory_changed = true;
                }
                acted.push(Acted {
                    action: action.name.clone(),
                    ok,
                    note,
                    emitted,
                    state: None,
                    into: None,
                    made: None,
                    reused: None,
                    values: Vec::new(),
                });
                if !ok && !action.keep_going {
                    break;
                }
            }
            acted.into_iter().enumerate().collect()
        };
        fired.push((rule.id.clone(), acted));
    }
    // the memory is saved before anything hears about it
    host.save(&mut world)?;
    for (rule, acted) in &fired {
        announce(host, event, rule, acted, root)?;
    }
    let fired = fired
        .into_iter()
        .map(|(rule, acted)| Fired {
            rule,
            acted: acted.into_iter().map(|(_, a)| a).collect(),
        })
        .collect();
    Ok(Step {
        event: event.clone(),
        fired,
    })
}

/// Write down in the log how each step went, and the events that follow.
fn announce(
    host: &mut dyn Host,
    event: &Event,
    rule: &str,
    acted: &[(usize, Acted)],
    root: Option<i64>,
) -> Result<()> {
    let by = format!("rule:{rule}");
    for (n, a) in acted {
        let kind = match (a.ok, a.state.as_deref()) {
            (true, _) => events::ACTION_RAN,
            (false, Some(UNKNOWN | WAITING | QUEUED)) => events::ACTION_WAITING,
            (false, _) => events::ACTION_FAILED,
        };
        let mut data = json!({ "rule": rule, "action": a.action, "n": n + 1, "note": a.note });
        if let Some(root) = root {
            data["root"] = json!(root);
        }
        if let Some(state) = &a.state {
            data["state"] = json!(state);
        }
        if let Some(into) = &a.into {
            data["into"] = json!(into);
        }
        host.emit(event, false, kind, &by, data)?;
        for (kind, data) in &a.emitted {
            if event.depth >= events::MAX_DEPTH {
                let stopped = json!({ "rule": rule, "event": kind });
                host.emit(event, false, events::RULE_LOOP, &by, stopped)?;
            } else {
                host.emit(event, true, kind, &by, data.clone())?;
            }
        }
    }
    Ok(())
}

/// The values a step that reaches outside Lake would send, in the order
/// the rule wrote them.
fn propose(
    host: &mut dyn Host,
    world: &mut World,
    rule: &Rule,
    action: &Action,
    event: &Event,
    zone: &TimeZone,
    captures: &BTreeMap<String, String>,
) -> Result<Vec<made::Field>, String> {
    match plan(action, &world.facts(event, zone), captures) {
        Deed::Plugin { id, args } if connections::action(&id).is_some() => {
            let memory = world.memory.as_ref().map(|m| m.id.clone());
            let who = connections::For {
                rule: Some(&rule.id),
                memory: memory.as_deref(),
                plugin: None,
            };
            host.proposal(&id, &args, who)
                .map_err(|stop| stopped(world, &id, stop))
        }
        Deed::Plugin { args, .. } => Ok(connections::fields_of(&args)),
        _ => Ok(Vec::new()),
    }
}

/// Keep why a connection stopped a step for the card in Needs you.
fn stopped(world: &mut World, action: &str, stop: connections::Stop) -> String {
    if let (Some((c, _)), true) = (
        connections::action(action),
        stop.kind != connections::StopKind::Failed,
    ) {
        world.stopped = Some((stop.ask().to_string(), c.declaration().id));
    }
    stop.message
}

/// Do one action of a rule for the world in hand. `values` stand in for
/// what the rule would hand it: what the person saw and said yes to.
#[allow(clippy::too_many_arguments)]
fn perform(
    host: &mut dyn Host,
    world: &mut World,
    rule: &Rule,
    action: &Action,
    values: Option<&[made::Field]>,
    event: &Event,
    zone: &TimeZone,
    captures: &BTreeMap<String, String>,
) -> Result<Did, String> {
    let by = format!("rule:{}", rule.id);
    match plan(action, &world.facts(event, zone), captures) {
        Deed::Plugin { id, args } => {
            let args = match values {
                Some(values) => Value::Object(
                    values
                        .iter()
                        .map(|f| (f.key.clone().unwrap_or(f.name.clone()), f.value.clone()))
                        .collect(),
                ),
                None => args,
            };
            if let Some((_, info)) = connections::action(&id) {
                let mut args = args;
                // a prompt that names nothing of the memory gets what was said
                let named = match &action.act {
                    Act::Plugin { args, .. } => args.iter().any(|(k, a)| {
                        k == "prompt"
                            && matches!(a, Arg::Template(t) if t.0.iter().any(|p| !matches!(p, Piece::Text(_))))
                    }),
                    _ => true,
                };
                if let (false, true, Some(args)) = (
                    named,
                    info.makes == Some(connections::Makes::Document),
                    args.as_object_mut(),
                ) {
                    args.entry("said").or_insert_with(|| json!(world.text));
                }
                let memory = world.memory.as_ref().map(|m| m.id.clone());
                let who = connections::For {
                    rule: Some(&rule.id),
                    memory: memory.as_deref(),
                    plugin: None,
                };
                let out = host
                    .connection(&id, &args, who)
                    .map_err(|stop| stopped(world, &id, stop))?;
                let mut made = out.made;
                if let (Some(Made::Document(d)), Some(m)) = (&mut made, &world.memory) {
                    if d.title.is_empty() {
                        d.title = m.title.clone();
                    }
                }
                return Ok(Did {
                    note: out.note,
                    added: Added {
                        undo: out.receipt,
                        ..Default::default()
                    },
                    made,
                    fail: out.fail,
                    ..Default::default()
                });
            }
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
                Some(done) => done.and_then(|(note, added, result)| {
                    Ok(Did {
                        note,
                        added,
                        made: result.as_ref().map(Made::from_program).transpose()?,
                        ..Default::default()
                    })
                }),
                None => host.program(&id, told, world),
            }
        }
        deed => apply(deed, world),
    }
}

/// Whether doing an action a second time changes nothing more: Lake's own
/// actions, which only ever add what is not there. Anything that runs a
/// program is not, so a run that stopped in the middle of one is never
/// repeated without the person.
fn repeatable(action: &Action) -> bool {
    match &action.act {
        Act::Plugin { id, .. } => match connections::action(id) {
            Some((_, info)) => info.again,
            None => id == "needs-you.add",
        },
        _ => true,
    }
}

/// Put a step that needs the person in Needs you.
fn ask(m: &mut Memory, rule: &Rule, step: usize, kind: &str, text: String) {
    ask_about(m, rule, step, kind, text, None)
}

fn ask_about(
    m: &mut Memory,
    rule: &Rule,
    step: usize,
    kind: &str,
    text: String,
    reach: Option<&str>,
) {
    let same = |n: &Need| {
        n.ask
            .as_ref()
            .is_some_and(|a| a.rule == rule.id && a.step == step)
    };
    m.needs.retain(|n| !same(n));
    m.done.remove(text.trim());
    m.needs.push(Need {
        text,
        by: format!("rule:{}", rule.id),
        at: crate::now_rfc3339(),
        ask: Some(Ask {
            kind: kind.to_string(),
            rule: rule.id.clone(),
            step,
            reach: reach.map(str::to_string),
            connection: None,
        }),
    });
}

/// Run a rule's steps from step `from` (counted from 0) to its end or to
/// the first that stops it. Each step's result is a file in the memory's
/// folder and its state is in the memory before the next step starts, so
/// a run that is cut short continues where it was (`resume`).
#[allow(clippy::too_many_arguments)]
fn advance(
    host: &mut dyn Host,
    world: &mut World,
    rule: &Rule,
    from: usize,
    approved: Option<usize>,
    event: &Event,
    zone: &TimeZone,
    captures: &BTreeMap<String, String>,
) -> Result<Vec<(usize, Acted)>> {
    let key = |n: usize| format!("rule:{}/{}", rule.id, n + 1);
    // what the steps above made, as the files say now
    world.made.clear();
    for (n, action) in rule.then.iter().enumerate().take(from) {
        let rel = world
            .memory
            .as_ref()
            .and_then(|m| m.runs.get(&key(n))?.result.clone());
        if let (Some(name), Some(dir), Some(rel)) = (&action.into, &world.dir, rel) {
            match made::read(dir, &rel) {
                Ok(made) => drop(world.made.insert(name.clone(), made)),
                Err(e) => tracing::warn!("rules: {}: {e:#}", rule.id),
            }
        }
    }
    let mut acted = Vec::new();
    for (n, action) in rule.then.iter().enumerate().skip(from) {
        // a step that reaches outside Lake: the exact values, on file
        // before anything is sent
        let reach = plugins::reach(&action.name);
        let yes = approved == Some(n);
        let mut values_rel = None;
        let listed: Result<Option<Vec<made::Field>>, String> = if reach == Reach::Inside {
            Ok(None)
        } else if yes {
            // what the person saw, and may have changed
            let rel = world
                .memory
                .as_ref()
                .and_then(|m| m.runs.get(&key(n))?.values.clone());
            values_rel = rel.clone();
            match (&world.dir, rel) {
                (Some(dir), Some(rel)) => made::read_fields(dir, &rel)
                    .map(Some)
                    .map_err(|e| format!("the values it was to send cannot be read: {e:#}")),
                _ => Err("the values it was to send are gone".to_string()),
            }
        } else {
            let fields = propose(host, world, rule, action, event, zone, captures);
            match (&world.dir, fields) {
                (_, Err(why)) => Err(why),
                (Some(dir), Ok(fields)) if !host.dry() => {
                    let rel = made::values_path(&rule.id, n + 1);
                    let fields_made = Made::Fields {
                        fields: fields.clone(),
                    };
                    values_rel = Some(rel.clone());
                    made::save(dir, &rel, &fields_made)
                        .map(|()| Some(fields))
                        .map_err(|e| format!("{e:#}"))
                }
                (_, Ok(fields)) => Ok(Some(fields)),
            }
        };
        let asks = action.ask_first
            && !yes
            && !host.dry()
            && !host
                .lib()
                .config()
                .is_ok_and(|c| c.rules.ask_off.contains(&format!("{}/{}", rule.id, n + 1)));
        if let (true, Ok(Some(fields)), Some(m)) = (asks, &listed, &mut world.memory) {
            let note = "waits for your yes before it sends".to_string();
            let waiting = Run {
                at: crate::now_rfc3339(),
                state: Some(WAITING.to_string()),
                event: Some(event.seq),
                steps: Some(rule.steps()),
                values: values_rel.clone(),
                added: Added {
                    files: values_rel.into_iter().collect(),
                    ..Default::default()
                },
                ..Default::default()
            };
            m.runs.insert(key(n), waiting);
            let text = format!(
                "{} is ready to send step {} ({}). Check what it sends first",
                rule.title,
                n + 1,
                action.name
            );
            ask_about(m, rule, n + 1, "approve", text, reach.name());
            world.memory_changed = true;
            host.save(world)?;
            acted.push((
                n,
                Acted {
                    action: action.name.clone(),
                    ok: false,
                    note,
                    emitted: Vec::new(),
                    state: Some(WAITING.to_string()),
                    into: action.into.clone(),
                    made: None,
                    reused: None,
                    values: fields.clone(),
                },
            ));
            break;
        }
        let sent = listed.as_ref().ok().cloned().flatten().unwrap_or_default();
        let slow = connections::action(&action.name).is_some_and(|(_, info)| info.slow);
        if let (true, false, Some(m)) = (slow, host.dry(), &mut world.memory) {
            // minutes of work. On file first, so a run that Lake's quitting
            // cuts short here is picked up again
            let queued = Run {
                at: crate::now_rfc3339(),
                state: Some(QUEUED.to_string()),
                event: Some(event.seq),
                steps: Some(rule.steps()),
                ..Default::default()
            };
            m.runs.insert(key(n), queued);
            world.memory_changed = true;
            host.save(world)?;
        }
        if slow && host.defers() {
            // left for the background, so nothing waits on it
            let note = "runs in the background".to_string();
            acted.push((
                n,
                Acted {
                    action: action.name.clone(),
                    ok: false,
                    note,
                    emitted: Vec::new(),
                    state: Some(QUEUED.to_string()),
                    into: action.into.clone(),
                    made: None,
                    reused: None,
                    values: Vec::new(),
                },
            ));
            queue::woken();
            break;
        }
        if !repeatable(action) && !host.dry() {
            // on disk before the program starts: if Lake stops now, nobody
            // can tell whether it ran
            if let Some(m) = &mut world.memory {
                let started = Run {
                    at: crate::now_rfc3339(),
                    state: Some(STARTED.to_string()),
                    event: Some(event.seq),
                    steps: Some(rule.steps()),
                    values: values_rel.clone(),
                    ..Default::default()
                };
                m.runs.insert(key(n), started);
                world.memory_changed = true;
                host.save(world)?;
            }
        }
        let mut reused = None;
        let did = listed
            .and_then(|values| {
                let values = values.as_deref();
                let did = perform(host, world, rule, action, values, event, zone, captures);
                if let (true, false, Some(id)) = (
                    slow,
                    host.dry(),
                    world.memory.as_ref().map(|m| m.id.clone()),
                ) {
                    // minutes went by: what the person changed meanwhile stands
                    if let Ok(fresh) = host.world(Some(&id)) {
                        world.dir = fresh.dir;
                        world.memory = fresh.memory;
                        world.transcript = fresh.transcript;
                        world.text = fresh.text;
                        world.library = fresh.library;
                    }
                }
                did
            })
            .and_then(|mut did| {
                let Some(name) = &action.into else {
                    return Ok((did, None));
                };
                if host.dry() && did.made.is_none() {
                    // on paper nothing is run: the last real result stands in
                    let last = world.kept.get(&key(n)).and_then(|run| {
                        let made = made::read(world.dir.as_ref()?, run.result.as_ref()?).ok()?;
                        Some((made, run.at.clone()))
                    });
                    let (made, at) = last.unzip();
                    reused = at;
                    did.made = made.or_else(|| {
                        Some(Made::Document(made::Document {
                            body: format!("({name}: made when the rule really runs)"),
                            ..Default::default()
                        }))
                    });
                }
                let made = did
                    .made
                    .take()
                    .ok_or_else(|| format!("it made nothing to call {name}"))?;
                if host.dry() {
                    return Ok((did, Some((made, None))));
                }
                let dir = world.dir.as_ref().ok_or(NO_MEMORY)?;
                let rel = made::path_of(&rule.id, n + 1, name, &made);
                let wrote = made::write(dir, &rel, &made, None).map_err(|e| format!("{e:#}"))?;
                Ok((did, Some((made, Some((rel, wrote))))))
            });
        let mut run = Run {
            at: crate::now_rfc3339(),
            event: Some(event.seq),
            steps: Some(rule.steps()),
            values: values_rel.clone(),
            ..Default::default()
        };
        let (note, mut emitted, result) = match did {
            Ok((did, result)) => {
                run.added = did.added;
                match did.fail {
                    // what it made is kept, and the step still stops the rule
                    Some(why) => {
                        run.error = Some(why.clone());
                        run.state = Some(FAILED.to_string());
                        (why, did.emitted, result)
                    }
                    None => {
                        run.ok = true;
                        run.state = Some(DONE.to_string());
                        (did.note, did.emitted, result)
                    }
                }
            }
            Err(why) => {
                run.error = Some(why.clone());
                run.state = Some(FAILED.to_string());
                (why, Vec::new(), None)
            }
        };
        let mut shown = None;
        if let (Some(name), Some((made, file))) = (&action.into, result) {
            let mut made = made;
            if let Some((rel, wrote)) = file {
                if wrote.kept {
                    // the person's file stands, and is what later steps read
                    if let (Some(m), Some(dir)) = (&mut world.memory, &world.dir) {
                        let text = format!(
                            "{} made {name} again, but you had changed it. Yours is kept and used; the new one is beside it in {}",
                            rule.title, wrote.rel
                        );
                        ask(m, rule, n + 1, "edited", text);
                        made = made::read(dir, &rel).unwrap_or(made);
                    }
                } else {
                    run.result_sha256 = Some(wrote.sha256);
                    run.added.files.push(rel.clone());
                }
                run.result = Some(rel);
            }
            world.made.insert(name.clone(), made.clone());
            shown = Some(made);
        }
        emitted.extend(changes(&run.added));
        run.added.files.extend(values_rel);
        let ok = run.ok;
        if let Some(m) = &mut world.memory {
            if !ok && !host.dry() {
                let text = format!("{} stopped at step {}: {note}", rule.title, n + 1);
                let (kind, connection) = world.stopped.take().unzip();
                ask(m, rule, n + 1, kind.as_deref().unwrap_or(FAILED), text);
                if let Some(ask) = m.needs.last_mut().and_then(|n| n.ask.as_mut()) {
                    ask.connection = connection;
                }
            }
            m.runs.insert(key(n), run.clone());
            world.memory_changed = true;
        }
        if !host.dry() {
            host.save(world)?;
        }
        acted.push((
            n,
            Acted {
                action: action.name.clone(),
                ok,
                note,
                emitted,
                state: run.state,
                into: action.into.clone(),
                made: shown,
                reused,
                values: sent,
            },
        ));
        if !ok && !action.keep_going {
            break;
        }
    }
    world.made.clear();
    Ok(acted)
}

struct Live<'a> {
    lib: &'a Library,
    index: &'a Index,
    plugins: Vec<Plugin>,
    /// This is the background: slow steps are run here, not put off.
    background: bool,
}

impl<'a> Live<'a> {
    fn new(lib: &'a Library, index: &'a Index) -> Self {
        Live {
            lib,
            index,
            plugins: plugins::load(lib),
            background: false,
        }
    }
}

/// Where steps that take minutes go when the app does not want to wait.
pub mod queue {
    use std::sync::Mutex;

    type Wake = Box<dyn Fn() + Send + Sync>;
    static WAKE: Mutex<Option<Wake>> = Mutex::new(None);

    /// From now on a step that takes minutes (asking Claude) is not run
    /// where its rule fired: it is marked `queued` and `wake` is called.
    /// Whoever asks for this runs `rules::work` when woken, off the thread
    /// people wait on. Without it such steps run in place, as in `lake`.
    pub fn put_off(wake: impl Fn() + Send + Sync + 'static) {
        *WAKE.lock().unwrap() = Some(Box::new(wake));
    }

    pub(super) fn on() -> bool {
        WAKE.lock().unwrap().is_some()
    }

    pub(super) fn woken() {
        if let Some(wake) = WAKE.lock().unwrap().as_ref() {
            wake();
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
    let mut world = World::new(dir, memory, transcript, read_state(lib)?);
    world.about_me = about_me(lib);
    Ok(world)
}

/// What the person wrote about themselves for their prompts.
fn about_me(lib: &Library) -> String {
    let note = crate::library::read_to_string(&lib.root.join("about-me.md")).unwrap_or_default();
    note.trim().to_string()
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
        if cause.seq <= 0 {
            // a run continued after its first event left the log
            self.index.emit(kind, memory_id, by, data)?;
        } else if step {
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

    fn defers(&self) -> bool {
        !self.background && queue::on()
    }

    fn connection(
        &mut self,
        action: &str,
        input: &Value,
        who: connections::For,
    ) -> Result<connections::Output, connections::Stop> {
        connections::call(self.lib, Some(self.index), who, action, input)
    }

    fn proposal(
        &mut self,
        action: &str,
        input: &Value,
        who: connections::For,
    ) -> Result<Vec<made::Field>, connections::Stop> {
        connections::propose(self.lib, Some(self.index), who, action, input)
    }

    fn program(&mut self, id: &str, told: Value, world: &mut World) -> Result<Did, String> {
        let action = plugins::action(&self.plugins, id)
            .ok_or_else(|| format!("the plugin that offers {id} is not installed any more"))?;
        let (Some(run), Some(dir), Some(m)) = (&action.run, &world.dir, &mut world.memory) else {
            return Err(NO_MEMORY.to_string());
        };
        let seconds = self.lib.config().map_or(60, |c| c.hooks.timeout_seconds);
        let timeout = std::time::Duration::from_secs(seconds);
        let (note, added, result) =
            plugins::run_program(self.lib, action, run, told, dir, m, timeout)?;
        Ok(Did {
            note,
            added,
            made: result.as_ref().map(Made::from_program).transpose()?,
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
    kept: BTreeMap<String, Run>,
}

impl Host for Paper<'_> {
    fn world(&mut self, memory_id: Option<&str>) -> Result<World> {
        let (dir, memory, transcript) = self.world.clone();
        let mut world = if memory_id == Some(memory.id.as_str()) {
            let mut world = World::new(dir, Some(memory), transcript, self.library.clone());
            world.kept = self.kept.clone();
            world
        } else {
            World::new(None, None, None, self.library.clone())
        };
        world.about_me = about_me(self.lib);
        Ok(world)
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

    fn connection(
        &mut self,
        action: &str,
        _input: &Value,
        _who: connections::For,
    ) -> Result<connections::Output, connections::Stop> {
        Ok(connections::Output {
            note: format!("use {action} (a connection: nothing is sent in a test)"),
            ..Default::default()
        })
    }

    fn proposal(
        &mut self,
        _action: &str,
        input: &Value,
        _who: connections::For,
    ) -> Result<Vec<made::Field>, connections::Stop> {
        Ok(connections::on_paper(input))
    }

    fn program(&mut self, id: &str, _told: Value, _world: &mut World) -> Result<Did, String> {
        noted(format!("run {id} (a plugin's program: not run in a test)"))
    }
}

/// One rule tried on a memory.
#[derive(Debug, Serialize)]
pub struct Tried {
    /// Whether the rule's condition holds for this memory. The steps are
    /// tried either way, so a rule can be tried on any memory.
    pub holds: bool,
    pub steps: Vec<Acted>,
}

/// Try one rule on a memory, on paper: what each step would make and what
/// a step that reaches outside would send. Nothing is sent, asked or
/// written. A step that would call a service shows the result its last
/// real run on this memory made, if there was one.
pub fn try_rule(lib: &Library, index: &Index, memory_id: &str, rule_id: &str) -> Result<Tried> {
    let (set, mut paper, first) = paper(lib, index, memory_id, events::MEMORY_READY)?;
    let rule = set
        .rule(rule_id)
        .with_context(|| format!("there is no rule {rule_id}; `lake rules` lists them"))?;
    let zone = TimeZone::system();
    let mut world = paper.world(Some(memory_id))?;
    let (holds, captures) = {
        let facts = world.facts(&first, &zone);
        let judge = Judge::new(&set, &facts);
        (judge.holds(&rule.cond), judge.captures(rule))
    };
    let acted = advance(
        &mut paper, &mut world, rule, 0, None, &first, &zone, &captures,
    )?;
    Ok(Tried {
        holds,
        steps: acted.into_iter().map(|(_, acted)| acted).collect(),
    })
}

/// What the rules would do if `kind` happened to this memory now, as if
/// none had acted on it yet. Nothing is written anywhere.
pub fn test(lib: &Library, index: &Index, memory_id: &str, kind: &str) -> Result<Vec<Step>> {
    let (set, mut paper, first) = paper(lib, index, memory_id, kind)?;
    paper.waiting.push_back(first);
    let (zone, mut steps) = (TimeZone::system(), Vec::new());
    while let Some(event) = paper.waiting.pop_front() {
        steps.push(handle(&set, &mut paper, &event, &zone)?);
    }
    Ok(steps)
}

/// A memory as if no rule had acted on it yet, and the event to try on it.
fn paper<'a>(
    lib: &'a Library,
    index: &Index,
    memory_id: &str,
    kind: &str,
) -> Result<(std::sync::Arc<RuleSet>, Paper<'a>, Event)> {
    let set = load(lib)?;
    let live = world_of(lib, index, Some(memory_id))?;
    let Some(mut memory) = live.memory else {
        anyhow::bail!("memory {memory_id} not found");
    };
    let kept: BTreeMap<String, Run> = memory
        .runs
        .iter()
        .filter(|(key, _)| key.starts_with("rule:"))
        .map(|(key, run)| (key.clone(), run.clone()))
        .collect();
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
    let paper = Paper {
        lib,
        world: (live.dir, memory, live.transcript),
        library: live.library,
        log: vec![first.clone()],
        waiting: VecDeque::new(),
        kept,
    };
    Ok((set, paper, first))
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

/// Take back what the ledger entries `keys` of a rule added: tags, labels,
/// properties, Needs-you items, note lines, result files the person has
/// not changed, and what its plugins did elsewhere, where they say how.
fn take_back(
    lib: &Library,
    index: &Index,
    set: &RuleSet,
    dir: &std::path::Path,
    m: &mut Memory,
    rule: &str,
    keys: Vec<String>,
) -> Result<()> {
    let key = format!("rule:{rule}/");
    let all = plugins::load(lib);
    let seconds = lib.config()?.hooks.timeout_seconds;
    for k in keys {
        let added = std::mem::take(&mut m.runs.get_mut(&k).expect("listed by the caller").added);
        // what the plugin did outside Lake first: if that fails, nothing is taken back
        if let Some(token) = &added.undo {
            let n: usize = k[key.len()..].parse().unwrap_or(0);
            let name = set.rule(rule).and_then(|r| r.then.get(n.wrapping_sub(1)));
            if let Some(step) = name.filter(|a| connections::action(&a.name).is_some()) {
                let who = connections::For {
                    rule: Some(rule),
                    memory: Some(&m.id),
                    plugin: None,
                };
                if let Err(stop) = connections::undo(lib, Some(index), who, &step.name, token) {
                    m.runs.get_mut(&k).expect("listed by the caller").added = added;
                    anyhow::bail!("{} could not take it back: {}", step.name, stop.message);
                }
            }
            let action = name.and_then(|a| plugins::action(&all, &a.name));
            if let Some((action, program)) = action.and_then(|a| Some((a, a.undo.as_ref()?))) {
                let told = json!({ "undo": token, "rule": rule });
                let timeout = std::time::Duration::from_secs(seconds);
                if let Err(why) = plugins::run_program(lib, action, program, told, dir, m, timeout)
                {
                    m.runs.get_mut(&k).expect("listed by the caller").added = added;
                    anyhow::bail!("{} could not take it back: {why}", action.id);
                }
            }
        }
        m.tags.retain(|t| !added.tags.contains(t));
        m.hook_labels.retain(|l| !added.labels.contains(l));
        m.needs.retain(|n| !added.needs.contains(&n.text));
        plugins::remove_lines(lib, &added.notes);
        m.extra.retain(|name, _| !added.properties.contains(name));
        m.additions.retain(|a| !added.additions.contains(&a.id));
        // the old title comes back unless the title was changed since
        if let Some(t) = added.title.as_ref().filter(|t| m.title == t.set) {
            if m.title_by.as_deref() == Some("rule") {
                m.title = t.was.clone();
                m.title_by = t.was_by.clone();
            }
        }
        let run = m.runs.get_mut(&k).expect("listed by the caller");
        for rel in &added.files {
            if run.values.as_ref() == Some(rel) {
                made::remove_record(dir, rel);
            } else if run.result.as_ref() == Some(rel) {
                made::remove(dir, rel, run.result_sha256.as_deref());
            }
        }
        run.undone = Some(crate::now_rfc3339());
    }
    // the cards its stopped steps put in Needs you go with it
    m.needs
        .retain(|n| n.ask.as_ref().is_none_or(|a| a.rule != rule));
    m.settle_labels();
    Ok(())
}

/// Take back what a rule added to a memory: its tags, labels, properties,
/// Needs-you items and result files, and what its plugins did elsewhere,
/// where they say how. The rule has still acted on the memory and does not
/// act on it again.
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
    let asks = |m: &Memory| {
        m.needs
            .iter()
            .any(|n| n.ask.as_ref().is_some_and(|a| a.rule == rule))
    };
    if open.is_empty() && !asks(&m) {
        anyhow::bail!("{rule} added nothing to this memory that is still there to take back");
    }
    let set = load(lib)?;
    take_back(lib, index, &set, &dir, &mut m, rule, open)?;
    crate::pipeline::refresh_outputs(lib, index, &dir, &mut m, world.transcript.as_ref())?;
    let data = json!({ "field": "undo", "rule": rule });
    index.emit(events::MEMORY_CHANGED, Some(&m.id), events::BY_USER, data)?;
    if super::settle(lib, index) {
        m = Library::read_memory(&dir)?;
    }
    Ok(m)
}

/// Where a run of a rule with steps stands in one memory.
enum Next {
    /// Step (from 0) is the first that has not run: go on there.
    Run(usize),
    /// Step was started and nobody knows whether it finished.
    Lost(usize),
}

/// The step a run should go on at by itself, if any. A run that failed,
/// waits for the person or never began is left alone, and so is one whose
/// rule has a different number of steps than when it ran.
fn next_step(m: &Memory, rule: &Rule) -> Option<Next> {
    let run = |n: usize| m.runs.get(&format!("rule:{}/{}", rule.id, n + 1));
    if run(0)?.steps? != rule.steps() {
        return None;
    }
    for (n, action) in rule.then.iter().enumerate() {
        let Some(run) = run(n) else {
            return Some(Next::Run(n));
        };
        match run.state.as_deref() {
            Some(DONE) => {}
            Some(QUEUED) => return Some(Next::Run(n)),
            Some(STARTED) if repeatable(action) => return Some(Next::Run(n)),
            Some(STARTED) => return Some(Next::Lost(n)),
            Some(FAILED) if action.keep_going => {}
            _ => return None,
        }
    }
    None
}

/// The event a run began with, or one like it when it has left the log.
fn began_with(host: &dyn Host, m: &Memory, rule: &Rule, seq: Option<i64>) -> Result<Event> {
    let seq = seq.or_else(|| {
        m.runs
            .iter()
            .filter(|(k, _)| k.starts_with(&format!("rule:{}/", rule.id)))
            .find_map(|(_, run)| run.event)
    });
    if let Some(event) = seq.map(|seq| host.event(seq)).transpose()?.flatten() {
        return Ok(event);
    }
    Ok(Event {
        seq: 0,
        at: crate::now_rfc3339(),
        kind: rule.when.first().cloned().unwrap_or_default(),
        memory_id: Some(m.id.clone()),
        by: events::BY_LAKE.to_string(),
        cause: None,
        depth: 0,
        data: json!({}),
    })
}

/// Go on with a rule's run in one memory at step `from` (from 0).
fn go_on(
    set: &RuleSet,
    host: &mut dyn Host,
    memory_id: &str,
    rule: &Rule,
    from: usize,
    approved: Option<usize>,
    seq: Option<i64>,
) -> Result<usize> {
    let mut world = host.world(Some(memory_id))?;
    let Some(m) = &world.memory else {
        anyhow::bail!("memory {memory_id} not found");
    };
    let event = began_with(host, m, rule, seq)?;
    let zone = TimeZone::system();
    let captures = {
        let facts = world.facts(&event, &zone);
        Judge::new(set, &facts).captures(rule)
    };
    let acted = advance(
        host, &mut world, rule, from, approved, &event, &zone, &captures,
    )?;
    host.save(&mut world)?;
    announce(host, &event, &rule.id, &acted, None)?;
    Ok(acted.len())
}

/// Continue every run of a rule with steps that was cut short, at its
/// first step that is not done. A step that was started and may have
/// reached outside Lake is never run again here: it becomes `unknown` and
/// is put in Needs you. Returns how many steps were run.
pub fn resume(lib: &Library, index: &Index) -> Result<usize> {
    go_on_all(lib, index, false).map(|went| went.0)
}

/// The background's turn: run the steps that were put off (`queue`), and
/// go on with their rules. Returns the memories it worked on. Call it off
/// the thread people wait on, with an index of its own.
pub fn work(lib: &Library, index: &Index) -> Result<Vec<String>> {
    go_on_all(lib, index, true).map(|went| went.1)
}

fn go_on_all(lib: &Library, index: &Index, background: bool) -> Result<(usize, Vec<String>)> {
    let set = load(lib)?;
    let stepped: Vec<&Rule> = set.rules.iter().filter(|r| r.on && r.stepped()).collect();
    if stepped.is_empty() {
        return Ok((0, Vec::new()));
    }
    let mut host = Live::new(lib, index);
    host.background = background;
    let mut ran = 0;
    let mut touched = Vec::new();
    for dir in lib.memory_dirs() {
        let Ok(m) = Library::read_memory(&dir) else {
            continue;
        };
        for rule in &stepped {
            let put_off = |n: usize| {
                let run = m.runs.get(&format!("rule:{}/{}", rule.id, n + 1));
                run.is_some_and(|run| run.state.as_deref() == Some(QUEUED))
            };
            let went = match next_step(&m, rule) {
                None => continue,
                // still the background's to run
                Some(Next::Run(n)) if put_off(n) && host.defers() => continue,
                Some(Next::Run(n)) => go_on(&set, &mut host, &m.id, rule, n, None, None),
                Some(Next::Lost(n)) => lost(&mut host, &m.id, rule, n).map(|()| 0),
            };
            touched.push(m.id.clone());
            match went {
                Ok(steps) => ran += steps,
                Err(e) => tracing::warn!("rules: {} in {}: {e:#}", rule.id, m.id),
            }
        }
    }
    if ran > 0 {
        drain(lib, index)?;
    }
    touched.dedup();
    Ok((ran, touched))
}

/// Mark a step nobody knows the end of as `unknown` and ask the person.
fn lost(host: &mut dyn Host, memory_id: &str, rule: &Rule, n: usize) -> Result<()> {
    let mut world = host.world(Some(memory_id))?;
    let Some(m) = &mut world.memory else {
        return Ok(());
    };
    let key = format!("rule:{}/{}", rule.id, n + 1);
    let note = format!(
        "{}: step {} may have been done when Lake stopped. Check, then retry it or mark it as done",
        rule.title,
        n + 1
    );
    if let Some(run) = m.runs.get_mut(&key) {
        run.state = Some(UNKNOWN.to_string());
        run.error = Some(note.clone());
    }
    ask(m, rule, n + 1, UNKNOWN, note.clone());
    let event = began_with(host, m, rule, None)?;
    world.memory_changed = true;
    host.save(&mut world)?;
    let acted = Acted {
        action: rule.then[n].name.clone(),
        ok: false,
        note,
        emitted: Vec::new(),
        state: Some(UNKNOWN.to_string()),
        into: rule.then[n].into.clone(),
        made: None,
        reused: None,
        values: Vec::new(),
    };
    announce(host, &event, &rule.id, &[(n, acted)], None)
}

/// The rule with steps the person means, or why not.
fn stepped<'a>(set: &'a RuleSet, rule: &str) -> Result<&'a Rule> {
    let Some(found) = set.rule(rule) else {
        anyhow::bail!("there is no rule {rule}; `lake rules` lists them");
    };
    anyhow::ensure!(
        found.stepped(),
        "{rule} has no steps to go back to: none of its actions names a result with into or asks first"
    );
    Ok(found)
}

/// The person's own act: run a rule again in one memory from step `step`
/// (from 1) on, or from the step it stopped at. What those steps added
/// before is taken back first; the results of the steps above are reused
/// as their files are now.
pub fn retry(
    lib: &Library,
    index: &Index,
    memory_id: &str,
    rule: &str,
    step: Option<usize>,
) -> Result<Memory> {
    let set = load(lib)?;
    let rule = stepped(&set, rule)?;
    let mut world = world_of(lib, index, Some(memory_id))?;
    let (Some(dir), Some(mut m)) = (world.dir.take(), world.memory.take()) else {
        anyhow::bail!("memory {memory_id} not found");
    };
    let prefix = format!("rule:{}/", rule.id);
    let n_of = |k: &str| k.strip_prefix(&prefix)?.parse::<usize>().ok();
    let stopped = (1..=rule.steps()).find(|n| {
        m.runs
            .get(&format!("{prefix}{n}"))
            .is_none_or(|run| run.state.as_deref() != Some(DONE))
    });
    let from = match (step, stopped) {
        (Some(n), _) if n == 0 || n > rule.steps() => {
            anyhow::bail!("{} has steps 1 to {}", rule.id, rule.steps())
        }
        (Some(n), Some(stopped)) if n > stopped => {
            anyhow::bail!("step {stopped} has not finished yet; retry from there")
        }
        (Some(n), _) => n,
        (None, Some(stopped)) => stopped,
        (None, None) => anyhow::bail!(
            "{} finished with this memory; name a step to run it again from there",
            rule.id
        ),
    };
    anyhow::ensure!(
        m.runs.keys().any(|k| k.starts_with(&prefix)),
        "{} has not run for this memory",
        rule.id
    );
    let seq = m.runs.iter().find_map(|(k, run)| n_of(k).and(run.event));
    let later = |m: &Memory| -> Vec<String> {
        m.runs
            .keys()
            .filter(|k| n_of(k).is_some_and(|n| n >= from))
            .cloned()
            .collect()
    };
    let open = later(&m)
        .into_iter()
        .filter(|k| m.runs[k].undone.is_none())
        .collect();
    take_back(lib, index, &set, &dir, &mut m, &rule.id, open)?;
    for k in later(&m) {
        m.runs.remove(&k);
    }
    crate::pipeline::refresh_outputs(lib, index, &dir, &mut m, world.transcript.as_ref())?;
    let mut host = Live::new(lib, index);
    go_on(&set, &mut host, memory_id, rule, from - 1, None, seq)?;
    super::settle(lib, index);
    Library::read_memory(&dir)
}

/// The person's own act: a step that may have been done when Lake stopped
/// was done. It is marked so, and the run goes on with the step after it.
pub fn mark_done(lib: &Library, index: &Index, memory_id: &str, rule: &str) -> Result<Memory> {
    let set = load(lib)?;
    let rule = stepped(&set, rule)?;
    let mut world = world_of(lib, index, Some(memory_id))?;
    let (Some(dir), Some(mut m)) = (world.dir.take(), world.memory.take()) else {
        anyhow::bail!("memory {memory_id} not found");
    };
    let unknown = (1..=rule.steps()).find(|n| {
        m.runs
            .get(&format!("rule:{}/{n}", rule.id))
            .is_some_and(|run| run.state.as_deref() == Some(UNKNOWN))
    });
    let Some(n) = unknown else {
        anyhow::bail!(
            "no step of {} is waiting to be checked in this memory",
            rule.id
        );
    };
    let run = m
        .runs
        .get_mut(&format!("rule:{}/{n}", rule.id))
        .expect("found above");
    run.state = Some(DONE.to_string());
    run.ok = true;
    run.error = None;
    m.needs
        .retain(|need| need.ask.as_ref().is_none_or(|a| a.rule != rule.id));
    crate::pipeline::refresh_outputs(lib, index, &dir, &mut m, world.transcript.as_ref())?;
    if n < rule.steps() {
        let mut host = Live::new(lib, index);
        go_on(&set, &mut host, memory_id, rule, n, None, None)?;
        super::settle(lib, index);
    }
    Library::read_memory(&dir)
}

/// The step of a rule that waits for the person's yes in this memory, from 1.
fn waiting_step(m: &Memory, rule: &Rule) -> Result<usize> {
    (1..=rule.steps())
        .find(|n| {
            m.runs
                .get(&format!("rule:{}/{n}", rule.id))
                .is_some_and(|run| run.state.as_deref() == Some(WAITING))
        })
        .ok_or_else(|| {
            anyhow::anyhow!("no step of {} is waiting for a yes in this memory", rule.id)
        })
}

/// The values a waiting step would send, as they are on file now.
pub fn waiting_values(lib: &Library, memory_id: &str, rule: &str) -> Result<Vec<made::Field>> {
    let set = load(lib)?;
    let rule = stepped(&set, rule)?;
    let dir = lib
        .find_dir(memory_id)
        .ok_or_else(|| anyhow::anyhow!("memory {memory_id} not found"))?;
    let m = Library::read_memory(&dir)?;
    let n = waiting_step(&m, rule)?;
    let rel = m.runs[&format!("rule:{}/{n}", rule.id)]
        .values
        .clone()
        .ok_or_else(|| anyhow::anyhow!("the values it was to send are gone"))?;
    made::read_fields(&dir, &rel)
}

/// The person's own act, before a yes: change one of the values a waiting
/// step would send. The value is marked as theirs.
pub fn set_value(
    lib: &Library,
    memory_id: &str,
    rule: &str,
    name: &str,
    value: Value,
) -> Result<Vec<made::Field>> {
    let set = load(lib)?;
    let rule = stepped(&set, rule)?;
    let dir = lib
        .find_dir(memory_id)
        .ok_or_else(|| anyhow::anyhow!("memory {memory_id} not found"))?;
    let m = Library::read_memory(&dir)?;
    let n = waiting_step(&m, rule)?;
    let rel = m.runs[&format!("rule:{}/{n}", rule.id)]
        .values
        .clone()
        .ok_or_else(|| anyhow::anyhow!("the values it was to send are gone"))?;
    let mut fields = made::read_fields(&dir, &rel)?;
    let Some(field) = fields.iter_mut().find(|f| f.name == name) else {
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        anyhow::bail!("step {n} sends no {name}; it sends {}", names.join(", "));
    };
    field.value = value;
    field.by = Some("you".into());
    field.source = None;
    field.note = None;
    made::save(
        &dir,
        &rel,
        &Made::Fields {
            fields: fields.clone(),
        },
    )?;
    Ok(fields)
}

/// The person's yes: the waiting step sends the values on file and the
/// run goes on. With `stop_asking`, this step of this rule does not ask
/// again, in any memory (kept in `lake.toml`).
pub fn approve(
    lib: &Library,
    index: &Index,
    memory_id: &str,
    rule: &str,
    stop_asking: bool,
) -> Result<Memory> {
    let set = load(lib)?;
    let rule = stepped(&set, rule)?;
    let mut world = world_of(lib, index, Some(memory_id))?;
    let (Some(dir), Some(mut m)) = (world.dir.take(), world.memory.take()) else {
        anyhow::bail!("memory {memory_id} not found");
    };
    let n = waiting_step(&m, rule)?;
    if stop_asking {
        let mut cfg = lib.config()?;
        let step = format!("{}/{n}", rule.id);
        if !cfg.rules.ask_off.contains(&step) {
            cfg.rules.ask_off.push(step);
            cfg.rules.ask_off.sort();
            cfg.save(&lib.config_path())?;
        }
    }
    m.needs.retain(|need| {
        need.ask
            .as_ref()
            .is_none_or(|a| a.rule != rule.id || a.step != n)
    });
    crate::pipeline::refresh_outputs(lib, index, &dir, &mut m, world.transcript.as_ref())?;
    let mut host = Live::new(lib, index);
    go_on(&set, &mut host, memory_id, rule, n - 1, Some(n - 1), None)?;
    super::settle(lib, index);
    Library::read_memory(&dir)
}

/// The person's no: the waiting step is not sent and the run ends there.
/// The results so far are kept.
pub fn reject(lib: &Library, index: &Index, memory_id: &str, rule: &str) -> Result<Memory> {
    let set = load(lib)?;
    let rule = stepped(&set, rule)?;
    let mut world = world_of(lib, index, Some(memory_id))?;
    let (Some(dir), Some(mut m)) = (world.dir.take(), world.memory.take()) else {
        anyhow::bail!("memory {memory_id} not found");
    };
    let n = waiting_step(&m, rule)?;
    let note = "you chose not to send it".to_string();
    let run = m
        .runs
        .get_mut(&format!("rule:{}/{n}", rule.id))
        .expect("found above");
    run.state = Some(DECLINED.to_string());
    run.error = Some(note.clone());
    run.at = crate::now_rfc3339();
    m.needs.retain(|need| {
        need.ask
            .as_ref()
            .is_none_or(|a| a.rule != rule.id || a.step != n)
    });
    crate::pipeline::refresh_outputs(lib, index, &dir, &mut m, world.transcript.as_ref())?;
    let mut host = Live::new(lib, index);
    let event = began_with(&host, &m, rule, None)?;
    let acted = Acted {
        action: rule.then[n - 1].name.clone(),
        ok: false,
        note,
        emitted: Vec::new(),
        state: Some(DECLINED.to_string()),
        into: rule.then[n - 1].into.clone(),
        made: None,
        reused: None,
        values: Vec::new(),
    };
    announce(&mut host, &event, &rule.id, &[(n - 1, acted)], None)?;
    Ok(m)
}

/// Let a step of a rule ask before it sends again (`approve` with
/// `stop_asking` turned that off).
pub fn ask_again(lib: &Library, rule: &str, step: usize) -> Result<()> {
    let mut cfg = lib.config()?;
    let key = format!("{rule}/{step}");
    anyhow::ensure!(
        cfg.rules.ask_off.contains(&key),
        "step {step} of {rule} already asks, if its rule says ask_first"
    );
    cfg.rules.ask_off.retain(|s| *s != key);
    cfg.save(&lib.config_path())
}

#[cfg(test)]
mod title_tests {
    use super::one_line;

    #[test]
    fn a_title_is_the_first_line_that_says_something_and_is_cut_at_a_word() {
        assert_eq!(one_line("\n## Powder skis \nmore"), "Powder skis");
        assert_eq!(one_line("  \n"), "");
        let long = one_line(&"word, ".repeat(40));
        assert!(
            long.chars().count() <= 121 && long.ends_with("word…"),
            "{long}"
        );
    }
}
