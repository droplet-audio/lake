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

/// Rules chain: one labels the memory, and the rule about that label acts on it.
#[test]
fn saying_remind_me_labels_a_reminder_and_that_shows_it_in_needs_you() {
    let l = lake("");
    let id = l.memory("Remind me to call the dentist", |m| {
        m.labels = vec!["memory".into()]
    });
    let m = l.read(&id);
    assert!(m.labels.contains(&"reminder".to_string()), "{:?}", m.labels);
    assert_eq!(
        m.runs["rule:default.remind-me/1"].added.labels,
        ["reminder"]
    );
    assert_eq!(
        l.open(),
        ["Remind me to call the dentist · rule:default.reminders"]
    );

    // the person's "not a reminder" stands, whatever was said
    let no = l.memory("Don't let me forget the keys", |m| {
        m.label_overrides.insert("reminder".into(), false);
    });
    assert!(!l.read(&no).labels.contains(&"reminder".to_string()));
    assert_eq!(l.open().len(), 1);
    let plain = l.memory("A walk by the river", |_| {});
    assert!(!l.read(&plain).labels.contains(&"reminder".to_string()));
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
          { action = "label.add", label = "conversation" },
          { action = "needs-you.add", text = "Think about: {{ title }}" },
          { action = "state.set", key = "kind", value = "idea" },
        ]
    "#,
    );
    let id = l.memory("A lighter case", |m| m.tags = vec!["mine".into()]);
    let m = l.read(&id);
    assert_eq!(
        (m.tags.len(), m.labels.as_slice(), m.needs.len()),
        (2, &["conversation".to_string()][..], 1)
    );

    let m = rules::undo(&l.lib, &l.index, &id, "ideas").unwrap();
    assert_eq!(m.tags, ["mine"], "only what the rule added goes");
    assert!(!m.labels.contains(&"conversation".to_string()));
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
        ["needs-you", "notes", "scripts", "shelf"]
    );
    assert_eq!(listed[3].problem, None);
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
    assert_eq!(
        state[..3],
        [("needs-you", None), ("notes", None), ("scripts", None)]
    );
    assert_eq!(state[3].0, "broken");
    assert!(state[3].1.is_some());
    assert_eq!(state[4], ("system-reminders", Some("not for this system")));
    assert_eq!(
        state[5],
        ("twin", Some("another plugin already offers needs-you.add"))
    );
    assert_eq!(listed.len(), 6);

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

/// The note plugin: a rule keeps a list in a note, in Lake's notes and in the vault.
#[test]
fn a_rule_keeps_a_reading_list_in_a_note() {
    let l = lake(
        r#"
        [[rule]]
        id = "reading-list"
        if = { tags.has = "read" }
        then = [{ action = "note.append", note = "Reading list" }]
    "#,
    );
    let vault = l.lib.root.parent().unwrap().join("vault");
    let mut cfg = l.lib.config().unwrap();
    cfg.export.enabled = true;
    cfg.export.path = vault.to_string_lossy().into_owned();
    cfg.save(&l.lib.config_path()).unwrap();
    let mine = l.lib.notes_dir().join("Reading list.md");
    let theirs = vault.join(&cfg.export.folder).join("Reading list.md");
    let research = |m: &mut Memory| {
        m.tags = vec!["read".into()];
        m.started_at = Some("2026-12-21T10:00:00Z".into());
    };

    let id = l.memory("Heat pumps for old houses", research);
    let first = "- Heat pumps for old houses (2026-12-21)";
    let text = std::fs::read_to_string(&mine).unwrap();
    assert_eq!(text, format!("# Reading list\n\n{first}\n"));
    assert_eq!(std::fs::read_to_string(&theirs).unwrap(), text);
    let run = &l.read(&id).runs["rule:reading-list/1"];
    let kept = &run.added.notes[0];
    assert_eq!(
        (kept.note.as_str(), kept.line.as_str()),
        ("Reading list", first)
    );

    // the note is the person's too: what they wrote stays, lines are only added
    std::fs::write(&theirs, format!("# Reading list\n\nMy own words.\n{first}")).unwrap();
    let second = l.memory("Soil for tomatoes", research);
    assert_eq!(
        std::fs::read_to_string(&theirs).unwrap(),
        format!("# Reading list\n\nMy own words.\n{first}\n- Soil for tomatoes (2026-12-21)\n")
    );

    // a test run writes to no note
    let before = std::fs::read_to_string(&mine).unwrap();
    let dry = rules::test(&l.lib, &l.index, &second, MEMORY_READY).unwrap();
    assert!(
        format!("{dry:?}").contains("to the note Reading list"),
        "{dry:?}"
    );
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), before);

    // undo takes the line out of both notes and nothing else
    rules::undo(&l.lib, &l.index, &id, "reading-list").unwrap();
    assert_eq!(
        std::fs::read_to_string(&theirs).unwrap(),
        "# Reading list\n\nMy own words.\n- Soil for tomatoes (2026-12-21)\n"
    );
    assert!(!std::fs::read_to_string(&mine)
        .unwrap()
        .contains("Heat pumps"));

    let plain = l.memory("A walk by the river", |_| {});
    assert!(l.read(&plain).runs.is_empty());
}

