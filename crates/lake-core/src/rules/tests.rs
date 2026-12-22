use std::collections::BTreeMap;

use serde_json::json;

use super::eval::{Facts, Judge};
use super::{compile, RuleSet};
use crate::events::Event;
use crate::memory::{Memory, Source};

const TEXT: &str = "Note to self: add oat milk to the list. Don’t forget Ági's café, 12 items.";
const TAG: &str = r#"then = [{ action = "tag.add", tag = "x" }]"#;

fn set(body: &str) -> RuleSet {
    let lists = BTreeMap::from([("shop".to_string(), vec!["Oat  Milk".to_string()])]);
    let not_here = "its plugin system-reminders is not loaded: not for this system";
    let offered = BTreeMap::from([
        ("needs-you.add".to_string(), None),
        ("reminders.add".to_string(), Some(not_here.to_string())),
    ]);
    compile(
        &[("t.toml".to_string(), body.to_string())],
        lists,
        &[],
        &offered,
        &crate::labels::all(&[]),
    )
}

/// One rule with this condition.
fn rule(cond: &str) -> RuleSet {
    let then = if cond.contains("<item>") {
        TAG.replace("\"x\"", "\"{{ match.item }}\"")
    } else {
        TAG.to_string()
    };
    set(&format!(
        "[[rule]]\nid = \"t\"\n{then}\n[rule.if]\n{cond}\n"
    ))
}

fn memory() -> Memory {
    let source = Source {
        kind: "file".into(),
        ..Default::default()
    };
    let mut m = Memory::new("01TEST".into(), source);
    m.title = "Shopping for Ági".into();
    m.labels = vec!["reminder".into()];
    m.tags = vec!["idea".into(), "Work".into()];
    m.duration_ms = 95_000;
    m.language = Some("en".into());
    m.started_at = Some("2026-12-21T23:30:00Z".into());
    m.extra.insert("topic".into(), json!("milk"));
    m.extra.insert("count".into(), json!(3));
    m.state.insert("mode".into(), json!("listing"));
    m
}

/// The set's rules held against the one memory of these tests.
fn judged<T>(set: &RuleSet, see: impl FnOnce(&Judge) -> T) -> T {
    let event = Event {
        seq: 1,
        at: crate::now_rfc3339(),
        kind: "memory.changed".into(),
        memory_id: Some("01TEST".into()),
        by: "user".into(),
        cause: None,
        depth: 0,
        data: json!({ "field": "label", "on": true }),
    };
    let library = json!({ "mode": "listing", "n": 2 });
    let m = memory();
    let facts = Facts {
        event: &event,
        memory: Some(&m),
        text: TEXT,
        library: library.as_object().unwrap(),
        zone: &jiff::tz::TimeZone::UTC,
        made: &Default::default(),
        about_me: "",
    };
    see(&Judge::new(set, &facts))
}

