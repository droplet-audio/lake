//! Plugins and the Needs-you action end to end: docs/PLUGINS.md.
use lake_core::events::{BY_LAKE, MEMORY_READY};
use lake_core::index::Index;
use lake_core::memory::{Memory, Source};
use lake_core::transcript::{Segment, Transcript};
use lake_core::{needs, plugins, rules, Library};
use serde_json::json;

struct Lake {
    _tmp: tempfile::TempDir,
    lib: Library,
    index: Index,
}

fn lake(rule_file: &str) -> Lake {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    let index = Index::open(&lib).unwrap();
    std::fs::create_dir_all(lib.rules_dir()).unwrap();
    std::fs::write(lib.rules_dir().join("mine.toml"), rule_file).unwrap();
    Lake {
        _tmp: tmp,
        lib,
        index,
    }
}

impl Lake {
    /// A finished memory, shaped by `with`, announced as ready.
    fn memory(&self, title: &str, with: impl FnOnce(&mut Memory)) -> String {
        let id = ulid::Ulid::generate().to_string();
        let dir = self.lib.new_memory_dir(&id).unwrap();
        let source = Source {
            kind: "file".into(),
            ..Default::default()
        };
        let mut m = Memory::new(id.clone(), source);
        m.title = title.into();
        with(&mut m);
        let mut t = Transcript::new("test", "test");
        t.segments.push(Segment {
            text: format!("{title}."),
            ..Default::default()
        });
        Library::write_memory(&dir, &m).unwrap();
        Library::write_transcript(&dir, &t).unwrap();
        self.index.upsert(&dir, &m, Some(&t)).unwrap();
        self.index
            .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
            .unwrap();
        rules::drain(&self.lib, &self.index).unwrap();
        id
    }

    fn read(&self, id: &str) -> Memory {
        Library::read_memory(&self.lib.find_dir(id).unwrap()).unwrap()
    }

    fn open(&self) -> Vec<String> {
        needs::open(&self.lib)
            .unwrap()
            .into_iter()
            .map(|n| format!("{} · {}", n.text, n.by))
            .collect()
    }
}

#[test]
fn a_reminder_shows_in_needs_you_until_it_is_ticked_off() {
    let l = lake("");
    let reminder = |m: &mut Memory| m.labels = vec!["reminder".into()];
    l.memory("A walk by the river", |_| {});
    let id = l.memory("Call the dentist", reminder);
    assert_eq!(l.open(), ["Call the dentist · rule:default.reminders"]);
    let m = l.read(&id);
    assert_eq!(m.needs[0].text, "Call the dentist");
    let note = || std::fs::read_to_string(l.lib.find_dir(&id).unwrap().join("memory.md")).unwrap();
    assert!(note().contains("- [ ] Call the dentist"), "{}", note());
    assert_eq!(
        m.runs["rule:default.reminders/1"].added.needs,
        ["Call the dentist"]
    );
    let said = l.index.events_of("memory.changed", 1).unwrap();
    assert_eq!(
        said[0].data,
        json!({ "field": "needs", "text": "Call the dentist" })
    );

    // a reminder Lake already heard things to do in: those are what needs you
    let with_todos = l.memory("Trip to Vienna", |m| {
        reminder(m);
        m.actions = vec!["Book the train".into(), "Find the passports".into()];
    });
    assert!(l.read(&with_todos).needs.is_empty());
    assert_eq!(
        l.open(),
        [
            "Call the dentist · rule:default.reminders",
            "Book the train · lake",
            "Find the passports · lake"
        ]
    );

    // ticked like any to-do, by text or by its number
    lake_core::edit::set_done(&l.lib, &l.index, &id, "Call the dentist", true).unwrap();
    assert!(note().contains("- [x] Call the dentist"));
    lake_core::edit::set_done(&l.lib, &l.index, &with_todos, "2", true).unwrap();
    assert_eq!(l.open(), ["Book the train · lake"]);
    lake_core::edit::set_done(&l.lib, &l.index, &id, "1", false).unwrap();
    assert_eq!(l.open().len(), 2);

    // a memory the person labels a reminder later is picked up then
    let late = l.memory("Water the plants", |_| {});
    assert!(l.read(&late).needs.is_empty());
    lake_core::edit::set_label(&l.lib, &l.index, None, &late, "reminder", Some(true)).unwrap();
    assert_eq!(l.read(&late).needs[0].text, "Water the plants");
}