#[test]
fn a_note_or_a_script_cannot_be_reached_outside_its_folder() {
    let l = lake(
        r#"
        [[rule]]
        id = "escape"
        then = [
          { action = "note.append", note = "../outside", on_error = "continue" },
          { action = "script.run", script = "/bin/sh", on_error = "continue" },
          { action = "script.run", script = "missing.sh", on_error = "continue" },
          { action = "note.append", note = "Log", line = "{{ title }}, again" },
        ]
    "#,
    );
    let m = l.read(&l.memory("Short one", |_| {}));
    let error = |n: u8| m.runs[&format!("rule:escape/{n}")].error.clone().unwrap();
    assert_eq!(error(1), "../outside is not a plain file name");
    assert_eq!(error(2), "/bin/sh is not a plain file name");
    assert!(error(3).starts_with("there is no script missing.sh in "));
    assert!(!l.lib.root.join("outside.md").exists());
    let log = std::fs::read_to_string(l.lib.notes_dir().join("Log.md")).unwrap();
    assert!(log.contains("- Short one, again ("), "{log}");
}

#[cfg(unix)]
#[test]
fn a_rule_can_run_one_of_the_persons_scripts() {
    let l = lake(
        r#"
        [[rule]]
        id = "mine"
        then = [{ action = "script.run", script = "tag.sh", colour = "green" }]
    "#,
    );
    let seen = l.lib.root.join("seen.json");
    let body = format!(
        "cat > '{}'\nprintf '%s' '{{\"tags\":[\"scripted\"]}}'",
        seen.display()
    );
    program(&l.lib.scripts_dir(), "tag.sh", &body);
    let id = l.memory("Anything", |_| {});
    assert_eq!(l.read(&id).tags, ["scripted"]);
    let told: serde_json::Value = serde_json::from_slice(&std::fs::read(&seen).unwrap()).unwrap();
    assert_eq!(told["action"], "script.run");
    assert_eq!(
        told["args"],
        json!({ "script": "tag.sh", "colour": "green" })
    );
    assert_eq!(told["rule"], "mine");

    std::fs::remove_file(&seen).unwrap();
    let dry = rules::test(&l.lib, &l.index, &id, MEMORY_READY).unwrap();
    assert!(format!("{dry:?}").contains("not run in a test"), "{dry:?}");
    assert!(!seen.exists());
    rules::undo(&l.lib, &l.index, &id, "mine").unwrap();
    assert!(l.read(&id).tags.is_empty());
}

/// In a protected library a script gets what it gets in a plain one: the
/// memory's files as plain files (in a folder of Lake's own), its answer is
/// merged, a file it writes is kept in the library locked, and undo works.
#[cfg(unix)]
#[test]
fn a_rule_runs_a_script_in_a_protected_library_too() {
    use lake_core::vault::{is_sealed, switch, Key, Vault};
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    std::fs::create_dir_all(lib.rules_dir()).unwrap();
    std::fs::write(
        lib.rules_dir().join("mine.toml"),
        r#"
        [[rule]]
        id = "mine"
        then = [{ action = "script.run", script = "tag.sh", colour = "green" }]
    "#,
    )
    .unwrap();
    let key = Key::generate();
    switch::turn_on(&lib, &key, Vault::new(&key), &mut |_| true).unwrap();
    lib.unlock(key).unwrap();
    let l = Lake {
        index: Index::open(&lib).unwrap(),
        lib,
        _tmp: tmp,
    };
    let seen = l.lib.root.join("seen.json");
    let body = format!(
        "cat > '{}'\ngrep -q Anything transcript.json || exit 3\necho kept > by-script.txt\n\
         printf '%s' '{{\"tags\":[\"scripted\"]}}'",
        seen.display()
    );
    program(&l.lib.scripts_dir(), "tag.sh", &body);
    let id = l.memory("Anything", |_| {});
    let m = l.read(&id);
    assert_eq!(m.tags, ["scripted"], "{:?}", m.runs);
    let told: serde_json::Value = serde_json::from_slice(&std::fs::read(&seen).unwrap()).unwrap();
    assert_eq!(told["action"], "script.run");
    assert_eq!(told["args"]["colour"], "green");
    // it ran outside the library, and what it wrote there came in locked
    let dir = l.lib.find_dir(&id).unwrap();
    let ran_in = std::path::PathBuf::from(told["memory_dir"].as_str().unwrap());
    assert!(!ran_in.starts_with(&l.lib.root) && !ran_in.exists());
    let kept = dir.join("by-script.txt");
    assert!(is_sealed(&std::fs::read(&kept).unwrap()));
    assert_eq!(lake_core::library::read_to_string(&kept).unwrap(), "kept\n");
    rules::undo(&l.lib, &l.index, &id, "mine").unwrap();
    assert!(l.read(&id).tags.is_empty());
}

