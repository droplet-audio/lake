//! Plugins give rules more to do (docs/PLUGINS.md). A plugin is a folder
//! with a `plugin.toml` naming the actions it offers and the program behind
//! each, per operating system. The plugins that ship inside Lake carry the
//! same manifest and are compiled in, so they need nothing installed.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::hooks;
use crate::library::Library;
use crate::memory::{Added, Memory, Need, NoteLine};

/// The manifests of the plugins that ship inside Lake.
const BUILT_IN: [&str; 3] = [
    r#"
name = "needs-you"
version = "1"
os = ["macos", "windows", "linux"]

[[action]]
id = "needs-you.add"
title = "Show in Needs you"
"#,
    r#"
name = "notes"
version = "1"
os = ["macos", "windows", "linux"]

[[action]]
id = "note.append"
title = "Add a line to a note"
"#,
    r#"
name = "scripts"
version = "1"
os = ["macos", "windows", "linux"]

[[action]]
id = "script.run"
title = "Run one of my scripts"
"#,
];

/// The actions rules have without any plugin.
pub const CORE_ACTIONS: [&str; 6] = [
    "emit",
    "state.set",
    "tag.add",
    "label.add",
    "title.set",
    "memory.add",
];

/// Whether an action can make something a rule may name with `into`: a
/// program can hand back a `result` (docs/PLUGINS.md); Lake's own actions
/// and the two that only write inside Lake make nothing.
pub fn makes(action: &str) -> bool {
    if let Some((_, info)) = crate::connections::action(action) {
        return info.makes.is_some();
    }
    !CORE_ACTIONS.contains(&action) && !["needs-you.add", "note.append"].contains(&action)
}

/// Where what an action sends can end up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Nowhere: it only writes inside Lake.
    Inside,
    /// The person's own space in a service, such as their Notion.
    Own,
    /// Anywhere, other people included.
    Others,
}

impl Reach {
    pub fn name(self) -> Option<&'static str> {
        match self {
            Reach::Inside => None,
            Reach::Own => Some("own"),
            Reach::Others => Some("others"),
        }
    }
}

/// Where an action reaches. A program can do anything with what it is
/// handed, so every action that runs one counts as reaching others.
pub fn reach(action: &str) -> Reach {
    if let Some((_, info)) = crate::connections::action(action) {
        return info.reach;
    }
    if makes(action) {
        Reach::Others
    } else {
        Reach::Inside
    }
}

/// What an action came to: what it did in words, what it added, and what
/// its program handed back as a result.
pub(crate) type Outcome = (String, Added, Option<Value>);