#[test]
fn what_a_rule_added_can_be_taken_back_and_stays_away() {
    let l = lake(
        r#"
        [[rule]]
        id = "ideas"
        when = ["memory.ready", "memory.changed"]
        then = [
          { action = "tag.add", tag = "idea" },
          { action = "label.add", label = "research" },
          { action = "needs-you.add", text = "Think about: {{ title }}" },
          { action = "state.set", key = "kind", value = "idea" },
        ]
    "#,
    );
    let id = l.memory("A lighter case", |m| m.tags = vec!["mine".into()]);
    let m = l.read(&id);
    assert_eq!(
        (m.tags.len(), m.labels.as_slice(), m.needs.len()),
        (2, &["research".to_string()][..], 1)
    );

    let m = rules::undo(&l.lib, &l.index, &id, "ideas").unwrap();
    assert_eq!(m.tags, ["mine"], "only what the rule added goes");
    assert!(!m.labels.contains(&"research".to_string()));
    assert!(m.needs.is_empty());
    assert_eq!(m.state["kind"], "idea", "state is the rule's own and stays");
    assert!(m.runs["rule:ideas/1"].undone.is_some());
    assert!(
        m.runs["rule:ideas/4"].undone.is_none(),
        "nothing was added there"
    );
    let said = &l.index.events_of("memory.changed", 1).unwrap()[0];
    assert_eq!(
        (said.by.as_str(), &said.data),
        ("user", &json!({ "field": "undo", "rule": "ideas" }))
    );
    // the undo was itself a change the rule heard: it has acted, and does not again
    assert_eq!(l.read(&id).tags, ["mine"]);
    let twice = rules::undo(&l.lib, &l.index, &id, "ideas").unwrap_err();
    assert!(twice
        .to_string()
        .contains("added nothing to this memory that is still there"));
}