/// What the Rules screen and its "Rule runs" are drawn from.
#[test]
fn the_rule_list_and_what_rules_did_can_be_shown() {
    let l = lake(
        r#"
        [[rule]]
        id = "mine"
        title = "Long ideas"
        priority = 5
        if = { any = [{ tags.has = "idea" }, { duration.gt = "5m" }], not = { labels.has = "reminder" } }
        then = [{ action = "tag.add", tag = "long" }]

        [[rule]]
        id = "two"
        if = { text.any_of = ["lighter"] }
        then = [{ action = "tag.add", tag = "a" }, { action = "tag.add", tag = "b" }]

        [[rule]]
        id = "broken"
        then = [{ action = "no.such" }]
    "#,
    );
    let idea = l.memory("Remind me to try a lighter case", |_| {});
    let plain = l.memory("A walk by the river", |_| {});

    let listing = rules::list(&l.lib, &l.index).unwrap();
    let ids: Vec<&str> = listing.rules.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        ["mine", "default.remind-me", "default.reminders", "two"]
    );
    let mine = &listing.rules[0];
    assert_eq!(
        mine.cond,
        "(tags has \"idea\" or duration gt \"5m\") and not labels has \"reminder\""
    );
    assert_eq!(
        (mine.ran_week, &mine.last_ran, mine.file.as_str()),
        (0, &None, "mine.toml")
    );
    let remind = &listing.rules[1];
    assert_eq!(
        (remind.ran_week, remind.on, remind.file.as_str()),
        (1, true, "built in")
    );
    assert!(remind.last_ran.is_some());
    let titles: Vec<_> = remind
        .then
        .iter()
        .map(|t| (t.action.as_str(), t.title.as_deref()))
        .collect();
    assert_eq!(titles, [("label.add", None)]);
    let needs = &listing.rules[2].then[0];
    assert_eq!(
        (needs.action.as_str(), needs.title.as_deref()),
        ("needs-you.add", Some("Show in Needs you"))
    );
    assert_eq!(listing.problems.len(), 1);
    assert_eq!(listing.problems[0].rule.as_deref(), Some("broken"));

    // one entry per time a rule acted, its actions in order, newest first
    let all = rules::activity(&l.lib, &l.index, None, 10).unwrap();
    assert_eq!(all.len(), 3);
    // labelled Reminder by one starting rule, so shown in Needs you by the other
    assert_eq!(all[0].rule, "default.reminders");
    let did: Vec<_> = all[1].did.iter().map(|d| d.note.as_str()).collect();
    assert_eq!(
        (all[1].rule.as_str(), did),
        ("two", vec!["tagged a", "tagged b"])
    );
    let a = &all[2];
    assert_eq!(
        (a.memory_id.as_deref(), a.memory_title.as_str()),
        (Some(idea.as_str()), "Remind me to try a lighter case")
    );
    assert_eq!(
        (a.rule.as_str(), a.rule_title.as_str()),
        ("default.remind-me", "\"Remind me\" is labelled Reminder")
    );
    let did: Vec<_> = a.did.iter().map(|d| (d.action.as_str(), d.ok)).collect();
    assert_eq!(did, [("label.add", true)]);
    assert!(a.can_undo && !a.undone);
    assert!(rules::activity(&l.lib, &l.index, Some(&plain), 10)
        .unwrap()
        .is_empty());

    // taken back: still told, as undone
    rules::undo(&l.lib, &l.index, &idea, "default.remind-me").unwrap();
    let a = &rules::activity(&l.lib, &l.index, Some(&idea), 10).unwrap()[2];
    assert!(a.undone && !a.can_undo);

    // a memory that is gone is not told about
    lake_core::edit::delete(&l.lib, &l.index, &idea).unwrap();
    assert!(rules::activity(&l.lib, &l.index, None, 10)
        .unwrap()
        .is_empty());
}

