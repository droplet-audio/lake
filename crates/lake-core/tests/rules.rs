//! Rules end to end, against a real library on disk: docs/RULES.md.
use std::time::Instant;

use lake_core::events::{BY_LAKE, MEMORY_READY};
use lake_core::index::Index;
use lake_core::memory::{Memory, Source};
use lake_core::rules;
use lake_core::transcript::{Segment, Transcript};
use lake_core::Library;
use serde_json::json;

struct Lake {
    _tmp: tempfile::TempDir,
    lib: Library,
    index: Index,
}

/// A library with these rules in `rules/mine.toml`.
fn lake(rule_file: &str) -> Lake {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    let index = Index::open(&lib).unwrap();
    std::fs::create_dir_all(lib.rule_lists_dir()).unwrap();
    // these tests are about the rules they write: Lake's own stay out of the way
    let mut cfg = lib.config().unwrap();
    cfg.rules.off = rules::DEFAULT_IDS.map(String::from).to_vec();
    cfg.save(&lib.config_path()).unwrap();
    std::fs::write(lib.rules_dir().join("mine.toml"), rule_file).unwrap();
    Lake {
        _tmp: tmp,
        lib,
        index,
    }
}

impl Lake {
    /// A finished memory that says `text`, written the way the pipeline
    /// leaves one, without telling anyone.
    fn quiet_memory(&self, text: &str) -> String {
        let id = ulid::Ulid::generate().to_string();
        let dir = self.lib.new_memory_dir(&id).unwrap();
        let source = Source {
            kind: "file".into(),
            ..Default::default()
        };
        let mut m = Memory::new(id.clone(), source);
        m.title = text.chars().take(20).collect();
        let mut t = Transcript::new("test", "test");
        t.segments.push(Segment {
            text: text.into(),
            ..Default::default()
        });
        Library::write_memory(&dir, &m).unwrap();
        Library::write_transcript(&dir, &t).unwrap();
        self.index.upsert(&dir, &m, Some(&t)).unwrap();
        id
    }

    /// The same, announced as ready and heard by the rules.
    fn memory(&self, text: &str) -> String {
        let id = self.quiet_memory(text);
        self.index
            .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
            .unwrap();
        rules::drain(&self.lib, &self.index).unwrap();
        id
    }

    fn read(&self, id: &str) -> Memory {
        Library::read_memory(&self.lib.find_dir(id).unwrap()).unwrap()
    }

    /// The log as `kind by` lines, with the step of the chain each is.
    fn log(&self) -> Vec<String> {
        let events = self.index.events_after(0, 1000).unwrap();
        events
            .iter()
            .map(|e| format!("{} {} {}", e.depth, e.kind, e.by))
            .collect()
    }

    fn state(&self) -> serde_json::Value {
        match std::fs::read(self.lib.state_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap(),
            Err(_) => json!({}),
        }
    }
}