#[cfg(unix)]
fn program(dir: &std::path::Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A plugin from a folder: its program gets the memory and what the rule
/// hands it, its answer is merged, and undo hands back what it asked for.
#[cfg(unix)]
#[test]
fn a_plugin_from_a_folder_acts_for_a_rule() {
    let l = lake(
        r#"
        [[rule]]
        id = "file-it"
        if = { text.matches = '(?i)^(?P<first>\w+)' }
        then = [
          { action = "shelf.put", shelf = "{{ match.first }}", copies = 2 },
          { action = "shelf.fail", on_error = "continue" },
          { action = "tag.add", tag = "after" },
        ]
    "#,
    );
    let dir = l.lib.plugins_dir().join("shelf");
    let system = plugins::this_system();
    let manifest = format!(
        "name = \"shelf\"\nversion = \"0.1.0\"\nos = [\"{system}\"]\n\n\
         [[action]]\nid = \"shelf.put\"\ntitle = \"Put on a shelf\"\nrun.{system} = \"./bin/put\"\nundo = \"./bin/take\"\n\n\
         [[action]]\nid = \"shelf.fail\"\ntitle = \"Always fails\"\nrun = \"./bin/fail\"\n"
    );
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    let seen = l.lib.root.join("seen.json");
    let taken = l.lib.root.join("taken.json");
    program(
        &dir.join("bin"),
        "put",
        &format!(
            "cat > '{}'\nprintf '%s' '{{\"tags\":[\"shelved\"],\"properties\":{{\"shelf\":\"A\"}},\"undo\":{{\"slot\":7}}}}'",
            seen.display()
        ),
    );
    program(
        &dir.join("bin"),
        "take",
        &format!("cat > '{}'", taken.display()),
    );
    program(
        &dir.join("bin"),
        "fail",
        "cat >/dev/null; echo the shelf is full >&2; exit 1",
    );

    let listed = plugins::load(&l.lib);
    assert_eq!(
        listed.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["needs-you", "shelf"]
    );
    assert_eq!(listed[1].problem, None);
    assert!(rules::load(&l.lib).unwrap().problems.is_empty());

    // a dry run names the program and does not start it
    let quiet = l.memory("Unrelated", |_| {});
    let _ = quiet;
    std::fs::remove_file(&seen).unwrap();
    let id = l.memory("Winter tyres", |_| {});
    let dry = rules::test(&l.lib, &l.index, &id, "memory.ready").unwrap();
    assert!(dry[0].fired[0].acted[0].note.starts_with("run shelf.put"));

    let told: serde_json::Value = serde_json::from_slice(&std::fs::read(&seen).unwrap()).unwrap();
    assert_eq!(told["event"], "action");
    assert_eq!(told["action"], "shelf.put");
    assert_eq!(told["args"], json!({ "shelf": "Winter", "copies": 2 }));
    assert_eq!(told["rule"], "file-it");
    assert_eq!(told["trigger"]["kind"], "memory.ready");
    assert_eq!(told["memory"]["title"], "Winter tyres");
    assert_eq!(told["memory_id"], id.as_str());

    let m = l.read(&id);
    assert_eq!(m.tags, ["shelved", "after"]);
    assert_eq!(m.extra["shelf"], "A");
    let put = &m.runs["rule:file-it/1"];
    assert_eq!(
        (put.added.tags.as_slice(), put.added.properties.as_slice()),
        (&["shelved".to_string()][..], &["shelf".to_string()][..])
    );
    assert_eq!(put.added.undo, Some(json!({ "slot": 7 })));
    assert_eq!(
        m.runs["rule:file-it/2"].error.as_deref(),
        Some("fail exited 1: the shelf is full")
    );
    let last = plugins::last_run(&l.index, "shelf.fail").unwrap();
    assert_eq!(
        (last.kind.as_str(), &last.data["note"]),
        ("action.failed", &json!("fail exited 1: the shelf is full"))
    );
    assert_eq!(
        plugins::last_run(&l.index, "shelf.put").unwrap().kind,
        "action.ran"
    );
    assert!(plugins::last_run(&l.index, "needs-you.add").is_none());

    // undo: the plugin's own program is handed what it asked to get back
    let m = rules::undo(&l.lib, &l.index, &id, "file-it").unwrap();
    assert!(m.tags.is_empty() && !m.extra.contains_key("shelf"));
    let told: serde_json::Value = serde_json::from_slice(&std::fs::read(&taken).unwrap()).unwrap();
    assert_eq!(
        (&told["event"], &told["action"], &told["undo"]),
        (&json!("undo"), &json!("shelf.put"), &json!({ "slot": 7 }))
    );
}

#[test]
fn a_plugin_for_another_system_is_listed_and_its_actions_are_refused() {
    let l = lake(
        r#"
        [[rule]]
        id = "remind"
        then = [{ action = "reminders.add", list = "Home" }]

        [[rule]]
        id = "fine"
        then = [{ action = "tag.add", tag = "fine" }]
    "#,
    );
    let other = ["macos", "windows", "linux"]
        .into_iter()
        .find(|s| *s != plugins::this_system())
        .unwrap();
    let dir = l.lib.plugins_dir().join("system-reminders");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = format!(
        "name = \"system-reminders\"\nos = [\"{other}\"]\n[[action]]\nid = \"reminders.add\"\ntitle = \"Add to my reminders app\"\nrun.{other} = \"./add\"\n"
    );
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    // a second plugin offering an action that is taken, and a folder that is no plugin
    let twin = l.lib.plugins_dir().join("twin");
    std::fs::create_dir_all(&twin).unwrap();
    let system = plugins::this_system();
    std::fs::write(
        twin.join("plugin.toml"),
        format!("name = \"twin\"\nos = [\"{system}\"]\n[[action]]\nid = \"needs-you.add\"\ntitle = \"Mine\"\nrun = \"./x\"\n"),
    )
    .unwrap();
    std::fs::create_dir_all(l.lib.plugins_dir().join("notes")).unwrap();
    let broken = l.lib.plugins_dir().join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("plugin.toml"), "name = ").unwrap();

    let listed = plugins::load(&l.lib);
    let state: Vec<(&str, Option<&str>)> = listed
        .iter()
        .map(|p| (p.name.as_str(), p.problem.as_deref()))
        .collect();
    assert_eq!(state[0], ("needs-you", None));
    assert_eq!(state[1].0, "broken");
    assert!(state[1].1.is_some());
    assert_eq!(state[2], ("system-reminders", Some("not for this system")));
    assert_eq!(
        state[3],
        ("twin", Some("another plugin already offers needs-you.add"))
    );
    assert_eq!(listed.len(), 4);

    let set = rules::load(&l.lib).unwrap();
    let errors: Vec<&str> = set.errors().map(|p| p.message.as_str()).collect();
    assert_eq!(
        errors,
        ["action 1: reminders.add cannot be used: its plugin system-reminders is not loaded: not for this system"]
    );
    assert_eq!(l.read(&l.memory("Anything", |_| {})).tags, ["fine"]);

    // installing or removing a plugin is noticed without restarting
    std::fs::remove_dir_all(&dir).unwrap();
    let set = rules::load(&l.lib).unwrap();
    assert!(set
        .errors()
        .next()
        .unwrap()
        .message
        .contains("Lake has no action reminders.add"));
}
