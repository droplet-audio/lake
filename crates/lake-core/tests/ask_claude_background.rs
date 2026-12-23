//! Steps that take minutes are put off for the background when the app
//! asks for that (`rules::queue`). Its own test program, because the
//! request holds for the whole process.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use lake_core::connections::{self, anthropic, Http, HttpError, Request, Response};
use lake_core::events::{BY_LAKE, MEMORY_READY};
use lake_core::index::Index;
use lake_core::memory::{Memory, Source};
use lake_core::transcript::{Segment, Transcript};
use lake_core::{needs, rules, Library};
use serde_json::json;

static ASKED: AtomicUsize = AtomicUsize::new(0);
static WOKEN: AtomicUsize = AtomicUsize::new(0);

struct Standin;

impl Http for Standin {
    fn send(&self, request: Request) -> Result<Response, HttpError> {
        let body = match request.method {
            "GET" => json!({ "data": [] }),
            _ => {
                ASKED.fetch_add(1, Ordering::SeqCst);
                json!({ "stop_reason": "end_turn", "content": [{ "type": "text", "text": "# Skis\n\nThe Maverick." }] })
            }
        };
        Ok(Response {
            status: 200,
            headers: Vec::new(),
            body: body.to_string().into_bytes(),
        })
    }
}

#[test]
fn a_slow_step_waits_for_the_background_and_the_rule_goes_on_from_there() {
    connections::keys::use_memory_for_tests();
    connections::set_transport(Box::new(Standin));
    connections::register(Arc::new(anthropic::Anthropic::impatient()));
    rules::queue::put_off(|| {
        WOKEN.fetch_add(1, Ordering::SeqCst);
    });

    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    let index = Index::open(&lib).unwrap();
    let mut cfg = lib.config().unwrap();
    cfg.rules.off = rules::DEFAULT_IDS.map(String::from).to_vec();
    cfg.save(&lib.config_path()).unwrap();
    std::fs::create_dir_all(lib.rules_dir()).unwrap();
    let rule = r#"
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
    std::fs::write(lib.rules_dir().join("mine.toml"), rule).unwrap();
    connections::connect(&lib, "anthropic", Some("sk-ant-x"), &BTreeMap::new()).unwrap();

    let id = ulid::Ulid::generate().to_string();
    let dir = lib.new_memory_dir(&id).unwrap();
    let source = Source {
        kind: "file".into(),
        ..Default::default()
    };
    let mut m = Memory::new(id.clone(), source);
    m.title = "Ski trip".into();
    let mut t = Transcript::new("test", "test");
    t.segments.push(Segment {
        text: "Powder skis.".into(),
        ..Default::default()
    });
    Library::write_memory(&dir, &m).unwrap();
    Library::write_transcript(&dir, &t).unwrap();
    index.upsert(&dir, &m, Some(&t)).unwrap();
    index
        .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
        .unwrap();

    // where the rule fires, nothing is asked: the step is queued and the
    // background is woken
    rules::drain(&lib, &index).unwrap();
    let state = |n: usize| {
        let m = Library::read_memory(&dir).unwrap();
        m.runs
            .get(&format!("rule:ask/{n}"))
            .and_then(|r| r.state.clone())
    };
    assert_eq!(state(1).as_deref(), Some("queued"));
    assert_eq!(ASKED.load(Ordering::SeqCst), 0);
    assert_eq!(WOKEN.load(Ordering::SeqCst), 1);
    // the app's start-up pass leaves it to the background too
    rules::resume(&lib, &index).unwrap();
    assert_eq!(ASKED.load(Ordering::SeqCst), 0);

    // the person renames the memory while Claude would be at work
    let mut edited = Library::read_memory(&dir).unwrap();
    edited.title = "Skis for March".into();
    Library::write_memory(&dir, &edited).unwrap();

    // the background, with an index of its own
    let own = Index::open(&lib).unwrap();
    let worked = rules::work(&lib, &own).unwrap();
    assert_eq!(worked, std::slice::from_ref(&id));
    assert_eq!(ASKED.load(Ordering::SeqCst), 1);
    assert_eq!(state(1).as_deref(), Some("done"));
    assert_eq!(state(2).as_deref(), Some("done"));
    let open: Vec<String> = needs::open(&lib)
        .unwrap()
        .into_iter()
        .map(|n| n.text)
        .collect();
    assert_eq!(open, ["Report is in: Skis"]);
    assert_eq!(Library::read_memory(&dir).unwrap().title, "Skis for March");
    // nothing left to do
    assert!(rules::work(&lib, &own).unwrap().is_empty());
    assert_eq!(ASKED.load(Ordering::SeqCst), 1);
}