/// The rule builder: a rule made in the app is written to Lake's own file,
/// runs like any other, and can be changed and removed there.
#[test]
fn a_rule_made_in_the_app_is_saved_run_changed_and_removed() {
    use rules::{Simple, SimpleAct, SimpleCond};
    let mine = "[[rule]]\nid = \"mine\"\nthen = [{ action = \"tag.add\", tag = \"seen\" }]\n";
    let l = lake(mine);
    let cond = |field: &str, op: &str, values: &[&str]| SimpleCond {
        field: field.into(),
        op: op.into(),
        values: values.iter().map(|v| v.to_string()).collect(),
    };
    let act = |action: &str, args: &[(&str, &str)]| SimpleAct {
        flags: Default::default(),
        fields: Default::default(),
        action: action.into(),
        args: args
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    };
    let mut rule = Simple {
        id: String::new(),
        title: "Groceries go on the Shopping list".into(),
        // (buy … and not "sell") or it is a reminder that is not a conversation
        groups: vec![
            vec![
                cond("text", "any_of", &["buy", "we are out of"]),
                cond("text", "none_of", &["sell"]),
            ],
            vec![
                cond("labels", "has", &["reminder"]),
                cond("labels", "has", &["memory"]),
            ],
        ],
        then: vec![
            act("tag.add", &[("tag", "shopping")]),
            act("note.append", &[("note", "Shopping list")]),
        ],
    };
    let id = rules::save(&l.lib, &rule).unwrap();
    assert_eq!(id, "app.groceries-go-on-the-shopping-list");
    let file = l.lib.rules_dir().join(rules::APP_FILE);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with("# Rules made in Lake's Rules page."),
        "{text}"
    );

    // it is listed as it was made, and runs
    let listed = rules::list(&l.lib, &l.index).unwrap();
    let view = listed.rules.iter().find(|r| r.id == id).unwrap();
    rule.id = id.clone();
    assert_eq!(view.simple.as_ref(), Some(&rule));
    assert!(view.editable && view.on);
    assert_eq!(
        view.when,
        ["memory.ready", "memory.changed"],
        "a label can come later"
    );
    let by_hand = listed.rules.iter().find(|r| r.id == "mine").unwrap();
    assert!(!by_hand.editable && by_hand.simple.is_some());
    let defaults = listed.rules.iter().filter(|r| r.file == "built in");
    assert!(
        defaults.clone().count() == 2
            && defaults
                .into_iter()
                .all(|r| r.simple.is_some() && !r.editable)
    );
    let m = l.read(&l.memory("We are out of oat milk", |_| {}));
    assert!(m.tags.contains(&"shopping".to_string()));
    // and binds tighter than or: half of a group is not enough
    let m = l.read(&l.memory("We are out of things to sell", |_| {}));
    assert!(!m.tags.contains(&"shopping".to_string()));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("[[rule.if.any]]") && text.contains("[[rule.if.any.all]]"),
        "one field asked twice is written as all: {text}"
    );
    let note = std::fs::read_to_string(l.lib.notes_dir().join("Shopping list.md")).unwrap();
    assert!(note.contains("- We are out of oat milk ("), "{note}");

    // a second with the same name gets its own id; changing one keeps the other
    let twin = rules::save(
        &l.lib,
        &Simple {
            id: String::new(),
            ..rule.clone()
        },
    )
    .unwrap();
    assert_eq!(twin, format!("{id}-2"));
    rule.groups = vec![vec![cond("text", "any_of", &["buy", "we are out of"])]];
    rule.title = "Groceries".into();
    assert_eq!(rules::save(&l.lib, &rule).unwrap(), id);
    let listed = rules::list(&l.lib, &l.index).unwrap();
    let view = listed.rules.iter().find(|r| r.id == id).unwrap();
    assert_eq!(
        (view.title.as_str(), view.cond.as_str()),
        ("Groceries", "text any_of [\"buy\", \"we are out of\"]")
    );
    assert_eq!(view.when, ["memory.ready"]);
    assert!(listed.rules.iter().any(|r| r.id == twin));

    // a rule that would not load is refused and nothing is written
    let before = std::fs::read_to_string(&file).unwrap();
    let bad = Simple {
        id: String::new(),
        then: vec![act("no.such", &[])],
        ..rule.clone()
    };
    assert!(rules::save(&l.lib, &bad)
        .unwrap_err()
        .to_string()
        .contains("no.such"));
    let unnamed = Simple {
        title: " ".into(),
        ..rule.clone()
    };
    assert_eq!(
        rules::save(&l.lib, &unnamed).unwrap_err().to_string(),
        "a rule needs a name"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);

    // the person's own files are never written, whatever is asked
    let theirs = Simple {
        id: "mine".into(),
        ..rule.clone()
    };
    assert!(rules::save(&l.lib, &theirs)
        .unwrap_err()
        .to_string()
        .contains("not made in the app"));
    assert!(rules::delete(&l.lib, "mine")
        .unwrap_err()
        .to_string()
        .contains("not made in the app"));
    assert!(rules::delete(&l.lib, "default.remind-me").is_err());
    assert_eq!(
        std::fs::read_to_string(l.lib.rules_dir().join("mine.toml")).unwrap(),
        mine
    );

    // removed: gone from the list and from the switched-off rules
    rules::set_on(&l.lib, &id, false).unwrap();
    rules::delete(&l.lib, &id).unwrap();
    let listed = rules::list(&l.lib, &l.index).unwrap();
    assert!(!listed.rules.iter().any(|r| r.id == id) && listed.rules.iter().any(|r| r.id == twin));
    assert!(!l.lib.config().unwrap().rules.off.contains(&id));

    // the last one takes the file with it; the hand-written file stays
    assert!(l.lib.rules_dir().join(rules::APP_FILE).exists());
    rules::delete(&l.lib, &twin).unwrap();
    assert!(!l.lib.rules_dir().join(rules::APP_FILE).exists());
    assert!(l.lib.rules_dir().join("mine.toml").exists());
}

