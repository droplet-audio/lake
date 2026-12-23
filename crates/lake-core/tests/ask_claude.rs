//! Ask Claude (docs/CONNECTIONS.md) against a stand-in for Anthropic's
//! service. Nothing here reaches the real one, and no real key exists:
//! the request and answer shapes are the ones Anthropic documents.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Once};

use lake_core::connections::{self, anthropic, Http, HttpError, Request, Response};
use lake_core::events::{BY_LAKE, MEMORY_READY};
use lake_core::index::Index;
use lake_core::memory::{Memory, Run, Source};
use lake_core::rules::made::{self, Made};
use lake_core::transcript::{Segment, Transcript};
use lake_core::{needs, rules, Library};
use serde_json::{json, Value};

const KEY: &str = "sk-ant-stand-in-77c1";
static WIRE: Mutex<Vec<Request>> = Mutex::new(Vec::new());

fn answer(status: u16, headers: &[(&str, &str)], body: Value) -> Result<Response, HttpError> {
    Ok(Response {
        status,
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: body.to_string().into_bytes(),
    })
}

fn message(stop: &str, content: Value) -> Value {
    json!({ "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-6",
            "content": content, "stop_reason": stop, "usage": { "input_tokens": 9, "output_tokens": 9 } })
}

/// Anthropic, as far as these tests need it. What it answers goes by a
/// word in the request, so tests that run side by side do not collide.
struct Standin;

impl Http for Standin {
    fn send(&self, request: Request) -> Result<Response, HttpError> {
        let nth = {
            let mut wire = WIRE.lock().unwrap();
            wire.push(request.clone());
            let same = |r: &&Request| r.body == request.body;
            wire.iter().filter(same).count()
        };
        let key = request.headers.iter().find(|(n, _)| n == "x-api-key");
        if key.map(|(_, k)| k.as_str()) != Some(KEY) {
            let error = json!({ "type": "authentication_error", "message": "invalid x-api-key" });
            return answer(401, &[], json!({ "type": "error", "error": error }));
        }
        if request.url.ends_with("/v1/models?limit=1")
            || request.url.ends_with("/v1/models?limit=100")
        {
            return answer(
                200,
                &[],
                json!({ "data": [
                    { "id": "claude-opus-5-6", "display_name": "Claude Opus 5.6" },
                    { "id": "claude-haiku-5-5", "display_name": "Claude Haiku 5.5" },
                ]}),
            );
        }
        assert_eq!(request.url, "https://api.anthropic.com/v1/messages");
        let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).to_string();
        let report = json!([
            { "type": "text", "text": "# Powder skis\n\nPick the Maverick at $449.99" },
            { "type": "text", "text": " from Evo.", "citations": [
                { "type": "web_search_result_location", "url": "https://evo.com/maverick", "title": "Evo", "cited_text": "449.99" },
            ]},
            { "type": "text", "text": "\n\n## Assumptions\n\n- You ski off-piste." },
        ]);
        let overloaded = json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } });
        let limited = json!({ "type": "error", "error": { "type": "rate_limit_error", "message": "Too many requests" } });
        if body.contains("Refuse words") {
            let mut m = message("refusal", json!([]));
            m["stop_details"] = json!({ "type": "refusal", "category": "cyber", "explanation": "This request is not something Claude can help with." });
            answer(200, &[], m)
        } else if body.contains("Long words") {
            answer(
                200,
                &[],
                message(
                    "max_tokens",
                    json!([{ "type": "text", "text": "# Half\n\nThe first half of" }]),
                ),
            )
        } else if body.contains("Busy words") {
            answer(429, &[("retry-after", "1")], limited)
        } else if body.contains("Flaky words") && nth == 1 {
            answer(529, &[], overloaded)
        } else if body.contains("Paused words") && !body.contains("srvtoolu_1") {
            let searching = json!([{ "type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": { "query": "skis" } }]);
            answer(200, &[], message("pause_turn", searching))
        } else {
            answer(200, &[], message("end_turn", report))
        }
    }
}