/// A program for every system (`run = "./add"`) or one each
/// (`run.macos = "./macos/add"`).
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum PerSystem {
    Every(String),
    Each(BTreeMap<String, String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    name: String,
    #[serde(default)]
    version: String,
    os: Vec<String>,
    #[serde(default)]
    network: bool,
    /// The connections its programs call through `lake connect call`.
    #[serde(default)]
    uses: Vec<String>,
    #[serde(default)]
    action: Vec<ActionManifest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionManifest {
    id: String,
    title: String,
    #[serde(default)]
    run: Option<PerSystem>,
    #[serde(default)]
    undo: Option<PerSystem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plugin {
    pub name: String,
    pub version: String,
    /// The systems it says it runs on: `macos`, `windows`, `linux`.
    pub os: Vec<String>,
    /// Its folder, or `None` for a plugin that ships inside Lake.
    pub dir: Option<PathBuf>,
    pub actions: Vec<Action>,
    /// The connections it says it uses (docs/CONNECTIONS.md). It may call
    /// no other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    /// Why Lake does not load it, if it does not. Its actions are then not
    /// offered to rules.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Action {
    /// The plugin that offers it.
    #[serde(skip)]
    pub plugin: String,
    pub id: String,
    pub title: String,
    /// The program behind it on this system. `None` inside Lake.
    pub run: Option<PathBuf>,
    /// The program that takes back what `run` did outside Lake.
    pub undo: Option<PathBuf>,
}

impl Library {
    pub fn plugins_dir(&self) -> PathBuf {
        self.root.join("plugins")
    }

    /// Notes Lake keeps for rules (`note.append`), one file per note.
    pub fn notes_dir(&self) -> PathBuf {
        self.root.join("notes")
    }

    /// The person's own programs that `script.run` may start.
    pub fn scripts_dir(&self) -> PathBuf {
        self.root.join("scripts")
    }
}

/// The name this system goes by in a manifest.
pub fn this_system() -> &'static str {
    std::env::consts::OS
}

fn parse(text: &str, dir: Option<&Path>, system: &str) -> Result<Plugin, String> {
    const SYSTEMS: [&str; 3] = ["macos", "windows", "linux"];
    let manifest: Manifest = toml::from_str(text).map_err(|e| e.to_string().trim().to_string())?;
    let mut plugin = Plugin {
        name: manifest.name,
        version: manifest.version,
        os: manifest.os,
        dir: dir.map(Path::to_path_buf),
        actions: Vec::new(),
        uses: manifest.uses,
        problem: None,
    };
    let program = |per: &Option<PerSystem>| -> Option<PathBuf> {
        let relative = match per.as_ref()? {
            PerSystem::Every(path) => path,
            PerSystem::Each(paths) => paths.get(system)?,
        };
        Some(dir?.join(relative))
    };
    for a in &manifest.action {
        plugin.actions.push(Action {
            plugin: plugin.name.clone(),
            id: a.id.clone(),
            title: a.title.clone(),
            run: program(&a.run),
            undo: program(&a.undo),
        });
    }
    let unknown = plugin.os.iter().find(|os| !SYSTEMS.contains(&os.as_str()));
    let unrunnable = plugin
        .actions
        .iter()
        .find(|a| dir.is_some() && a.run.is_none());
    let taken = plugin
        .actions
        .iter()
        .find(|a| CORE_ACTIONS.contains(&a.id.as_str()));
    plugin.problem = if let Some(os) = unknown {
        Some(format!(
            "os names {os}; Lake knows macos, windows and linux"
        ))
    } else if !plugin.os.iter().any(|os| os == system) {
        Some("not for this system".to_string())
    } else if manifest.network {
        Some("it says it uses the network, and nothing in Lake may".to_string())
    } else if let Some(unknown) = plugin
        .uses
        .iter()
        .find(|id| crate::connections::find(id).is_none())
    {
        Some(format!(
            "it uses {unknown}, and Lake has no such connection"
        ))
    } else if let Some(a) = taken {
        Some(format!("{} is one of Lake's own actions", a.id))
    } else {
        unrunnable.map(|a| format!("{} has nothing to run on {system}", a.id))
    };
    Ok(plugin)
}

/// Every plugin: the ones inside Lake, then `<library>/plugins/*/plugin.toml`
/// by folder name. One that cannot be loaded is listed with the reason.
pub fn load(lib: &Library) -> Vec<Plugin> {
    load_for(lib, this_system())
}

pub fn load_for(lib: &Library, system: &str) -> Vec<Plugin> {
    let mut plugins: Vec<Plugin> = BUILT_IN
        .iter()
        .filter_map(|text| parse(text, None, system).ok())
        .collect();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(lib.plugins_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("plugin.toml").is_file())
        .collect();
    dirs.sort();
    for dir in dirs {
        let folder = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let parsed = std::fs::read_to_string(dir.join("plugin.toml"))
            .map_err(|e| e.to_string())
            .and_then(|text| parse(&text, Some(&dir), system));
        let mut plugin = parsed.unwrap_or_else(|why| Plugin {
            name: folder.clone(),
            version: String::new(),
            os: Vec::new(),
            dir: Some(dir.clone()),
            actions: Vec::new(),
            uses: Vec::new(),
            problem: Some(why),
        });
        // an action belongs to the first plugin that offers it
        let clash = plugin.actions.iter().find(|a| {
            plugins
                .iter()
                .any(|p| p.problem.is_none() && p.actions.iter().any(|b| b.id == a.id))
        });
        if let (None, Some(a)) = (&plugin.problem, clash) {
            plugin.problem = Some(format!("another plugin already offers {}", a.id));
        }
        plugins.push(plugin);
    }
    plugins
}

/// The actions plugins and connections offer to rules: `None` when one can
/// be used, or why it cannot. A connection's action is offered whether or
/// not it is set up: a step that needs one that is not stops and says so.
pub fn offered(plugins: &[Plugin]) -> BTreeMap<String, Option<String>> {
    let mut actions = BTreeMap::new();
    for c in crate::connections::all() {
        actions.extend(c.actions().into_iter().map(|a| (a.id, None)));
    }
    for p in plugins {
        for a in &p.actions {
            let why = p
                .problem
                .as_ref()
                .map(|why| format!("its plugin {} is not loaded: {why}", p.name));
            // a loaded plugin's offer wins over one that is not
            if why.is_none() || !actions.contains_key(&a.id) {
                actions.insert(a.id.clone(), why);
            }
        }
    }
    actions
}

pub fn action<'a>(plugins: &'a [Plugin], id: &str) -> Option<&'a Action> {
    plugins
        .iter()
        .filter(|p| p.problem.is_none())
        .flat_map(|p| &p.actions)
        .find(|a| a.id == id)
}