#[test]
fn a_rule_acts_on_a_memory_once_and_writes_down_what_it_did() {
    let l = lake(
        r#"
        [[rule]]
        id = "ideas"
        when = ["memory.ready", "memory.changed"]
        if = { text.any_of = "list:idea-words" }
        then = [
          { action = "tag.add", tag = "idea" },
          { action = "state.set", key = "kind", value = "idea" },
        ]
    "#,
    );
    std::fs::write(
        l.lib.rule_lists_dir().join("idea-words.txt"),
        "# how I start one\nnote to self\nidea for\n",
    )
    .unwrap();
    let plain = l.memory("Call the dentist on Monday.");
    assert!(l.read(&plain).tags.is_empty());
    assert!(
        l.read(&plain).runs.is_empty(),
        "a rule that does not hold leaves no trace"
    );

    let id = l.memory("Note to self: paint the fence green.");
    let m = l.read(&id);
    assert_eq!(m.tags, ["idea"]);
    assert_eq!(m.state["kind"], "idea");
    assert!(m.runs["rule:ideas/1"].ok && m.runs["rule:ideas/2"].ok);
    // the note on disk and the index follow the memory
    let note = std::fs::read_to_string(l.lib.find_dir(&id).unwrap().join("memory.md")).unwrap();
    assert!(note.contains("idea"), "{note}");
    assert_eq!(
        l.log()[1..],
        [
            "0 memory.ready lake",
            "0 action.ran rule:ideas",
            "1 memory.changed rule:ideas",
            "0 action.ran rule:ideas",
            "1 memory.changed rule:ideas",
        ]
    );
    let events = l.index.events_after(1, 10).unwrap();
    assert_eq!(
        events[1].data,
        json!({ "rule": "ideas", "action": "tag.add", "n": 1, "note": "tagged idea" })
    );
    assert_eq!(events[2].data, json!({ "field": "tags", "tag": "idea" }));
    assert_eq!(events[2].cause, Some(events[0].seq));

    // it heard its own changes and every later one, and did not act again
    let before = l.read(&id).runs.clone();
    lake_core::edit::set_tags(&l.lib, &l.index, &id, vec![]).unwrap();
    assert!(
        l.read(&id).tags.is_empty(),
        "what the person took off stays off"
    );
    assert_eq!(l.read(&id).runs, before);
    assert_eq!(rules::drain(&l.lib, &l.index).unwrap(), 0);
}

#[test]
fn rules_chain_through_events_and_captures_travel_along() {
    let l = lake(
        r#"
        [[rule]]
        id = "shopping.hear"
        if = { text.matches = '(?i)\badd (?P<item>.+?) to (?:the|my) list\b' }
        then = [
          { action = "state.set", key = "item", value = "{{ match.item }}" },
          { action = "emit", event = "shopping.asked", data = { item = "{{ match.item }}", from = "{{ title }}", n = 1 } },
        ]

        [[rule]]
        id = "shopping.keep"
        when = ["shopping.asked"]
        if = { event.item.exists = true }
        then = [
          { action = "state.set", scope = "library", key = "last_item", value = "{{ event.item }}" },
          { action = "tag.add", tag = "shopping" },
          { action = "label.add", label = "Reminder" },
        ]

        [[rule]]
        id = "shopping.seen"
        when = ["memory.changed"]
        if = { all = [{ event.field.is = "tags" }, { tags.has = "shopping" }, { state.item.exists = true }] }
        then = [{ action = "state.set", key = "filed", value = true }]
    "#,
    );
    let id = l.memory("Please add oat milk to my list, thanks.");
    let m = l.read(&id);
    assert_eq!(m.state["item"], "oat milk");
    assert_eq!(m.state["filed"], true);
    assert_eq!(m.tags, ["shopping"]);
    assert_eq!(m.labels, ["reminder"]);
    assert_eq!(l.state(), json!({ "last_item": "oat milk" }));
    let events = l.index.events_after(0, 100).unwrap();
    let asked = events.iter().find(|e| e.kind == "shopping.asked").unwrap();
    assert_eq!(
        asked.data,
        json!({ "item": "oat milk", "from": "Please add oat milk ", "n": 1 })
    );
    assert_eq!((asked.depth, asked.by.as_str()), (1, "rule:shopping.hear"));
    let filed = events
        .iter()
        .rev()
        .find(|e| e.kind == "memory.changed")
        .unwrap();
    assert_eq!(
        filed.data,
        json!({ "field": "state", "key": "filed", "value": true })
    );
    assert_eq!(filed.depth, 3, "ready, asked, tagged, filed");
}