#[test]
fn every_operator_says_what_it_should() {
    let cases: &[(&str, bool)] = &[
        // words: whole words, whatever the case, accents or punctuation
        (r#"text.any_of = ["note to self"]"#, true),
        (r#"text.any_of = ["ote to"]"#, false),
        (r#"text.any_of = ["nothing", "CAFE"]"#, true),
        (r#"text.any_of = "dont forget""#, true),
        (r#"text.any_of = "list:shop""#, true),
        (r#"text.any_of = ["budget", "list:shop"]"#, true),
        (r#"text.all_of = ["oat milk", "agis cafe"]"#, true),
        (r#"text.all_of = ["oat milk", "agi"]"#, false),
        (r#"text.none_of = ["budget", "agi"]"#, true),
        (r#"text.none_of = ["budget", "12 items"]"#, false),
        (r#"title.any_of = ["agi"]"#, true),
        // patterns: found by how they start, how they end, or always tried
        (
            r#"text.matches = '(?i)ADD (?P<item>.+?) to the list'"#,
            true,
        ),
        (r#"text.matches = 'ADD (?P<item>.+?) to the list'"#, false),
        (r#"text.matches = '^\w+ to self'"#, true),
        (r#"text.matches = '\d+ items\.$'"#, true),
        (r#"text.matches = '^\d+$'"#, false),
        (r#"text.matches = '^[A-Z]\w+ \w\w '"#, true),
        (r#"title.matches = 'Ági$'"#, true),
        (r#"properties.topic.matches = '^m.lk$'"#, true),
        // values
        (r#"title.is = "Shopping for Ági""#, true),
        (r#"title.is = "shopping for ági""#, false),
        (r#"title.is_not = "Shopping""#, true),
        (r#"language.in = ["de", "en"]"#, true),
        (r#"language.in = ["de"]"#, false),
        (r#"source.is = "droplet""#, false),
        (r#"source.is = "file""#, true),
        // lists
        (r#"labels.has = "Reminder""#, true),
        (r#"labels.has = "research""#, false),
        (r#"labels.has_any = ["research", "reminder"]"#, true),
        (r#"labels.has_all = ["research", "reminder"]"#, false),
        (r#"tags.has = "work""#, true),
        (r#"tags.has_all = ["idea", "work"]"#, true),
        // numbers, lengths and times of day
        (r#"duration.gt = 90"#, true),
        (r#"duration.lt = "1m""#, false),
        (r#"duration.between = ["1m", "1m40s"]"#, true),
        (r#"duration = { gt = 60, lt = 90 }"#, false),
        (r#"time.between = ["22:00", "06:00"]"#, true),
        (r#"time.between = ["06:00", "22:00"]"#, false),
        (r#"time.gt = "23:29""#, true),
        // what hooks, rules and events left behind
        (r#"properties.topic.is = "milk""#, true),
        (r#"properties.count.is = 3"#, true),
        (r#"properties.count.gt = 3"#, false),
        (r#"properties.other.exists = false"#, true),
        (r#"state.mode.is = "listing""#, true),
        (r#"state.mode.exists = false"#, false),
        (r#"library.n.between = [1, 2]"#, true),
        (r#"library.mode.is_not = "listing""#, false),
        (r#"event.field.is = "label""#, true),
        (r#"event.on.is = true"#, true),
        (r#"event.kind.is = "memory.changed""#, true),
        (r#"event.by.in = ["user"]"#, true),
        // logic
        (
            r#"all = [{ any = [{ text.any_of = ["nothing"] }, { tags.has = "idea" }] }, { not = { source.is = "droplet" } }]"#,
            true,
        ),
        (
            r#"any = [{ text.any_of = ["nothing"] }, { not = { tags.has = "idea" } }]"#,
            false,
        ),
        ("title.exists = true\nlanguage.is = \"fr\"", false),
        ("title.exists = true\nlanguage.is = \"en\"", true),
        (r#"not = { not = { labels.has = "reminder" } }"#, true),
    ];
    for (cond, expected) in cases {
        let set = rule(cond);
        assert!(set.problems.is_empty(), "{cond}: {:?}", set.problems);
        let held = judged(&set, |j| j.holds(&set.rules[0].cond));
        assert_eq!(held, *expected, "{cond}");
    }
}

#[test]
fn a_pattern_hands_what_it_captured_to_the_actions() {
    let set = rule(r#"text.matches = '(?i)\badd (?P<item>.+?) to (?:the|my) list\b'"#);
    assert!(set.problems.is_empty(), "{:?}", set.problems);
    let captured = judged(&set, |j| j.captures(&set.rules[0]));
    assert_eq!(
        captured,
        BTreeMap::from([("item".to_string(), "oat milk".to_string())])
    );
}

#[test]
fn a_condition_can_be_read_back_line_by_line() {
    let set = rule(r#"all = [{ text.any_of = ["nothing"] }, { not = { source.is = "droplet" } }]"#);
    let why = judged(&set, |j| j.explain(&set.rules[0].cond));
    assert_eq!(
        why,
        "no  all of\nno    text any_of [\"nothing\"]\nyes   not\nno      source is \"droplet\"\n"
    );
}

#[test]
fn what_is_wrong_with_a_rule_is_said_and_only_that_rule_is_left_out() {
    let wrong: &[(&str, &str)] = &[
        (r#"if = { speaker.is = "me" }"#, "Lake has no field speaker"),
        (
            r#"if = { text.sounds_like = "x" }"#,
            "Lake has no operator sounds_like",
        ),
        (
            r#"if = { labels.matches = "x" }"#,
            "matches cannot be asked of labels",
        ),
        (r#"if = { text.has = "x" }"#, "has cannot be asked of text"),
        (
            r#"if = { duration.gt = "soon" }"#,
            "is not a length of time",
        ),
        (r#"if = { time.lt = "25:00" }"#, "is not a time of day"),
        (
            r#"if = { labels.has = "urgent" }"#,
            "Lake has no label urgent",
        ),
        (
            r#"if = { text.matches = '(?<=a)b' }"#,
            "not a regular expression Lake can run",
        ),
        (
            r#"if = { text.any_of = "list:nowhere" }"#,
            "there is no word list nowhere",
        ),
        (r#"if = { text.any_of = ["?!"] }"#, "has no word in it"),
        (r#"if = "always""#, "is not a condition"),
        (r#"unless = "x""#, "unknown field `unless`"),
        (
            r#"when = ["action.ran"]"#,
            "names that start with action. are Lake's",
        ),
        (
            r#"when = ["memory.exploded"]"#,
            "names that start with memory. are Lake's",
        ),
        (r#"when = []"#, "nothing could ever start this rule"),
    ];
    let wrong_then: &[(&str, &str)] = &[
        (
            r#"{ action = "tag.add", tag = "{{ match.item }}" }"#,
            "needs a (?P<item>",
        ),
        (
            r#"{ action = "tag.add", tag = "{{ nope }}" }"#,
            "Lake has no field nope",
        ),
        (
            r#"{ action = "tag.add", tag = "{{ title" }"#,
            "never closes it",
        ),
        (
            r#"{ action = "shell", run = "rm -rf" }"#,
            "Lake has no action shell; there are emit, state.set, tag.add, label.add, title.set, memory.add, needs-you.add, reminders.add",
        ),
        (
            r#"{ action = "reminders.add", list = "Home" }"#,
            "reminders.add cannot be used: its plugin system-reminders is not loaded: not for this system",
        ),
        (
            r#"{ action = "needs-you.add", text = "{{ nope }}" }"#,
            "Lake has no field nope",
        ),
        (
            r#"{ action = "tag.add", tag = "x", colour = "red" }"#,
            "tag.add does not take colour",
        ),
        (
            r#"{ action = "tag.add", tag = "x", on_error = "panic" }"#,
            "on_error is",
        ),
        (
            r#"{ action = "label.add", label = "urgent" }"#,
            "Lake has no label urgent",
        ),
        (
            r#"{ action = "state.set", key = "k" }"#,
            "state.set needs a value",
        ),
        (
            r#"{ action = "state.set", key = "k", value = 1, scope = "world" }"#,
            "scope is",
        ),
        (
            r#"{ action = "emit", event = "memory.ready" }"#,
            "names that start with memory. are Lake's",
        ),
        (
            r#"{ action = "emit", event = "Shopping" }"#,
            "is not an event name",
        ),
        (
            r#"{ action = "emit", event = "a.b", data = 3 }"#,
            "data is a table",
        ),
    ];
    let good = format!("[[rule]]\nid = \"good\"\n{TAG}\n");
    let mut bodies: Vec<(String, &str)> = Vec::new();
    for (line, message) in wrong {
        bodies.push((format!("id = \"a\"\n{line}\n{TAG}"), message));
    }
    for (action, message) in wrong_then {
        bodies.push((format!("id = \"a\"\nthen = [{action}]"), message));
    }
    bodies.push(("id = \"a\"\nthen = []".into(), "this rule would do nothing"));
    bodies.push((format!("id = \"Not An Id\"\n{TAG}"), "an id is lower-case"));
    bodies.push((
        format!("id = \"good\"\n{TAG}"),
        "another rule already has this id",
    ));
    for (body, message) in bodies {
        let set = set(&format!("{good}[[rule]]\n{body}\n"));
        let ids: Vec<&str> = set.rules.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["good"], "{body}");
        let errors: Vec<_> = set.errors().collect();
        assert_eq!(errors.len(), 1, "{body}: {errors:?}");
        assert!(
            errors[0].message.contains(message),
            "{body}: {}",
            errors[0].message
        );
    }
    // a file that is not TOML at all takes only itself down
    let broken = set("[[rule]\nid = ");
    assert!(broken.rules.is_empty());
    assert_eq!(broken.errors().count(), 1);
}

#[test]
fn rules_that_cannot_hold_or_feed_each_other_are_pointed_out() {
    let set = set(r#"
        [[rule]]
        id = "never"
        if = { all = [{ title.exists = true }, { tags.has_any = [] }] }
        then = [{ action = "tag.add", tag = "x" }]
        [[rule]]
        id = "ping"
        when = ["memory.ready", "game.pong"]
        then = [{ action = "emit", event = "game.ping" }]
        [[rule]]
        id = "pong"
        when = ["game.ping"]
        then = [{ action = "emit", event = "game.pong" }]
    "#);
    assert_eq!(set.errors().count(), 0);
    let said: Vec<&str> = set.problems.iter().map(|p| p.message.as_str()).collect();
    assert_eq!(
        said,
        [
            "its condition can never hold",
            "ping → pong → ping set each other off; each acts once and the chain ends there",
        ]
    );
}

#[test]
fn rules_run_by_priority_then_id_and_are_found_by_event() {
    let set = set(r#"
        [[rule]]
        id = "b"
        then = [{ action = "tag.add", tag = "x" }]
        [[rule]]
        id = "a"
        when = ["memory.ready", "memory.changed", "memory.ready"]
        then = [{ action = "tag.add", tag = "x" }]
        [[rule]]
        id = "z"
        priority = 5
        when = ["memory.changed"]
        then = [{ action = "tag.add", tag = "x" }]
    "#);
    let ids = |kind: &str| -> Vec<&str> { set.listening(kind).map(|r| r.id.as_str()).collect() };
    assert_eq!(ids("memory.ready"), ["a", "b"]);
    assert_eq!(ids("memory.changed"), ["z", "a"]);
    assert!(ids("memory.deleted").is_empty());
}