/// The last time an action was run by a rule, done or failed, as the event
/// log remembers it.
pub fn last_run(index: &crate::index::Index, action: &str) -> Option<crate::events::Event> {
    [crate::events::ACTION_RAN, crate::events::ACTION_FAILED]
        .iter()
        .filter_map(|kind| index.events_of(kind, 10_000).ok())
        .flatten()
        .filter(|e| e.data["action"] == action)
        .max_by_key(|e| e.seq)
}

/// What an action inside Lake works with besides the memory.
pub(crate) struct Ctx<'a> {
    pub lib: &'a Library,
    /// The memory's folder.
    pub dir: &'a Path,
    /// Who acts: `rule:<id>`.
    pub by: &'a str,
    /// A test run: say what would be done and touch nothing outside the memory in hand.
    pub dry: bool,
    /// What a program is told besides the memory: `args`, `rule`, `trigger`.
    pub told: &'a Value,
}

/// A file name the person chose, kept inside one folder: no path in it.
fn plain_name<'a>(args: &'a Value, key: &str, of: &str) -> Result<&'a str, String> {
    let name = args
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if name.is_empty() {
        return Err(format!("{of} needs {key} = \"…\""));
    }
    if name.starts_with('.') || name.contains(['/', '\\', ':']) {
        return Err(format!("{name} is not a plain file name"));
    }
    Ok(name)
}

/// Where a note Lake keeps is written: in the library, and in the notes
/// folder too when exporting is on.
fn note_files(lib: &Library, note: &str) -> Vec<PathBuf> {
    let mut files = vec![lib.notes_dir().join(format!("{note}.md"))];
    if let Ok(cfg) = lib.config() {
        if cfg.export.enabled && !cfg.export.path.trim().is_empty() {
            let folder = Path::new(&cfg.export.path).join(&cfg.export.folder);
            files.push(folder.join(format!("{note}.md")));
        }
    }
    files
}

/// Add `line` to the end of a note unless it is there, starting the note
/// with its name as the heading. What else is in the file is left alone.
fn append_line(file: &Path, note: &str, line: &str) -> Result<(), String> {
    let old = crate::library::read_to_string(file).unwrap_or_default();
    if old.lines().any(|l| l == line) {
        return Ok(());
    }
    let mut text = if old.is_empty() {
        format!("# {note}\n\n")
    } else {
        old
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
    text.push('\n');
    let write = || {
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))?;
        crate::library::write_atomic(file, text.as_bytes())
    };
    write().map_err(|e| format!("{}: {e:#}", file.display()))
}

/// Take lines Lake appended out of their notes again.
pub(crate) fn remove_lines(lib: &Library, lines: &[NoteLine]) {
    for l in lines {
        for file in note_files(lib, &l.note) {
            let Ok(old) = crate::library::read_to_string(&file) else {
                continue;
            };
            let kept: String = old
                .lines()
                .filter(|x| *x != l.line)
                .map(|x| format!("{x}\n"))
                .collect();
            if kept != old {
                let _ = crate::library::write_atomic(&file, kept.as_bytes());
            }
        }
    }
}