#[test]
fn rules_on_one_event_judge_the_same_snapshot_in_priority_order() {
    let l = lake(
        r#"
        [[rule]]
        id = "first"
        priority = 10
        then = [{ action = "tag.add", tag = "seen" }, { action = "state.set", key = "order", value = "first" }]

        [[rule]]
        id = "second"
        if = { not = { tags.has = "seen" } }
        then = [{ action = "state.set", key = "order", value = "{{ state.order }} then second" }]
    "#,
    );
    let m = l.read(&l.memory("Anything at all."));
    // "second" was judged before "first" tagged the memory, and ran after it
    assert_eq!(m.state["order"], "first then second");
}

#[test]
fn a_state_machine_can_span_memories() {
    let l = lake(
        r#"
        [[rule]]
        id = "list.start"
        priority = 2
        if = { text.any_of = ["start a list"] }
        then = [{ action = "state.set", scope = "library", key = "mode", value = "listing" }]

        [[rule]]
        id = "list.end"
        priority = 2
        if = { all = [{ library.mode.is = "listing" }, { text.any_of = ["end list", "end the list"] }] }
        then = [{ action = "state.set", scope = "library", key = "mode", value = "idle" }]

        [[rule]]
        id = "list.item"
        if = { all = [{ library.mode.is = "listing" }, { text.none_of = ["end list", "end the list"] }] }
        then = [{ action = "tag.add", tag = "list" }]
    "#,
    );
    let tags = |text: &str| l.read(&l.memory(text)).tags;
    assert!(tags("Buy stamps.").is_empty());
    assert!(
        tags("Okay, start a list.").is_empty(),
        "judged before the mode changed"
    );
    assert_eq!(tags("Two lemons."), ["list"]);
    assert_eq!(tags("A bag of flour."), ["list"]);
    assert!(tags("End the list.").is_empty());
    assert!(tags("Unrelated thought.").is_empty());
    assert_eq!(l.state(), json!({ "mode": "idle" }));
}

#[test]
fn the_person_wins_and_a_failed_action_stops_the_rest_unless_told_otherwise() {
    let l = lake(
        r#"
        [[rule]]
        id = "label"
        when = ["memory.changed"]
        if = { event.field.is = "title" }
        then = [{ action = "label.add", label = "conversation" }, { action = "tag.add", tag = "kept" }]

        [[rule]]
        id = "stops"
        then = [{ action = "tag.add", tag = "{{ properties.nothing }}" }, { action = "tag.add", tag = "never" }]

        [[rule]]
        id = "goes-on"
        then = [{ action = "tag.add", tag = "{{ state.nothing }} ", on_error = "continue" }, { action = "tag.add", tag = "after" }]
    "#,
    );
    let id = l.memory("Read about heat pumps.");
    let m = l.read(&id);
    assert_eq!(m.tags, ["after"]);
    assert_eq!(
        m.runs["rule:stops/1"].error.as_deref(),
        Some("the tag came out empty")
    );
    assert!(!m.runs.contains_key("rule:stops/2"));
    assert!(!m.runs["rule:goes-on/1"].ok && m.runs["rule:goes-on/2"].ok);
    let failed = l.index.events_of("action.failed", 10).unwrap();
    assert_eq!(failed.len(), 2);
    assert_eq!(failed[0].data["note"], "the tag came out empty");

    // a label the person turned off is not put back by a rule
    lake_core::edit::set_label(&l.lib, &l.index, None, &id, "conversation", Some(false)).unwrap();
    let m = lake_core::edit::set_title(&l.lib, &l.index, &id, "Heat pumps").unwrap();
    assert!(!m.labels.contains(&"conversation".to_string()));
    assert!(m.runs["rule:label/1"].ok, "leaving it off is not a failure");
    assert_eq!(
        m.tags,
        ["after", "kept"],
        "the edit hands back the memory as the rules left it"
    );
}