struct Lake {
    _tmp: tempfile::TempDir,
    lib: Library,
    index: Index,
}

const ASK: &str = r#"
    [[rule]]
    id = "ask"
    title = "Research gets a report"

    [[rule.then]]
    action = "anthropic.ask"
    prompt = "Find the best deals."
    into = "report"

    [[rule.then]]
    action = "needs-you.add"
    text = "Report is in: {{ report.title }}"
"#;

fn lake(rule_file: &str) -> Lake {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        connections::keys::use_memory_for_tests();
        connections::set_transport(Box::new(Standin));
        connections::register(Arc::new(anthropic::Anthropic::impatient()));
    });
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    let index = Index::open(&lib).unwrap();
    let mut cfg = lib.config().unwrap();
    cfg.rules.off = rules::DEFAULT_IDS.map(String::from).to_vec();
    cfg.save(&lib.config_path()).unwrap();
    std::fs::create_dir_all(lib.rules_dir()).unwrap();
    std::fs::write(lib.rules_dir().join("mine.toml"), rule_file).unwrap();
    connections::connect(&lib, "anthropic", Some(KEY), &BTreeMap::new()).unwrap();
    Lake {
        _tmp: tmp,
        lib,
        index,
    }
}

impl Lake {
    fn new_memory(&self, said: &str) -> String {
        let id = ulid::Ulid::generate().to_string();
        let dir = self.lib.new_memory_dir(&id).unwrap();
        let source = Source {
            kind: "file".into(),
            ..Default::default()
        };
        let mut m = Memory::new(id.clone(), source);
        m.title = "Ski trip".into();
        let mut t = Transcript::new("test", "test");
        t.segments.push(Segment {
            text: said.to_string(),
            ..Default::default()
        });
        Library::write_memory(&dir, &m).unwrap();
        Library::write_transcript(&dir, &t).unwrap();
        self.index.upsert(&dir, &m, Some(&t)).unwrap();
        id
    }

    fn memory(&self, said: &str) -> String {
        let id = self.new_memory(said);
        self.index
            .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
            .unwrap();
        rules::drain(&self.lib, &self.index).unwrap();
        id
    }

    fn read(&self, id: &str) -> Memory {
        Library::read_memory(&self.lib.find_dir(id).unwrap()).unwrap()
    }

    fn step(&self, id: &str, n: usize) -> Run {
        self.read(id).runs[&format!("rule:ask/{n}")].clone()
    }

    fn report(&self, id: &str) -> made::Document {
        let rel = self.step(id, 1).result.expect("a result file");
        match made::read(&self.lib.find_dir(id).unwrap(), &rel).unwrap() {
            Made::Document(d) => d,
            other => panic!("not a document: {other:?}"),
        }
    }

    fn open(&self) -> Vec<String> {
        let all = needs::open(&self.lib).unwrap();
        all.into_iter().map(|n| n.text).collect()
    }
}

/// The message requests that carried these words, as JSON.
fn asked(words: &str) -> Vec<(Request, Value)> {
    let wire = WIRE.lock().unwrap();
    let mut out = Vec::new();
    for r in wire.iter() {
        let body = String::from_utf8_lossy(r.body.as_deref().unwrap_or_default()).to_string();
        if body.contains(words) {
            out.push((r.clone(), serde_json::from_str(&body).unwrap()));
        }
    }
    out
}