#[test]
fn only_a_plain_rule_is_offered_to_the_form() {
    let l = lake(
        r#"
        [[rule]]
        id = "nested"
        if = { all = [{ any = [{ tags.has = "a" }, { tags.has = "b" }] }, { duration.gt = "5m" }] }
        then = [{ action = "tag.add", tag = "x" }]

        [[rule]]
        id = "ordered"
        priority = 3
        then = [{ action = "tag.add", tag = "x" }]

        [[rule]]
        id = "chained"
        when = ["idea.kept"]
        then = [{ action = "tag.add", tag = "x" }]

        [[rule]]
        id = "emits"
        then = [{ action = "emit", event = "idea.kept", data = { n = 1 } }]

        [[rule]]
        id = "plain"
        if = { duration.gt = "5m", source.is = "droplet" }
        then = [{ action = "tag.add", tag = "x", on_error = "continue" }]
    "#,
    );
    let listed = rules::list(&l.lib, &l.index).unwrap();
    let plain: Vec<&str> = listed
        .rules
        .iter()
        .filter(|r| r.file == "mine.toml" && r.simple.is_some())
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(plain, ["plain"]);
    assert!(listed.problems.is_empty(), "{:?}", listed.problems);
}

/// Labels beyond the router's three: the person's own.
#[test]
fn a_label_of_your_own_is_made_set_by_hand_and_by_rule_and_removed() {
    use lake_core::labels;
    let l = lake("");
    let made = labels::add(&l.lib, "  Shopping   list ", None).unwrap();
    assert_eq!(
        (made.id.as_str(), made.name.as_str(), made.own),
        ("shopping-list", "Shopping list", true)
    );
    assert_eq!(
        made.color, 1,
        "the least used colour, the first when none is used"
    );
    assert!(labels::add(&l.lib, "shopping LIST", None).is_err());
    assert!(labels::add(&l.lib, "Reminder", None).is_err());
    assert!(labels::add(&l.lib, "x", Some(9)).is_err());
    let all = labels::all(&l.lib.config().unwrap().labels);
    let ids: Vec<&str> = all.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["memory", "conversation", "reminder", "shopping-list"]);

    // a rule may name it, by name or by id, in a condition and in an action
    std::fs::write(
        l.lib.rules_dir().join("mine.toml"),
        r#"
        [[rule]]
        id = "shop"
        if = { text.any_of = ["oat milk"] }
        then = [{ action = "label.add", label = "Shopping List" }]

        [[rule]]
        id = "after"
        when = ["memory.changed"]
        if = { labels.has = "shopping-list" }
        then = [{ action = "tag.add", tag = "errand" }]

        [[rule]]
        id = "nowhere"
        then = [{ action = "label.add", label = "Nowhere" }]
    "#,
    )
    .unwrap();
    let listing = rules::list(&l.lib, &l.index).unwrap();
    let wrong: Vec<_> = listing
        .problems
        .iter()
        .map(|p| (p.rule.as_deref(), p.message.as_str()))
        .collect();
    assert_eq!(
        wrong,
        [(Some("nowhere"), "action 1: Lake has no label Nowhere")]
    );
    let id = l.memory("We are out of oat milk", |m| {
        m.label_overrides.insert("reminder".into(), true);
        m.settle_labels();
    });
    let m = l.read(&id);
    assert_eq!(m.labels, ["reminder", "shopping-list"]);
    assert_eq!(
        m.tags,
        ["errand"],
        "the label a rule set started the next rule"
    );

    // by hand, like any label: off wins over the rule, on puts it on another memory
    let off = lake_core::edit::set_label(&l.lib, &l.index, None, &id, "shopping-list", Some(false))
        .unwrap();
    assert_eq!(off.labels, ["reminder"]);
    let other = l.memory("A walk by the river", |_| {});
    let on =
        lake_core::edit::set_label(&l.lib, &l.index, None, &other, "shopping-list", Some(true))
            .unwrap();
    assert_eq!(
        on.labels,
        ["memory", "shopping-list"],
        "beside what it is, not instead"
    );
    assert!(
        lake_core::edit::set_label(&l.lib, &l.index, None, &other, "nowhere", Some(true)).is_err()
    );
    assert!(l
        .index
        .label_counts()
        .unwrap()
        .contains(&("shopping-list".into(), 1)));

    // removed: off the list, the memory is not rewritten, Lake's own labels stay
    labels::remove(&l.lib, "shopping-list").unwrap();
    assert!(labels::remove(&l.lib, "reminder").is_err());
    assert!(!labels::all(&l.lib.config().unwrap().labels)
        .iter()
        .any(|l| l.id == "shopping-list"));
    assert_eq!(l.read(&other).labels, ["memory", "shopping-list"]);
}