#[test]
fn rules_that_feed_each_other_stop() {
    let ring = r#"
        [[rule]]
        id = "ping"
        when = ["droplet.connected", "game.pong"]
        then = [{ action = "emit", event = "game.ping" }, { action = "emit", event = "game.ping" }]

        [[rule]]
        id = "pong"
        when = ["game.ping"]
        then = [{ action = "emit", event = "game.pong" }]
    "#;
    let l = lake(ring);
    // no memory keeps the record here: each rule acts once per chain
    l.index
        .emit("droplet.connected", None, BY_LAKE, json!({}))
        .unwrap();
    assert_eq!(rules::drain(&l.lib, &l.index).unwrap(), 2);
    let kinds = |l: &Lake| -> Vec<String> {
        let events = l.index.events_after(0, 1000).unwrap();
        events
            .into_iter()
            .map(|e| e.kind)
            .filter(|k| !k.starts_with("action."))
            .collect()
    };
    assert_eq!(
        kinds(&l),
        ["droplet.connected", "game.ping", "game.ping", "game.pong"]
    );
    // a new chain is a new go
    l.index
        .emit("droplet.connected", None, BY_LAKE, json!({}))
        .unwrap();
    assert_eq!(rules::drain(&l.lib, &l.index).unwrap(), 2);

    // a line of rules, each waking the next, ends after eight steps
    let mut line = String::new();
    for n in 0..12 {
        let when = if n == 0 {
            "memory.ready".to_string()
        } else {
            format!("line.step{n}")
        };
        line += &format!(
            "[[rule]]\nid = \"line{n:02}\"\nwhen = [\"{when}\"]\nthen = [{{ action = \"emit\", event = \"line.step{}\" }}]\n",
            n + 1
        );
    }
    let l = lake(&line);
    let id = l.memory("Go.");
    let fired: Vec<String> = l.read(&id).runs.keys().cloned().collect();
    assert_eq!(fired.len(), 9, "{fired:?}");
    let log = l.log();
    assert_eq!(
        log[log.len() - 3..],
        [
            "8 line.step8 rule:line07",
            "8 action.ran rule:line08",
            "8 rule.loop rule:line08"
        ]
    );
    let stopped = &l.index.events_of("rule.loop", 1).unwrap()[0];
    assert_eq!(
        stopped.data,
        json!({ "rule": "line08", "event": "line.step9" })
    );
}

#[test]
fn a_broken_rule_or_a_switched_off_one_does_not_run_and_the_rest_do() {
    let l = lake(
        r#"
        [[rule]]
        id = "broken"
        if = { speaker.is = "me" }
        then = [{ action = "tag.add", tag = "broken" }]

        [[rule]]
        id = "off"
        then = [{ action = "tag.add", tag = "off" }]

        [[rule]]
        id = "fine"
        then = [{ action = "tag.add", tag = "fine" }]
    "#,
    );
    rules::set_on(&l.lib, "off", false).unwrap();
    assert!(rules::set_on(&l.lib, "nope", false).is_err());
    let set = rules::load(&l.lib).unwrap();
    assert_eq!(set.errors().count(), 1);
    assert!(!set.rule("off").unwrap().on);
    assert_eq!(l.read(&l.memory("One.")).tags, ["fine"]);

    rules::set_on(&l.lib, "off", true).unwrap();
    assert_eq!(
        l.read(&l.memory("Two.")).tags,
        ["fine", "off"],
        "by id when priorities tie"
    );
    assert_eq!(
        l.lib.config().unwrap().rules.off.len(),
        rules::DEFAULT_IDS.len()
    );
}