/// An action that ships inside Lake, done for the memory in hand. Says what
/// it did and what it added.
pub(crate) fn built_in(
    id: &str,
    args: &Value,
    ctx: &Ctx,
    m: &mut Memory,
) -> Option<Result<Outcome, String>> {
    let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim);
    Some(match id {
        "needs-you.add" => (|| {
            let text = match text("text") {
                Some(text) if !text.is_empty() => text.to_string(),
                Some(_) => return Err("the text came out empty".to_string()),
                // no text asked for: the memory itself, unless what Lake
                // heard to do in it is in Needs you already
                None if !m.actions.is_empty() => {
                    return Ok((
                        "its to-dos are in Needs you already".into(),
                        Added::default(),
                        None,
                    ))
                }
                None => m.title.trim().to_string(),
            };
            if m.todos().contains(&text.as_str()) {
                return Ok((
                    format!("\"{text}\" is already in Needs you"),
                    Added::default(),
                    None,
                ));
            }
            m.needs.push(Need {
                text: text.clone(),
                by: ctx.by.to_string(),
                at: crate::now_rfc3339(),
                ask: None,
            });
            let added = Added {
                needs: vec![text.clone()],
                ..Default::default()
            };
            Ok((format!("showed \"{text}\" in Needs you"), added, None))
        })(),
        "note.append" => (|| {
            let note = plain_name(args, "note", "note.append")?;
            let said = match text("line") {
                Some("") => return Err("the line came out empty".to_string()),
                Some(line) => line.to_string(),
                None => m.title.trim().to_string(),
            };
            let day = m.when().get(..10).unwrap_or("").to_string();
            let line = format!("- {} ({day})", said.replace(['\n', '\r'], " "));
            if !ctx.dry {
                for file in note_files(ctx.lib, note) {
                    append_line(&file, note, &line)?;
                }
            }
            let added = Added {
                notes: vec![NoteLine {
                    note: note.to_string(),
                    line,
                }],
                ..Default::default()
            };
            Ok((format!("added \"{said}\" to the note {note}"), added, None))
        })(),
        "script.run" => (|| {
            let name = plain_name(args, "script", "script.run")?;
            let program = ctx.lib.scripts_dir().join(name);
            if !program.is_file() {
                return Err(format!(
                    "there is no script {name} in {}",
                    ctx.lib.scripts_dir().display()
                ));
            }
            if ctx.dry {
                return Ok((
                    format!("run scripts/{name} (not run in a test)"),
                    Added::default(),
                    None,
                ));
            }
            let action = Action {
                plugin: "scripts".to_string(),
                id: id.to_string(),
                title: String::new(),
                run: Some(program.clone()),
                undo: None,
            };
            let seconds = ctx.lib.config().map_or(60, |c| c.hooks.timeout_seconds);
            let timeout = Duration::from_secs(seconds);
            let (_, added, result) = run_program(
                ctx.lib,
                &action,
                &program,
                ctx.told.clone(),
                ctx.dir,
                m,
                timeout,
            )?;
            Ok((format!("ran scripts/{name}"), added, result))
        })(),
        _ => return None,
    })
}