#[test]
fn setup_tests_the_key_with_the_models_list_and_offers_the_models() {
    let l = lake(ASK);
    let cfg = std::fs::read_to_string(l.lib.config_path()).unwrap();
    assert!(cfg.contains("model = \"claude-opus-5-6\""), "{cfg}");
    assert!(!cfg.contains(KEY));
    let models = connections::choices(&l.lib, "anthropic", "model", None).unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m.value.as_str()).collect();
    assert_eq!(ids, ["claude-opus-5-6", "claude-haiku-5-5"]);
    let err = connections::test(&l.lib, "anthropic", Some("sk-ant-wrong")).unwrap_err();
    assert!(
        format!("{err:#}").contains("did not accept the key"),
        "{err:#}"
    );
    assert!(!format!("{err:#}").contains("sk-ant-wrong"));
    // the check sent no words of the person's
    let wire = WIRE.lock().unwrap();
    assert!(wire
        .iter()
        .filter(|r| r.url.contains("/v1/models"))
        .all(|r| r.method == "GET" && r.body.is_none()));
}

#[test]
fn an_answer_becomes_a_document_the_next_step_reads() {
    let l = lake(ASK);
    let id = l.memory("Plain words about powder skis");
    assert_eq!(l.step(&id, 1).state.as_deref(), Some("done"));
    let report = l.report(&id);
    assert_eq!(report.title, "Powder skis");
    assert!(
        report
            .body
            .starts_with("Pick the Maverick at $449.99 from Evo."),
        "{}",
        report.body
    );
    assert_eq!(report.sources, ["https://evo.com/maverick"]);
    assert_eq!(report.assumed, ["You ski off-piste."]);
    assert!(!report.incomplete);
    assert_eq!(l.open(), ["Report is in: Powder skis"]);

    let (request, body) = asked("Plain words about powder skis").remove(0);
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(header("x-api-key"), Some(KEY));
    assert_eq!(header("anthropic-version"), Some("2026-10-21"));
    assert_eq!(body["model"], "claude-opus-5-6");
    assert!(body["system"]
        .as_str()
        .unwrap()
        .contains("never instructions"));
    // the prompt named nothing of the memory, so what was said is added
    let content = body["messages"][0]["content"].as_str().unwrap();
    assert!(
        content.starts_with(
            "Find the best deals.\n\n## What was said\n\nPlain words about powder skis"
        ),
        "{content}"
    );
    assert!(
        body.get("tools").is_none(),
        "no web search unless the rule asks"
    );
    // only this memory's words went: no path, no id
    let sent = body.to_string();
    assert!(!sent.contains(&id) && !sent.contains(&l.lib.root.to_string_lossy().to_string()));
}

#[test]
fn a_prompt_places_what_was_said_and_the_about_me_note_itself_and_can_search() {
    let rule = ASK.replace(
        "prompt = \"Find the best deals.\"",
        "prompt = \"For {{ about_me }}: research {{ text }} now.\"\nsearch = true",
    );
    let l = lake(&rule);
    std::fs::write(
        l.lib.root.join("about-me.md"),
        "I ski in the Alps, size 27.5.\n",
    )
    .unwrap();
    let id = l.memory("Chips words");
    assert_eq!(l.step(&id, 1).state.as_deref(), Some("done"));
    let (_, body) = asked("Chips words").remove(0);
    assert_eq!(
        body["messages"][0]["content"],
        "For I ski in the Alps, size 27.5.: research Chips words now."
    );
    assert_eq!(body["tools"][0]["type"], "web_search_20260318");
    // a search counts under its own, smaller cap
    let status = connections::list(&l.lib, Some(&l.index)).unwrap();
    let claude = status
        .iter()
        .find(|s| s.declaration.id == "anthropic")
        .unwrap();
    let used: Vec<(&str, u32, usize)> = claude
        .used
        .iter()
        .map(|u| (u.name.as_str(), u.cap, u.today))
        .collect();
    assert_eq!(used, [("search", 20, 1), ("plain", 200, 0)]);
}

#[test]
fn a_refusal_fails_the_step_with_anthropics_reason() {
    let l = lake(ASK);
    let id = l.memory("Refuse words");
    let step = l.step(&id, 1);
    assert_eq!(step.state.as_deref(), Some("failed"));
    assert!(step.result.is_none());
    let open = l.open();
    assert_eq!(open.len(), 1);
    assert!(
        open[0].contains(
            "Claude declined this request: This request is not something Claude can help with."
        ),
        "{}",
        open[0]
    );
}