#[test]
fn testing_a_rule_writes_nothing_and_explaining_says_why() {
    let l = lake(
        r#"
        [[rule]]
        id = "ideas"
        if = { any = [{ text.any_of = ["note to self"] }, { title.matches = '^Idea' }] }
        then = [{ action = "tag.add", tag = "idea" }, { action = "emit", event = "idea.kept" }]

        [[rule]]
        id = "count"
        when = ["idea.kept"]
        then = [{ action = "state.set", scope = "library", key = "ideas", value = 1 }]

        [[rule]]
        id = "long"
        if = { duration.gt = "5m" }
        then = [{ action = "tag.add", tag = "long" }]
    "#,
    );
    let id = l.quiet_memory("Note to self: remind me to learn to juggle.");
    let before = (l.read(&id).runs, l.read(&id).tags, l.log(), l.state());
    let steps = rules::test(&l.lib, &l.index, &id, "memory.ready").unwrap();
    let told: Vec<String> = steps
        .iter()
        .flat_map(|s| {
            let fired = s.fired.iter().flat_map(|f| {
                f.acted
                    .iter()
                    .map(move |a| format!("{}: {}", f.rule, a.note))
            });
            std::iter::once(s.event.kind.clone())
                .chain(fired)
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        told,
        [
            "memory.ready",
            "ideas: tagged idea",
            "ideas: emitted idea.kept",
            "memory.changed",
            "idea.kept",
            "count: set library.ideas to 1",
        ]
    );
    assert_eq!(
        (l.read(&id).runs, l.read(&id).tags, l.log(), l.state()),
        before
    );

    // nothing acted yet: explain shows the rules that hold, and any rule asked for
    let held = rules::explain(&l.lib, &l.index, &id, None).unwrap();
    let on: Vec<&str> = held
        .iter()
        .filter(|e| e.on)
        .map(|e| e.rule.as_str())
        .collect();
    assert_eq!(on, ["count", "ideas"], "count has no condition");
    // a rule that is off is shown too, as off
    assert_eq!(held.iter().filter(|e| !e.on).count(), 1);
    assert!(held[0].holds && held[0].ran.is_empty());
    let long = &rules::explain(&l.lib, &l.index, &id, Some("long")).unwrap()[0];
    assert!(!long.holds);
    assert_eq!(long.why, "no  duration gt \"5m\"\n");
    assert!(rules::explain(&l.lib, &l.index, &id, Some("nope")).is_err());

    // once it has run, explain says so, and test still plays it from the start
    l.index
        .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
        .unwrap();
    rules::drain(&l.lib, &l.index).unwrap();
    let ideas = &rules::explain(&l.lib, &l.index, &id, Some("ideas")).unwrap()[0];
    let ran: Vec<(&str, bool)> = ideas.ran.iter().map(|(a, r)| (a.as_str(), r.ok)).collect();
    assert_eq!(ran, [("tag.add", true), ("emit", true)]);
    assert!(ideas
        .why
        .starts_with("yes any of\nyes   text any_of [\"note to self\"]\nno    title matches"));
    let again = rules::test(&l.lib, &l.index, &id, "memory.ready").unwrap();
    assert_eq!(again[0].fired[0].acted[0].note, "already tagged idea");
}

#[test]
fn an_event_is_handed_to_the_rules_once() {
    let l = lake("[[rule]]\nid = \"t\"\nthen = [{ action = \"tag.add\", tag = \"x\" }]\n");
    let id = l.quiet_memory("One.");
    let ready = l
        .index
        .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
        .unwrap();
    // someone else took it first: this drain leaves it alone
    assert!(l.index.claim(rules::CONSUMER, ready.seq).unwrap());
    assert!(!l.index.claim(rules::CONSUMER, ready.seq).unwrap());
    assert_eq!(rules::drain(&l.lib, &l.index).unwrap(), 0);
    assert!(l.read(&id).tags.is_empty());

    // a library without rules keeps up with the log all the same
    let empty = lake("");
    empty.memory("One.");
    assert_eq!(
        empty.index.cursor(rules::CONSUMER).unwrap(),
        empty.index.last_event_seq().unwrap()
    );
}

/// The promise in docs/RULES.md: thousands of rules cost one pass over the
/// text. 5,000 rules (20,000 phrases, 2,000 patterns) against an hour of
/// speech, in an unoptimised build on a shared CI machine.
#[test]
fn five_thousand_rules_judge_an_hour_of_speech_in_a_blink() {
    const WORDS: [&str; 24] = [
        "the", "meeting", "about", "tomorrow", "remind", "me", "to", "call", "list", "add", "milk",
        "project", "we", "should", "think", "lake", "note", "self", "idea", "budget", "when",
        "you", "get", "chance",
    ];
    // an hour at 150 words a minute
    let (mut text, mut seed) = (String::new(), 12345u64);
    for i in 0..9000 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        text += WORDS[(seed >> 33) as usize % WORDS.len()];
        text += if i % 17 == 16 { ". " } else { " " };
    }
    text += "Add oat milk to my list number 4242. Remember the quarterly zebra 75 report, and zebra 79.";

    let mut file = String::new();
    for n in 0..5000 {
        let cond = match n % 5 {
            0 | 1 => format!(
                r#"text.any_of = ["quarterly zebra {n}", "{} {} x{n}", "y{n} {}", "list:shared"]"#,
                WORDS[n % 24],
                WORDS[n / 24 % 24],
                WORDS[n % 7]
            ),
            2 => format!(
                r#"text.matches = '(?i)\badd (?P<item>.+?) to (?:the|my) list number {n}\b'"#
            ),
            3 => {
                format!(r#"text.matches = '\b(?:idea|thought) (?:for|about) topic{n} (?P<t>\w+)'"#)
            }
            _ => format!(
                r#"all = [{{ any = [{{ labels.has = "reminder" }}, {{ text.all_of = ["zebra {n}", "milk"] }}] }}, {{ not = {{ duration.gt = "2h" }} }}]"#
            ),
        };
        file += &format!(
            "[[rule]]\nid = \"r{n}\"\nwhen = [\"memory.ready\", \"memory.changed\"]\nthen = [{{ action = \"state.set\", key = \"r{n}\", value = true }}]\n[rule.if]\n{cond}\n"
        );
    }
    let l = lake(&file);
    let shared: String = (0..5000)
        .map(|n| format!("shared phrase number {n}\n"))
        .collect();
    std::fs::write(l.lib.rule_lists_dir().join("shared.txt"), shared).unwrap();

    let started = Instant::now();
    let set = rules::load(&l.lib).unwrap();
    let compiled = started.elapsed();
    let on = set.rules.iter().filter(|r| r.on).count();
    assert_eq!((on, set.problems.len()), (5000, 0));

    let id = l.quiet_memory(&text);
    l.index
        .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
        .unwrap();
    let started = Instant::now();
    let fired = rules::drain(&l.lib, &l.index).unwrap();
    let judged = started.elapsed();
    let hit: Vec<String> = l.read(&id).state.keys().cloned().collect();
    assert_eq!(
        hit,
        ["r4242", "r75", "r79"],
        "a pattern, a phrase, a nested rule"
    );
    assert_eq!(fired, 3);
    eprintln!("5,000 rules: compiled in {compiled:?}, judged and acted in {judged:?}");
    // measured at 0.7 s and 0.14 s in a debug build; the limits leave room for a slow machine
    assert!(compiled.as_secs_f32() < 5.0, "compiling took {compiled:?}");
    assert!(judged.as_secs_f32() < 2.0, "judging took {judged:?}");
}

#[test]
fn a_tag_a_rule_added_finds_the_memory_again() {
    let l = lake(
        r#"
[[rule]]
id = "ideas"
if = { text.any_of = ["idea"] }
then = [{ action = "tag.add", tag = "Idea" }]
"#,
    );
    let first = l.memory("an idea about the gasket");
    l.memory("call the dentist");
    let second = l.memory("another idea, for the case");
    let found: Vec<String> = l
        .index
        .with_tag("idea", 10)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(found.len(), 2);
    assert!(found.contains(&first) && found.contains(&second));
    assert_eq!(l.index.with_tag("idea", 1).unwrap().len(), 1);
    assert!(l.index.with_tag("ide", 10).unwrap().is_empty());
}