/// Run a plugin's program for a memory and merge what it answers, the way a
/// hook's answer is merged: it can add, never take away. In a protected
/// library it runs on a plain copy of the memory's folder, as a hook does
/// (`crate::working`).
pub(crate) fn run_program(
    lib: &Library,
    action: &Action,
    program: &Path,
    extra: Value,
    dir: &Path,
    m: &mut Memory,
    timeout: Duration,
) -> Result<Outcome, String> {
    let event = if Some(program) == action.undo.as_deref() {
        "undo"
    } else {
        "action"
    };
    let working = crate::working::for_programs(lib, dir)
        .map_err(|e| format!("{} could not be started: {e:#}", action.id))?;
    let at = working.as_ref().map_or(dir, |copy| copy.dir());
    let mut payload = serde_json::to_value(hooks::event_for(lib, event, at, m)).unwrap_or_default();
    if let (Some(payload), Value::Object(extra)) = (payload.as_object_mut(), extra) {
        payload.insert("action".into(), json!(action.id));
        payload.extend(extra);
    }
    // so a `lake connect call` it makes is for this library, and Lake
    // knows which plugin is asking; in a protected library, also what lets
    // that `lake` open it
    let mut env = vec![
        ("LAKE_LIBRARY", lib.root.to_string_lossy().into_owned()),
        ("LAKE_PLUGIN", action.plugin.clone()),
    ];
    env.extend(working.iter().flat_map(|copy| copy.env()));
    let result = hooks::run_one(
        program,
        payload.to_string().as_bytes(),
        at,
        &m.id,
        event,
        timeout,
        &env,
    );
    crate::working::finish(working, dir, m.source.file.as_deref());
    hooks::result_ok(&result).map_err(|e| e.to_string())?;
    if event == "undo" {
        return Ok((format!("took back {}", action.id), Added::default(), None));
    }
    let before = (m.tags.clone(), m.labels.clone(), m.extra.clone());
    hooks::apply(m, std::slice::from_ref(&result));
    let new = |now: &[String], was: &[String]| -> Vec<String> {
        now.iter().filter(|x| !was.contains(x)).cloned().collect()
    };
    let added = Added {
        tags: new(&m.tags, &before.0),
        labels: new(&m.labels, &before.1),
        needs: Vec::new(),
        notes: Vec::new(),
        properties: m
            .extra
            .keys()
            .filter(|k| !before.2.contains_key(*k))
            .cloned()
            .collect(),
        undo: result.output.as_ref().and_then(|o| o.undo.clone()),
        files: Vec::new(),
        additions: Vec::new(),
        title: None,
    };
    let made = result.output.and_then(|o| o.result);
    Ok((format!("ran {}", action.id), added, made))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_started_in_a_protected_library_once_it_is_unlocked() {
        use crate::memory::Source;
        let tmp = tempfile::tempdir().unwrap();
        let program = tmp.path().join("no-such-program");
        let action = Action {
            plugin: "scripts".into(),
            id: "script.run".into(),
            title: "Run a script".into(),
            run: Some(program.clone()),
            undo: None,
        };
        let run = |lib: &Library| {
            let dir = lib.root.join("memories").join("a");
            std::fs::create_dir_all(&dir).unwrap();
            let mut m = Memory::new("01TEST".into(), Source::default());
            run_program(
                lib,
                &action,
                &program,
                Value::Null,
                &dir,
                &mut m,
                Duration::from_secs(5),
            )
            .map(|_| ())
        };
        // a plain library tries, and says what went wrong with the program
        let plain = Library::open_or_create(tmp.path().join("Plain")).unwrap();
        let tried = run(&plain).unwrap_err();
        assert!(tried.contains("no-such-program"), "{tried}");

        // a protected one does not try while it is locked, and does once it is open
        let root = tmp.path().join("Protected");
        Library::open_or_create(&root).unwrap();
        let key = crate::vault::Key::generate();
        crate::vault::Vault::new(&key).save(&root).unwrap();
        let lib = Library::open_or_create(&root).unwrap();
        let locked = run(&lib).unwrap_err();
        assert!(locked.contains("the library is locked"), "{locked}");
        lib.unlock(key).unwrap();
        let tried = run(&lib).unwrap_err();
        assert!(tried.contains("no-such-program"), "{tried}");
    }

    #[test]
    fn a_plugin_is_only_loaded_on_a_system_it_names() {
        let manifest = r#"
            name = "system-reminders"
            version = "0.2.0"
            os = ["macos", "linux"]
            [[action]]
            id = "reminders.add"
            title = "Add to my reminders app"
            run.macos = "./macos/add-reminder"
            run.linux = "./linux/add-reminder"
            undo.macos = "./macos/remove-reminder"
        "#;
        let dir = Path::new("/plugins/system-reminders");
        let mac = parse(manifest, Some(dir), "macos").unwrap();
        assert_eq!(mac.problem, None);
        assert_eq!(
            mac.actions[0].run.as_deref(),
            Some(dir.join("./macos/add-reminder").as_path())
        );
        assert!(mac.actions[0].undo.is_some());
        let linux = parse(manifest, Some(dir), "linux").unwrap();
        assert_eq!(linux.problem, None);
        assert!(linux.actions[0]
            .run
            .as_deref()
            .unwrap()
            .ends_with("linux/add-reminder"));
        assert_eq!(linux.actions[0].undo, None);
        let windows = parse(manifest, Some(dir), "windows").unwrap();
        assert_eq!(windows.problem.as_deref(), Some("not for this system"));
        assert_eq!(
            windows.actions.len(),
            1,
            "still listed, so the app can show what it would offer"
        );

        let wrong: &[(&str, &str, &str)] = &[
            (
                "os = [\"macos\"]",
                "run.linux = \"./add\"",
                "reminders.add has nothing to run on macos",
            ),
            (
                "os = [\"macos\", \"beos\"]",
                "run = \"./add\"",
                "os names beos",
            ),
            (
                "os = [\"macos\"]\nnetwork = true",
                "run = \"./add\"",
                "uses the network",
            ),
        ];
        for (head, run, problem) in wrong {
            let text = format!(
                "name = \"p\"\n{head}\n[[action]]\nid = \"reminders.add\"\ntitle = \"t\"\n{run}\n"
            );
            let p = parse(&text, Some(dir), "macos").unwrap();
            assert!(
                p.problem.as_deref().unwrap().contains(problem),
                "{:?}",
                p.problem
            );
        }
        let own = "name = \"p\"\nos = [\"macos\"]\n[[action]]\nid = \"tag.add\"\ntitle = \"t\"\nrun = \"./x\"\n";
        assert_eq!(
            parse(own, Some(dir), "macos").unwrap().problem.as_deref(),
            Some("tag.add is one of Lake's own actions")
        );
        assert!(parse(
            "name = \"p\"\nos = [\"macos\"]\nsurprise = 1\n",
            Some(dir),
            "macos"
        )
        .is_err());
    }

    #[test]
    fn the_plugins_inside_lake_load_everywhere() {
        for system in ["macos", "windows", "linux"] {
            for text in BUILT_IN {
                let p = parse(text, None, system).unwrap();
                assert_eq!(p.problem, None, "{} on {system}", p.name);
                assert!(p.actions.iter().all(|a| a.run.is_none()));
            }
        }
    }
}