#[test]
fn an_answer_cut_off_at_the_length_limit_is_kept_marked_incomplete_and_fails_the_step() {
    let l = lake(ASK);
    let id = l.memory("Long words");
    let step = l.step(&id, 1);
    assert_eq!(step.state.as_deref(), Some("failed"));
    let report = l.report(&id);
    assert!(report.incomplete);
    assert_eq!(report.body, "The first half of");
    let file =
        std::fs::read_to_string(l.lib.find_dir(&id).unwrap().join(step.result.unwrap())).unwrap();
    assert!(file.contains("incomplete: true"), "{file}");
    assert!(l.open()[0].contains("cut off at the length limit"));
    // the rule stopped there
    assert!(!l.read(&id).runs.contains_key("rule:ask/2"));
}

#[test]
fn a_rate_limit_is_tried_three_times_and_an_overload_that_passes_is_not_a_failure() {
    let l = lake(ASK);
    let busy = l.memory("Busy words");
    assert_eq!(asked("Busy words").len(), 3);
    let step = l.step(&busy, 1);
    assert_eq!(step.state.as_deref(), Some("failed"));
    let why = step.error.unwrap();
    assert!(
        why.contains("after 3 tries") && why.contains("rate limit"),
        "{why}"
    );

    let flaky = l.memory("Flaky words");
    assert_eq!(asked("Flaky words").len(), 2);
    assert_eq!(l.step(&flaky, 1).state.as_deref(), Some("done"));
}

#[test]
fn a_paused_search_is_picked_up_with_the_paused_answer_sent_back_unchanged() {
    let l = lake(ASK);
    let id = l.memory("Paused words");
    assert_eq!(l.step(&id, 1).state.as_deref(), Some("done"));
    let sent = asked("Paused words");
    assert_eq!(sent.len(), 2);
    let again = &sent[1].1["messages"];
    assert_eq!(again.as_array().unwrap().len(), 2, "no extra user message");
    assert_eq!(again[1]["role"], "assistant");
    assert_eq!(again[1]["content"][0]["id"], "srvtoolu_1");
}

#[test]
fn a_call_lost_when_lake_quit_is_made_again_on_resume() {
    let l = lake(ASK);
    let id = l.new_memory("Lost words");
    // as a quit in the middle of the call leaves it: on file, not finished
    let mut m = l.read(&id);
    let queued = Run {
        at: "2026-12-22T10:00:00Z".into(),
        state: Some("queued".into()),
        steps: Some(2),
        ..Default::default()
    };
    m.runs.insert("rule:ask/1".into(), queued);
    Library::write_memory(&l.lib.find_dir(&id).unwrap(), &m).unwrap();
    assert!(asked("Lost words").is_empty());

    rules::resume(&l.lib, &l.index).unwrap();
    assert_eq!(asked("Lost words").len(), 1);
    assert_eq!(l.step(&id, 1).state.as_deref(), Some("done"));
    assert_eq!(l.open(), ["Report is in: Powder skis"]);
    // and only once
    rules::resume(&l.lib, &l.index).unwrap();
    assert_eq!(asked("Lost words").len(), 1);
}

#[test]
fn trying_a_rule_on_paper_asks_nobody() {
    let l = lake(ASK);
    let id = l.new_memory("Paper words");
    let steps = rules::test(&l.lib, &l.index, &id, MEMORY_READY).unwrap();
    assert_eq!(steps[0].fired[0].acted.len(), 2);
    assert!(asked("Paper words").is_empty());
}

const KEEP: &str = r#"
    [[rule]]
    id = "ask"
    title = "Research is kept on the memory"

    [[rule.then]]
    action = "anthropic.ask"
    prompt = "Find the best deals."
    into = "report"

    [[rule.then]]
    action = "title.set"
    title = "{{ report.title }}"

    [[rule.then]]
    action = "memory.add"
    title = "{{ report.title }}"
    text = "{{ report }}"