/// Research was a label of the router's once. A library from then opens with
/// three labels: what Lake called Research is what else it is, or a Memory.
#[test]
fn a_memory_an_older_lake_called_research_is_settled_without_it() {
    use lake_core::engines::LabelScore;
    let l = lake("");
    let routed = |on: &[&str]| -> Vec<LabelScore> {
        ["memory", "conversation", "reminder", "research"]
            .iter()
            .map(|label| LabelScore {
                label: label.to_string(),
                score: if on.contains(label) { 0.9 } else { 0.1 },
                on: on.contains(label),
                evidence: None,
            })
            .collect()
    };
    let old = |on: &'static [&'static str]| {
        move |m: &mut Memory| {
            m.routing = routed(on);
            m.labels = on.iter().map(|s| s.to_string()).collect();
        }
    };
    let only = l.memory("How do heat pumps work", old(&["research"]));
    let both = l.memory(
        "Ask Anna how heat pumps work",
        old(&["reminder", "research"]),
    );
    let by_hand = l.memory("A walk by the river", |m| {
        old(&["memory"])(m);
        m.labels.push("research".into());
        m.label_overrides.insert("research".into(), true);
    });

    assert_eq!(lake_core::edit::settle_all(&l.lib, &l.index).unwrap(), 3);
    assert_eq!(l.read(&only).labels, ["memory"]);
    assert_eq!(l.read(&both).labels, ["reminder"]);
    assert!(l.read(&only).routing.iter().all(|s| s.label != "research"));
    // the index and the note follow
    let counts = l.index.label_counts().unwrap();
    assert!(counts.contains(&("memory".into(), 2)) && counts.contains(&("reminder".into(), 1)));
    let note = std::fs::read_to_string(l.lib.find_dir(&only).unwrap().join("memory.md")).unwrap();
    assert!(note.contains("\nlabels: [memory]\n"), "{note}");
    // what the person set by hand is not taken out of the file
    let m = l.read(&by_hand);
    assert_eq!(m.labels, ["memory", "research"]);
    assert_eq!(m.label_overrides.get("research"), Some(&true));
    // nothing is left to do
    assert_eq!(lake_core::edit::settle_all(&l.lib, &l.index).unwrap(), 0);
}
