//! Rules whose steps name results: docs/RULES.md, "Steps and results".
#![cfg(unix)]
use lake_core::events::{BY_LAKE, MEMORY_READY};
use lake_core::index::Index;
use lake_core::memory::{Memory, Source};
use lake_core::transcript::{Segment, Transcript};
use lake_core::{needs, rules, Library};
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
    let mut cfg = lib.config().unwrap();
    cfg.rules.off = rules::DEFAULT_IDS.map(String::from).to_vec();
    cfg.save(&lib.config_path()).unwrap();
    std::fs::create_dir_all(lib.rules_dir()).unwrap();
    std::fs::write(lib.rules_dir().join("mine.toml"), rule_file).unwrap();
    Lake {
        _tmp: tmp,
        lib,
        index,
    }
}

impl Lake {
    /// A script in the library's `scripts` that notes each time it runs in
    /// `<name>.ran` and then does `body`.
    fn script(&self, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let dir = self.lib.scripts_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let ran = self.lib.root.join(format!("{name}.ran"));
        let text = format!(
            "#!/bin/sh\ncat > /dev/null\necho x >> '{}'\n{body}\n",
            ran.display()
        );
        std::fs::write(dir.join(name), text).unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// How often a script ran.
    fn ran(&self, name: &str) -> usize {
        std::fs::read_to_string(self.lib.root.join(format!("{name}.ran")))
            .map_or(0, |s| s.lines().count())
    }

    fn memory(&self, title: &str) -> String {
        let id = ulid::Ulid::generate().to_string();
        let dir = self.lib.new_memory_dir(&id).unwrap();
        let source = Source {
            kind: "file".into(),
            ..Default::default()
        };
        let mut m = Memory::new(id.clone(), source);
        m.title = title.into();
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

    fn dir(&self, id: &str) -> std::path::PathBuf {
        self.lib.find_dir(id).unwrap()
    }

    fn read(&self, id: &str) -> Memory {
        Library::read_memory(&self.dir(id)).unwrap()
    }

    /// Change the memory on disk behind Lake's back, as a crash would leave it.
    fn tamper(&self, id: &str, with: impl FnOnce(&mut Memory)) {
        let mut m = self.read(id);
        with(&mut m);
        Library::write_memory(&self.dir(id), &m).unwrap();
    }

    fn states(&self, id: &str) -> Vec<String> {
        self.read(id)
            .runs
            .iter()
            .filter(|(k, _)| k.starts_with("rule:"))
            .map(|(k, run)| format!("{k} {}", run.state.as_deref().unwrap_or("-")))
            .collect()
    }

    fn open(&self) -> Vec<String> {
        needs::open(&self.lib)
            .unwrap()
            .into_iter()
            .map(|n| n.text)
            .collect()
    }
}

const SKIS: &str = r#"
    [[rule]]
    id = "skis"
    title = "Ski deals"

    [[rule.then]]
    action = "script.run"
    script = "report.sh"
    into = "report"

    [[rule.then]]
    action = "script.run"
    script = "pick.sh"
    said = "{{ report }}"
    into = "pick"

    [[rule.then]]
    action = "needs-you.add"
    text = "Deals are in: {{ pick.Name }} at {{ pick.Price }} ({{ report.title }})"
"#;

fn skis() -> Lake {
    let l = lake(SKIS);
    l.script(
        "report.sh",
        r#"printf '%s' '{"result":{"title":"Skis","body":"Pick the Maverick at $449.99.","sources":["https://evo.com/m"]}}'"#,
    );
    l.script(
        "pick.sh",
        r#"printf '%s' '{"result":{"Name":"Maverick","Price":449.99}}'"#,
    );
    l
}

#[test]
fn a_later_step_reads_what_an_earlier_step_made_from_its_file() {
    let l = skis();
    let id = l.memory("Find me skis");
    assert_eq!(
        l.states(&id),
        ["rule:skis/1 done", "rule:skis/2 done", "rule:skis/3 done"]
    );
    assert_eq!(l.open(), ["Deals are in: Maverick at 449.99 (Skis)"]);
    let report = std::fs::read_to_string(l.dir(&id).join("runs/skis/1-report.md")).unwrap();
    assert!(report.starts_with("---\ntitle: \"Skis\"\nsources:\n  - \"https://evo.com/m\"\n---\n"));
    assert!(
        report.ends_with("Pick the Maverick at $449.99.\n"),
        "{report}"
    );
    let pick = std::fs::read_to_string(l.dir(&id).join("runs/skis/2-pick.json")).unwrap();
    let pick: serde_json::Value = serde_json::from_str(&pick).unwrap();
    assert_eq!(
        pick["fields"][1],
        json!({ "name": "Price", "value": 449.99 })
    );
    let m = l.read(&id);
    assert_eq!(
        m.runs["rule:skis/1"].result.as_deref(),
        Some("runs/skis/1-report.md")
    );
    assert_eq!(m.runs["rule:skis/1"].steps, Some(3));
    // the log says how each step went and what it made
    let ran = l.index.events_of("action.ran", 10).unwrap();
    assert!(ran
        .iter()
        .any(|e| e.data["state"] == "done" && e.data["into"] == "report"));
    // once per memory, as ever
    l.index
        .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
        .unwrap();
    rules::drain(&l.lib, &l.index).unwrap();
    assert_eq!(rules::resume(&l.lib, &l.index).unwrap(), 0);
    assert_eq!((l.ran("report.sh"), l.ran("pick.sh")), (1, 1));
}

#[test]
fn a_run_cut_short_between_steps_goes_on_at_the_right_step() {
    let l = skis();
    let id = l.memory("Find me skis");
    // as if Lake had stopped after step 1: nothing of steps 2 and 3 is there
    l.tamper(&id, |m| {
        m.runs.remove("rule:skis/2");
        m.runs.remove("rule:skis/3");
        m.needs.clear();
    });
    std::fs::remove_file(l.dir(&id).join("runs/skis/2-pick.json")).unwrap();
    assert_eq!(rules::resume(&l.lib, &l.index).unwrap(), 2);
    assert_eq!(
        l.states(&id),
        ["rule:skis/1 done", "rule:skis/2 done", "rule:skis/3 done"]
    );
    assert_eq!(l.ran("report.sh"), 1, "step 1 is not run again");
    assert_eq!(l.ran("pick.sh"), 2);
    assert_eq!(l.open(), ["Deals are in: Maverick at 449.99 (Skis)"]);
    assert_eq!(rules::resume(&l.lib, &l.index).unwrap(), 0);
}

#[test]
fn a_step_that_may_have_run_is_never_run_again_without_the_person() {
    let l = skis();
    let id = l.memory("Find me skis");
    // as if Lake had stopped while step 2's program was running
    l.tamper(&id, |m| {
        let run = m.runs.get_mut("rule:skis/2").unwrap();
        run.state = Some("started".into());
        run.ok = false;
        m.runs.remove("rule:skis/3");
        m.needs.clear();
    });
    for _ in 0..2 {
        assert_eq!(rules::resume(&l.lib, &l.index).unwrap(), 0);
        assert_eq!(l.ran("pick.sh"), 1, "not started a second time");
        assert_eq!(l.states(&id)[1], "rule:skis/2 unknown");
    }
    let open = needs::open(&l.lib).unwrap();
    assert_eq!(open.len(), 1);
    assert!(
        open[0].text.contains("step 2 may have been done"),
        "{}",
        open[0].text
    );
    let ask = open[0].ask.clone().unwrap();
    assert_eq!(
        (ask.kind.as_str(), ask.rule.as_str(), ask.step),
        ("unknown", "skis", 2)
    );
    assert_eq!(l.index.events_of("action.waiting", 10).unwrap().len(), 1);

    // the person checked: it was done. The run goes on with step 3
    rules::mark_done(&l.lib, &l.index, &id, "skis").unwrap();
    assert_eq!(l.ran("pick.sh"), 1);
    assert_eq!(l.states(&id)[1..], ["rule:skis/2 done", "rule:skis/3 done"]);
    assert_eq!(l.open(), ["Deals are in: Maverick at 449.99 (Skis)"]);
}

#[test]
fn a_failed_step_asks_and_retrying_reuses_what_the_person_made_of_the_results() {
    let l = skis();
    l.script("pick.sh", "echo 'the shop is closed' >&2\nexit 1");
    let id = l.memory("Find me skis");
    assert_eq!(l.states(&id), ["rule:skis/1 done", "rule:skis/2 failed"]);
    let open = needs::open(&l.lib).unwrap();
    assert!(
        open[0].text.starts_with("Ski deals stopped at step 2: ")
            && open[0].text.contains("the shop is closed"),
        "{}",
        open[0].text
    );
    assert_eq!(open[0].ask.as_ref().unwrap().kind, "failed");
    assert_eq!(
        rules::resume(&l.lib, &l.index).unwrap(),
        0,
        "a failed step waits for the person"
    );

    // the person rewrites the report, mends the script and retries
    let report = l.dir(&id).join("runs/skis/1-report.md");
    std::fs::write(&report, "Take the Bent 100 instead.\n").unwrap();
    let seen = l.lib.root.join("seen.json");
    let body = format!(
        "#!/bin/sh\ncat > '{}'\nprintf '%s' '{{\"result\":{{\"Name\":\"Bent\",\"Price\":399}}}}'\n",
        seen.display()
    );
    std::fs::write(l.lib.scripts_dir().join("pick.sh"), body).unwrap();
    rules::retry(&l.lib, &l.index, &id, "skis", None).unwrap();
    assert_eq!(l.ran("report.sh"), 1, "the steps above are not run again");
    let told: serde_json::Value = serde_json::from_slice(&std::fs::read(&seen).unwrap()).unwrap();
    assert_eq!(told["args"]["said"], "Take the Bent 100 instead.");
    assert_eq!(
        l.open(),
        ["Deals are in: Bent at 399 ()"],
        "the card of the failure is gone"
    );

    // from step 1 again: the report the person changed is kept, the new one goes beside it
    rules::retry(&l.lib, &l.index, &id, "skis", Some(1)).unwrap();
    assert_eq!(l.ran("report.sh"), 2);
    assert_eq!(
        std::fs::read_to_string(&report).unwrap(),
        "Take the Bent 100 instead.\n"
    );
    assert!(l.dir(&id).join("runs/skis/1-report.new.md").exists());
    assert!(
        l.open().iter().any(|t| t.contains("you had changed it")),
        "{:?}",
        l.open()
    );
    let told: serde_json::Value = serde_json::from_slice(&std::fs::read(&seen).unwrap()).unwrap();
    assert_eq!(
        told["args"]["said"], "Take the Bent 100 instead.",
        "the person's version is used"
    );

    // undo takes Lake's files and cards and leaves what the person wrote
    rules::undo(&l.lib, &l.index, &id, "skis").unwrap();
    assert!(l.open().is_empty(), "{:?}", l.open());
    assert!(!l.dir(&id).join("runs/skis/2-pick.json").exists());
    assert!(report.exists());
    assert!(rules::retry(&l.lib, &l.index, &id, "skis", Some(7)).is_err());
}

#[test]
fn trying_a_rule_on_paper_reuses_the_last_real_result_and_writes_nothing() {
    let l = skis();
    let id = l.memory("Find me skis");
    let before = std::fs::read(l.dir(&id).join("memory.json")).unwrap();
    let steps = rules::test(&l.lib, &l.index, &id, MEMORY_READY).unwrap();
    let acted = &steps[0].fired[0].acted;
    assert_eq!(acted.len(), 3);
    assert!(acted[0].reused.is_some());
    assert_eq!(acted[0].into.as_deref(), Some("report"));
    assert!(
        acted[2]
            .note
            .contains("Deals are in: Maverick at 449.99 (Skis)"),
        "{}",
        acted[2].note
    );
    assert_eq!(
        (l.ran("report.sh"), l.ran("pick.sh")),
        (1, 1),
        "nothing is run on paper"
    );
    assert_eq!(
        std::fs::read(l.dir(&id).join("memory.json")).unwrap(),
        before
    );

    // a memory the rule never ran on has nothing to reuse: the step says so
    let l = lake(&SKIS.replace(
        "id = \"skis\"",
        "id = \"skis\"\nif = { text.any_of = \"never\" }",
    ));
    let id = l.memory("Find me skis");
    std::fs::write(l.lib.rules_dir().join("mine.toml"), SKIS).unwrap();
    l.script("report.sh", "");
    l.script("pick.sh", "");
    let steps = rules::test(&l.lib, &l.index, &id, MEMORY_READY).unwrap();
    let acted = &steps[0].fired[0].acted;
    assert!(acted[0].reused.is_none());
    assert!(format!("{:?}", acted[0].made).contains("made when the rule really runs"));
    assert!(!l.dir(&id).join("runs").exists());
}

#[test]
fn a_rule_that_names_no_result_runs_as_it_always_has() {
    let l = lake(
        r#"
        [[rule]]
        id = "plain"
        then = [{ action = "script.run", script = "report.sh" }, { action = "tag.add", tag = "seen" }]
    "#,
    );
    l.script(
        "report.sh",
        r#"printf '%s' '{"result":"a report nobody asked to keep"}'"#,
    );
    let id = l.memory("Anything");
    let m = l.read(&id);
    assert_eq!(l.states(&id), ["rule:plain/1 -", "rule:plain/2 -"]);
    assert!(m
        .runs
        .values()
        .all(|run| run.result.is_none() && run.event.is_none()));
    assert!(!l.dir(&id).join("runs").exists());
    assert_eq!(rules::resume(&l.lib, &l.index).unwrap(), 0);
    assert!(rules::retry(&l.lib, &l.index, &id, "plain", None)
        .unwrap_err()
        .to_string()
        .contains("has no steps to go back to"));
    let text = std::fs::read_to_string(l.dir(&id).join("memory.json")).unwrap();
    assert!(
        !text.contains("\"state\": \"done\"") && !text.contains("\"steps\""),
        "{text}"
    );
}

#[test]
fn a_rule_file_that_is_not_a_straight_list_of_steps_is_refused_by_name() {
    let wrong: &[(&str, &str)] = &[
        (
            r#"{ action = "needs-you.add", text = "{{ report }}" }, { action = "script.run", script = "a", into = "report" }"#,
            "action 1: {{ report }} reads what a later step makes",
        ),
        (
            r#"{ action = "script.run", script = "a", into = "report", said = "{{ report.title }}" }"#,
            "reads what a later step makes",
        ),
        (
            r#"{ action = "script.run", script = "a", into = "report" }, { action = "script.run", script = "b", into = "report" }"#,
            "action 2: an earlier step already calls its result report",
        ),
        (
            r#"{ action = "tag.add", tag = "x", into = "tagged" }"#,
            "tag.add makes nothing",
        ),
        (
            r#"{ action = "needs-you.add", into = "card" }"#,
            "needs-you.add makes nothing",
        ),
        (
            r#"{ action = "script.run", script = "a", into = "my report" }"#,
            "letters, digits and _ only",
        ),
        (
            r#"{ action = "script.run", script = "a", into = "title" }"#,
            "would hide Lake's own {{ title }}",
        ),
        (
            r#"{ action = "script.run", script = "a", into = "report" }, { action = "needs-you.add", text = "{{ reprot }}" }"#,
            "no earlier step makes reprot either",
        ),
        (
            r#"{ action = "script.run", script = "a", if = { labels.has = "x" } }"#,
            "has no branches",
        ),
        (
            r#"{ action = "script.run", script = "a", for_each = [{ action = "tag.add", tag = "x" }] }"#,
            "has no loops",
        ),
        (
            r#"{ action = "script.run", script = "a", parallel = [{ action = "tag.add", tag = "x" }] }"#,
            "has no parallel steps",
        ),
    ];
    for (then, message) in wrong {
        let l = lake(&format!("[[rule]]\nid = \"r\"\nthen = [{then}]\n"));
        let set = rules::load(&l.lib).unwrap();
        let said: Vec<&str> = set.errors().map(|p| p.message.as_str()).collect();
        assert!(said.iter().any(|m| m.contains(message)), "{then}: {said:?}");
        assert!(set.rule("r").is_none());
    }
}

const SEND: &str = r#"
    [[rule]]
    id = "tell"
    title = "Tell the team"

    [[rule.then]]
    action = "script.run"
    script = "report.sh"
    into = "report"

    [[rule.then]]
    action = "script.run"
    script = "send.sh"
    to = "team"
    words = "{{ report }}"
    ask_first = true
    into = "reply"

    [[rule.then]]
    action = "needs-you.add"
    text = "Sent. They said: {{ reply }}"
"#;

/// A library with the rule above, a script that makes a report and a
/// stand-in for something that sends: it keeps what it was handed.
fn sender() -> (Lake, std::path::PathBuf) {
    let l = lake(SEND);
    l.script(
        "report.sh",
        r#"printf '%s' '{"result":"We ship on Friday."}'"#,
    );
    let sent = l.lib.root.join("sent.json");
    let body = format!(
        "#!/bin/sh\ncat > '{}'\necho x >> '{}'\nprintf '%s' '{{\"result\":\"thanks\"}}'\n",
        sent.display(),
        l.lib.root.join("send.sh.ran").display()
    );
    std::fs::write(l.lib.scripts_dir().join("send.sh"), body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(l.lib.scripts_dir().join("send.sh"), mode).unwrap();
    (l, sent)
}

#[test]
fn a_step_that_asks_first_waits_and_sends_exactly_what_the_person_saw() {
    let (l, sent) = sender();
    let id = l.memory("Tell the team when we ship");
    assert_eq!(l.states(&id), ["rule:tell/1 done", "rule:tell/2 waiting"]);
    assert_eq!(l.ran("send.sh"), 0, "nothing is sent before the yes");
    let open = needs::open(&l.lib).unwrap();
    assert_eq!(open.len(), 1);
    assert!(open[0]
        .text
        .starts_with("Tell the team is ready to send step 2 (script.run)"));
    let ask = open[0].ask.clone().unwrap();
    assert_eq!(
        (ask.kind.as_str(), ask.step, ask.reach.as_deref()),
        ("approve", 2, Some("others"))
    );
    // the card and Rule runs show the same values, read from the memory's folder
    let values = rules::waiting_values(&l.lib, &id, "tell").unwrap();
    let shown: Vec<_> = values
        .iter()
        .map(|f| (f.name.as_str(), f.value.clone()))
        .collect();
    assert_eq!(
        shown,
        [
            ("script", json!("send.sh")),
            ("to", json!("team")),
            ("words", json!("We ship on Friday."))
        ]
    );
    let log = rules::activity(&l.lib, &l.index, Some(&id), 10).unwrap();
    let waiting = &log[0].did[1];
    assert_eq!(
        (waiting.step, waiting.state.as_deref()),
        (2, Some("waiting"))
    );
    assert_eq!(waiting.values, values);
    // quitting and starting again does not send it either
    assert_eq!(rules::resume(&l.lib, &l.index).unwrap(), 0);
    assert_eq!(l.ran("send.sh"), 0);

    // the person changes a value, then says yes
    assert!(rules::set_value(&l.lib, &id, "tell", "cc", json!("x")).is_err());
    rules::set_value(&l.lib, &id, "tell", "words", json!("We ship on Monday.")).unwrap();
    rules::approve(&l.lib, &l.index, &id, "tell", false).unwrap();
    let told: serde_json::Value = serde_json::from_slice(&std::fs::read(&sent).unwrap()).unwrap();
    assert_eq!(
        told["args"],
        json!({ "script": "send.sh", "to": "team", "words": "We ship on Monday." })
    );
    assert_eq!(l.ran("send.sh"), 1);
    assert_eq!(l.states(&id)[1..], ["rule:tell/2 done", "rule:tell/3 done"]);
    assert_eq!(
        l.open(),
        ["Sent. They said: thanks"],
        "the card is gone, the run went on"
    );
    let log = rules::activity(&l.lib, &l.index, Some(&id), 10).unwrap();
    let steps: Vec<_> = log[0]
        .did
        .iter()
        .map(|d| (d.step, d.state.as_deref()))
        .collect();
    assert_eq!(
        steps,
        [(1, Some("done")), (2, Some("done")), (3, Some("done"))]
    );
    assert_eq!(log[0].did[1].values[2].by.as_deref(), Some("you"));
    assert!(
        rules::approve(&l.lib, &l.index, &id, "tell", false).is_err(),
        "only once"
    );
    assert_eq!(l.ran("send.sh"), 1);

    // it asks again for the next memory, until the person says it need not
    let second = l.memory("Tell the team again");
    assert_eq!(l.states(&second)[1], "rule:tell/2 waiting");
    rules::approve(&l.lib, &l.index, &second, "tell", true).unwrap();
    assert_eq!(l.lib.config().unwrap().rules.ask_off, ["tell/2"]);
    let third = l.memory("And once more");
    assert_eq!(l.states(&third).len(), 3);
    assert_eq!(l.ran("send.sh"), 3);
    rules::ask_again(&l.lib, "tell", 2).unwrap();
    let fourth = l.memory("And now ask");
    assert_eq!(l.states(&fourth)[1], "rule:tell/2 waiting");

    // undo takes the values file with the rest
    rules::undo(&l.lib, &l.index, &fourth, "tell").unwrap();
    assert!(!l.dir(&fourth).join("runs").exists());
    assert!(needs::open(&l.lib)
        .unwrap()
        .iter()
        .all(|n| n.memory_id != fourth));
}

#[test]
fn saying_no_ends_the_run_and_keeps_the_results() {
    let (l, _sent) = sender();
    let id = l.memory("Tell the team when we ship");
    rules::reject(&l.lib, &l.index, &id, "tell").unwrap();
    assert_eq!(l.states(&id), ["rule:tell/1 done", "rule:tell/2 declined"]);
    assert_eq!(l.ran("send.sh"), 0);
    assert!(l.open().is_empty());
    assert!(l.dir(&id).join("runs/tell/1-report.md").exists());
    assert_eq!(rules::resume(&l.lib, &l.index).unwrap(), 0);
    assert!(rules::reject(&l.lib, &l.index, &id, "tell").is_err());
    let log = rules::activity(&l.lib, &l.index, Some(&id), 10).unwrap();
    assert_eq!(log[0].did[1].state.as_deref(), Some("declined"));
    // a change of mind is the person's own act
    rules::retry(&l.lib, &l.index, &id, "tell", Some(2)).unwrap();
    assert_eq!(l.states(&id)[1], "rule:tell/2 waiting");

    // on paper nothing waits and nothing is sent: the values are shown
    let steps = rules::test(&l.lib, &l.index, &id, MEMORY_READY).unwrap();
    let acted = &steps[0].fired[0].acted;
    assert_eq!(acted.len(), 3);
    assert_eq!(acted[1].values[2].value, json!("We ship on Friday."));
    assert_eq!(l.ran("send.sh"), 0);

    let l = lake(
        "[[rule]]\nid = \"r\"\nthen = [{ action = \"tag.add\", tag = \"x\", ask_first = true }]\n",
    );
    let set = rules::load(&l.lib).unwrap();
    assert!(set
        .errors()
        .any(|p| p.message.contains("sends nothing outside Lake")));
}