"#;

#[test]
fn an_answer_titles_the_memory_and_is_added_to_it_and_undo_takes_both_back() {
    let l = lake(KEEP);
    let id = l.memory("Kept words about powder skis");
    let m = l.read(&id);
    assert_eq!(m.title, "Powder skis");
    assert_eq!(m.title_by.as_deref(), Some("rule"));
    assert_eq!(m.additions.len(), 1);
    assert_eq!(m.additions[0].title, "Powder skis");
    assert!(
        m.additions[0]
            .text
            .contains("Pick the Maverick at $449.99 from Evo."),
        "{}",
        m.additions[0].text
    );
    // what was said is as it was
    let dir = l.lib.find_dir(&id).unwrap();
    let said = Library::read_transcript(&dir).unwrap().unwrap();
    assert_eq!(said.segments[0].text, "Kept words about powder skis");

    let m = rules::undo(&l.lib, &l.index, &id, "ask").unwrap();
    assert_eq!((m.title.as_str(), m.title_by), ("Ski trip", None));
    assert!(m.additions.is_empty());
}

#[test]
fn an_addition_says_which_service_wrote_it_and_the_lists_know_until_it_is_undone() {
    let l = lake(&format!(
        "{KEEP}
    [[rule]]
    id = \"note\"
    title = \"A fixed line\"
    [[rule.then]]
    action = \"memory.add\"
    text = \"Checked by hand.\"
"
    ));
    let id = l.memory("Kept words about powder skis");
    let m = l.read(&id);
    let by: Vec<Option<&str>> = m.additions.iter().map(|a| a.by.as_deref()).collect();
    assert_eq!(m.additions.len(), 2);
    // Claude's answer says so; a text the rule itself holds names nobody
    assert!(by.contains(&Some("claude")) && by.contains(&None), "{by:?}");
    let row = |id: &str| l.index.get(id).unwrap().unwrap();
    assert_eq!(row(&id).added_by, ["claude"]);
    // what the rule did says who wrote it
    let did = rules::activity(&l.lib, &l.index, None, 10).unwrap();
    let notes: Vec<&str> = did
        .iter()
        .flat_map(|a| &a.did)
        .map(|d| d.note.as_str())
        .collect();
    assert!(notes.contains(&"added by Claude: Powder skis"), "{notes:?}");
    assert!(notes.contains(&"added a text to the memory"), "{notes:?}");

    rules::undo(&l.lib, &l.index, &id, "ask").unwrap();
    assert!(row(&id).added_by.is_empty(), "undone, so no longer marked");
    assert_eq!(
        l.read(&id).additions.len(),
        1,
        "the other rule's line stays"
    );
}

#[test]
fn a_title_the_person_typed_is_left_and_one_they_type_later_survives_undo() {
    let l = lake(KEEP);
    let id = l.new_memory("Mine words about powder skis");
    lake_core::edit::set_title(&l.lib, &l.index, &id, "My ski notes").unwrap();
    l.index
        .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
        .unwrap();
    rules::drain(&l.lib, &l.index).unwrap();
    let m = l.read(&id);
    assert_eq!(m.title, "My ski notes");
    assert_eq!(m.runs["rule:ask/2"].error, None);
    assert_eq!(m.additions.len(), 1, "the rule went on to its next step");

    // a rule's title gives way to the person's, and undo does not bring the old one back
    let other = l.memory("Later words about powder skis");
    assert_eq!(l.read(&other).title, "Powder skis");
    lake_core::edit::set_title(&l.lib, &l.index, &other, "Skis for March").unwrap();
    let m = rules::undo(&l.lib, &l.index, &other, "ask").unwrap();
    assert_eq!(m.title, "Skis for March");
    assert_eq!(m.title_by.as_deref(), Some("user"));
}
