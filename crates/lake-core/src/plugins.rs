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
use crate::memory::{Added, Memory, Need};

/// The manifests of the plugins that ship inside Lake.
const BUILT_IN: [&str; 1] = [r#"
name = "needs-you"
version = "1"
os = ["macos", "windows", "linux"]

[[action]]
id = "needs-you.add"
title = "Show in Needs you"
"#];

/// The actions rules have without any plugin.
pub const CORE_ACTIONS: [&str; 4] = ["emit", "state.set", "tag.add", "label.add"];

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
    /// Why Lake does not load it, if it does not. Its actions are then not
    /// offered to rules.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Action {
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

/// The actions plugins offer to rules: `None` when one can be used, or why
/// it cannot.
pub fn offered(plugins: &[Plugin]) -> BTreeMap<String, Option<String>> {
    let mut actions = BTreeMap::new();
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

/// An action that ships inside Lake, done to the memory in hand. Says what
/// it did and what it added.
pub(crate) fn built_in(
    id: &str,
    args: &Value,
    by: &str,
    m: &mut Memory,
) -> Option<Result<(String, Added), String>> {
    match id {
        "needs-you.add" => Some((|| {
            let text = match args.get("text").and_then(Value::as_str).map(str::trim) {
                Some(text) if !text.is_empty() => text.to_string(),
                Some(_) => return Err("the text came out empty".to_string()),
                // no text asked for: the memory itself, unless what Lake
                // heard to do in it is in Needs you already
                None if !m.actions.is_empty() => {
                    return Ok((
                        "its to-dos are in Needs you already".into(),
                        Added::default(),
                    ))
                }
                None => m.title.trim().to_string(),
            };
            if m.todos().contains(&text.as_str()) {
                return Ok((
                    format!("\"{text}\" is already in Needs you"),
                    Added::default(),
                ));
            }
            m.needs.push(Need {
                text: text.clone(),
                by: by.to_string(),
                at: crate::now_rfc3339(),
            });
            let added = Added {
                needs: vec![text.clone()],
                ..Default::default()
            };
            Ok((format!("showed \"{text}\" in Needs you"), added))
        })()),
        _ => None,
    }
}

/// Run a plugin's program for a memory and merge what it answers, the way a
/// hook's answer is merged: it can add, never take away.
pub(crate) fn run_program(
    lib: &Library,
    action: &Action,
    program: &Path,
    extra: Value,
    dir: &Path,
    m: &mut Memory,
    timeout: Duration,
) -> Result<(String, Added), String> {
    let event = if Some(program) == action.undo.as_deref() {
        "undo"
    } else {
        "action"
    };
    let mut payload =
        serde_json::to_value(hooks::event_for(lib, event, dir, m)).unwrap_or_default();
    if let (Some(payload), Value::Object(extra)) = (payload.as_object_mut(), extra) {
        payload.insert("action".into(), json!(action.id));
        payload.extend(extra);
    }
    let result = hooks::run_one(
        program,
        payload.to_string().as_bytes(),
        dir,
        &m.id,
        event,
        timeout,
    );
    hooks::result_ok(&result).map_err(|e| e.to_string())?;
    if event == "undo" {
        return Ok((format!("took back {}", action.id), Added::default()));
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
        properties: m
            .extra
            .keys()
            .filter(|k| !before.2.contains_key(*k))
            .cloned()
            .collect(),
        undo: result.output.and_then(|o| o.undo),
    };
    Ok((format!("ran {}", action.id), added))
}

#[cfg(test)]
mod tests {
    use super::*;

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
