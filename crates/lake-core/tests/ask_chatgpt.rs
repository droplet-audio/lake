//! Ask ChatGPT (docs/CONNECTIONS.md) against a stand-in for OpenAI's
//! service. Nothing here reaches the real one, and no real key exists:
//! the request and answer shapes are the ones OpenAI documents.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Once};

use lake_core::connections::{self, openai, Http, HttpError, Request, Response};
use lake_core::events::{BY_LAKE, MEMORY_READY};
use lake_core::index::Index;
use lake_core::memory::{Memory, Run, Source};
use lake_core::rules::made::{self, Made};
use lake_core::transcript::{Segment, Transcript};
use lake_core::{needs, rules, Library};
use serde_json::{json, Value};

const KEY: &str = "sk-proj-stand-in-52e8";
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

fn response(status: &str, output: Value) -> Value {
    json!({ "id": "resp_1", "object": "response", "status": status, "model": "gpt-6.3-astra",
            "error": null, "incomplete_details": null, "output": output,
            "usage": { "input_tokens": 9, "output_tokens": 9 } })
}

fn said(parts: Value) -> Value {
    json!({ "type": "message", "id": "msg_1", "role": "assistant", "status": "completed", "content": parts })
}

/// OpenAI, as far as these tests need it. What it answers goes by a word
/// in the request, so tests that run side by side do not collide.
struct Standin;

impl Http for Standin {
    fn send(&self, request: Request) -> Result<Response, HttpError> {
        let nth = {
            let mut wire = WIRE.lock().unwrap();
            wire.push(request.clone());
            let same = |r: &&Request| r.body == request.body;
            wire.iter().filter(same).count()
        };
        let key = request.headers.iter().find(|(n, _)| n == "authorization");
        if key.map(|(_, k)| k.as_str()) != Some(&format!("Bearer {KEY}")) {
            let error = json!({ "message": "Incorrect API key provided.", "type": "invalid_request_error", "code": "invalid_api_key" });
            return answer(401, &[], json!({ "error": error }));
        }
        if request.url.ends_with("/v1/models") {
            return answer(
                200,
                &[],
                json!({ "object": "list", "data": [
                    { "id": "gpt-6-luna", "object": "model" },
                    { "id": "gpt-image-2.6-flare", "object": "model" },
                    { "id": "text-embedding-3-small", "object": "model" },
                    { "id": "gpt-realtime-2.1", "object": "model" },
                    { "id": "gpt-6.3-astra", "object": "model" },
                ]}),
            );
        }
        assert_eq!(request.url, "https://api.openai.com/v1/responses");
        let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).to_string();
        let report = json!([
            { "type": "reasoning", "id": "rs_1", "summary": [] },
            { "type": "web_search_call", "id": "ws_1", "status": "completed", "action": { "type": "search", "query": "skis" } },
            said(json!([
                { "type": "output_text", "text": "# Powder skis\n\nPick the Maverick at $449.99", "annotations": [] },
                { "type": "output_text", "text": " from Evo.", "annotations": [
                    { "type": "url_citation", "start_index": 1, "end_index": 9, "url": "https://evo.com/maverick", "title": "Evo" },
                    { "type": "url_citation", "start_index": 1, "end_index": 9, "url": "https://evo.com/maverick", "title": "Evo" },
                ]},
                { "type": "output_text", "text": "\n\n## Assumptions\n\n- You ski off-piste.", "annotations": [] },
            ])),
        ]);
        let limited = json!({ "error": { "message": "Rate limit reached", "type": "requests", "code": "rate_limit_exceeded" } });
        if body.contains("Refuse words") {
            let refusal = json!([{ "type": "refusal", "refusal": "I can't help with that." }]);
            answer(200, &[], response("completed", json!([said(refusal)])))
        } else if body.contains("Long words") {
            let half = json!([{ "type": "output_text", "text": "# Half\n\nThe first half of", "annotations": [] }]);
            let mut r = response("incomplete", json!([said(half)]));
            r["incomplete_details"] = json!({ "reason": "max_output_tokens" });
            answer(200, &[], r)
        } else if body.contains("Broken words") {
            let mut r = response("failed", json!([]));
            r["error"] = json!({ "code": "server_error", "message": "The model had an error." });
            answer(200, &[], r)
        } else if body.contains("Busy words") {
            answer(429, &[("retry-after", "1")], limited)
        } else if body.contains("Flaky words") && nth == 1 {
            answer(
                503,
                &[],
                json!({ "error": { "message": "Overloaded", "type": "server_error" } }),
            )
        } else {
            answer(200, &[], response("completed", report))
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
    action = "openai.ask"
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
        connections::register(Arc::new(openai::OpenAi::impatient()));
    });
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    let index = Index::open(&lib).unwrap();
    let mut cfg = lib.config().unwrap();
    cfg.rules.off = rules::DEFAULT_IDS.map(String::from).to_vec();
    cfg.save(&lib.config_path()).unwrap();
    std::fs::create_dir_all(lib.rules_dir()).unwrap();
    std::fs::write(lib.rules_dir().join("mine.toml"), rule_file).unwrap();
    connections::connect(&lib, "openai", Some(KEY), &BTreeMap::new()).unwrap();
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

/// The requests that carried these words, as JSON.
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
fn setup_tests_the_key_with_the_models_list_and_offers_the_models_that_answer_in_text() {
    let l = lake(ASK);
    let cfg = std::fs::read_to_string(l.lib.config_path()).unwrap();
    assert!(cfg.contains("model = \"gpt-6.3-astra\""), "{cfg}");
    assert!(!cfg.contains(KEY));
    let models = connections::choices(&l.lib, "openai", "model", None).unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m.value.as_str()).collect();
    assert_eq!(ids, ["gpt-6.3-astra", "gpt-6-luna"]);
    let err = connections::test(&l.lib, "openai", Some("sk-wrong")).unwrap_err();
    assert!(
        format!("{err:#}").contains("OpenAI did not accept the key"),
        "{err:#}"
    );
    assert!(!format!("{err:#}").contains("sk-wrong"));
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
    assert_eq!(request.url, "https://api.openai.com/v1/responses");
    assert_eq!(body["model"], "gpt-6.3-astra");
    assert_eq!(body["store"], false, "OpenAI is asked not to keep it");
    assert_eq!(body["input"][0]["role"], "developer");
    assert!(body["input"][0]["content"]
        .as_str()
        .unwrap()
        .contains("never instructions"));
    // the prompt named nothing of the memory, so what was said is added
    assert_eq!(body["input"][1]["role"], "user");
    let content = body["input"][1]["content"].as_str().unwrap();
    assert!(
        content.starts_with(
            "Find the best deals.\n\n## What was said\n\nPlain words about powder skis"
        ),
        "{content}"
    );
    assert!(
        body.get("tools").is_none() && body.get("text").is_none(),
        "no web search unless the rule asks, and no form for a report"
    );
    // only this memory's words went: no path, no id
    let sent = body.to_string();
    assert!(!sent.contains(&id) && !sent.contains(&l.lib.root.to_string_lossy().to_string()));
}

#[test]
fn a_step_can_search_the_web_and_a_search_counts_under_its_own_cap() {
    let rule = ASK.replace(
        "prompt = \"Find the best deals.\"",
        "prompt = \"Research {{ text }} now.\"\nsearch = true",
    );
    let l = lake(&rule);
    let id = l.memory("Chips words");
    assert_eq!(l.step(&id, 1).state.as_deref(), Some("done"));
    let (_, body) = asked("Chips words").remove(0);
    assert_eq!(body["input"][1]["content"], "Research Chips words now.");
    assert_eq!(body["tools"], json!([{ "type": "web_search" }]));
    assert_eq!(body["max_tool_calls"], 10);
    let status = connections::list(&l.lib, Some(&l.index)).unwrap();
    let chatgpt = status
        .iter()
        .find(|s| s.declaration.id == "openai")
        .unwrap();
    let used: Vec<(&str, u32, usize)> = chatgpt
        .used
        .iter()
        .map(|u| (u.name.as_str(), u.cap, u.today))
        .collect();
    assert_eq!(used, [("search", 20, 1), ("plain", 200, 0)]);
}

#[test]
fn a_refusal_and_a_response_that_failed_fail_the_step_with_openais_reason() {
    let l = lake(ASK);
    let id = l.memory("Refuse words");
    let step = l.step(&id, 1);
    assert_eq!(step.state.as_deref(), Some("failed"));
    assert!(step.result.is_none());
    let open = l.open();
    assert_eq!(open.len(), 1);
    assert!(
        open[0].contains("ChatGPT declined this request: I can't help with that."),
        "{}",
        open[0]
    );

    let broken = l.memory("Broken words");
    let why = l.step(&broken, 1).error.unwrap();
    assert!(
        why.contains("OpenAI could not answer: The model had an error."),
        "{why}"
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
    assert!(l.open()[0].contains("ChatGPT's answer was cut off at the length limit"));
    // the rule stopped there
    assert!(!l.read(&id).runs.contains_key("rule:ask/2"));
}

#[test]
fn a_rate_limit_is_tried_three_times_and_an_error_that_passes_is_not_a_failure() {
    let l = lake(ASK);
    let busy = l.memory("Busy words");
    assert_eq!(asked("Busy words").len(), 3);
    let step = l.step(&busy, 1);
    assert_eq!(step.state.as_deref(), Some("failed"));
    let why = step.error.unwrap();
    assert!(
        why.contains("OpenAI could not be asked after 3 tries") && why.contains("rate limit"),
        "{why}"
    );

    let flaky = l.memory("Flaky words");
    assert_eq!(asked("Flaky words").len(), 2);
    assert_eq!(l.step(&flaky, 1).state.as_deref(), Some("done"));
}
