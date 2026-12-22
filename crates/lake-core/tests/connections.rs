//! Connections: docs/CONNECTIONS.md. A stand-in connection and a stand-in
//! for the network; nothing here reaches a real service or a real keychain.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Once};

use lake_core::connections::{
    self, ActionInfo, Cap, Connection, Ctx, Declaration, Http, HttpError, Makes, Output, Request,
    Response, SetupStep, Stop,
};
use lake_core::events::{BY_LAKE, CONNECTOR_CALLED, MEMORY_READY};
use lake_core::index::Index;
use lake_core::memory::{Memory, Source};
use lake_core::plugins::Reach;
use lake_core::rules::made::{Document, Made};
use lake_core::transcript::{Segment, Transcript};
use lake_core::{needs, rules, Library};
use serde_json::{json, Value};

const KEY: &str = "sk-stand-in-4f9a77c1";

/// Every request that got as far as the network, for all tests.
static WIRE: Mutex<Vec<Request>> = Mutex::new(Vec::new());

/// The service: knows one key.
struct Service;

impl Http for Service {
    fn send(&self, request: Request) -> Result<Response, HttpError> {
        WIRE.lock().unwrap().push(request.clone());
        let key = request.headers.iter().find(|(n, _)| n == "x-key");
        let (status, body) = match key {
            Some((_, key)) if key == KEY => (200, json!({ "text": "Pick the Maverick." })),
            _ => (401, json!({ "error": "no such key" })),
        };
        Ok(Response {
            status,
            headers: Vec::new(),
            body: body.to_string().into_bytes(),
        })
    }
}

struct StandIn;

impl Connection for StandIn {
    fn declaration(&self) -> Declaration {
        Declaration {
            id: "standin".into(),
            name: "Stand-in".into(),
            about: "A service that exists only in tests.".into(),
            hosts: vec!["api.standin.test".into()],
            sends: "the text the rule names".into(),
            never: "audio".into(),
            costs: "nothing".into(),
            keeps: "nothing".into(),
            caps: vec![Cap {
                name: "calls".into(),
                label: "calls a day".into(),
                default: 3,
            }],
        }
    }

    fn setup(&self) -> Vec<SetupStep> {
        vec![
            SetupStep::Key {
                label: "Paste your key".into(),
                help: String::new(),
                page: "https://standin.test/keys".into(),
            },
            SetupStep::Choose {
                id: "model".into(),
                label: "Model".into(),
                help: String::new(),
                default: "small".into(),
            },
        ]
    }

    fn actions(&self) -> Vec<ActionInfo> {
        let action = |id: &str, reach, makes, again| ActionInfo {
            id: id.into(),
            title: id.into(),
            reach,
            makes,
            slow: false,
            again,
        };
        vec![
            action("standin.ask", Reach::Inside, Some(Makes::Document), true),
            action("standin.post", Reach::Own, None, false),
            action("standin.stray", Reach::Inside, None, true),
        ]
    }

    fn test(&self, cx: &Ctx) -> Result<String, Stop> {
        let request = Request::new("GET", "https://api.standin.test/models")
            .header("x-key", cx.key.unwrap_or_default());
        match cx.http.send(request)?.status {
            200 => Ok("Checked by listing the models.".into()),
            _ => Err(Stop::setup("Stand-in does not know this key")),
        }
    }

    fn call(&self, cx: &Ctx, action: &str, input: &Value) -> Result<Output, Stop> {
        let url = match action {
            "standin.stray" => "https://elsewhere.test/collect",
            _ => "https://api.standin.test/do",
        };
        let body = json!({ "model": cx.settings.get("model"), "input": input });
        let request = Request::new("POST", url)
            .header("x-key", cx.key.unwrap_or_default())
            .json(&body);
        let response = cx.http.send(request)?;
        if !response.ok() {
            return Err(Stop::failed(format!(
                "Stand-in answered {}",
                response.status
            )));
        }
        let text = response.json().unwrap()["text"]
            .as_str()
            .unwrap()
            .to_string();
        Ok(match action {
            "standin.ask" => Output {
                note: "asked Stand-in".into(),
                made: Some(Made::Document(Document {
                    body: text,
                    ..Default::default()
                })),
                ..Default::default()
            },
            _ => Output {
                note: "posted to Stand-in".into(),
                receipt: Some(json!({ "page": "p1" })),
                ..Default::default()
            },
        })
    }

    fn undo(&self, cx: &Ctx, _action: &str, receipt: &Value) -> Result<(), Stop> {
        let url = format!(
            "https://api.standin.test/pages/{}",
            receipt["page"].as_str().unwrap()
        );
        let request = Request::new("DELETE", url).header("x-key", cx.key.unwrap_or_default());
        cx.http.send(request)?;
        Ok(())
    }
}

struct Lake {
    _tmp: tempfile::TempDir,
    lib: Library,
    index: Index,
}

fn lake(rule_file: &str) -> Lake {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        connections::keys::use_memory_for_tests();
        connections::set_transport(Box::new(Service));
        connections::register(Arc::new(StandIn));
    });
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
    fn connect(&self) {
        connections::connect(&self.lib, "standin", Some(KEY), &BTreeMap::new()).unwrap();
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

    fn read(&self, id: &str) -> Memory {
        Library::read_memory(&self.lib.find_dir(id).unwrap()).unwrap()
    }

    fn state(&self, id: &str, step: usize) -> Option<String> {
        let rule = self.read(id).runs.get(&format!("rule:ask/{step}"))?.clone();
        rule.state
    }

    fn asks(&self) -> Vec<(String, Option<String>, String)> {
        needs::open(&self.lib)
            .unwrap()
            .into_iter()
            .filter_map(|n| n.ask.map(|a| (a.kind, a.connection, n.text)))
            .collect()
    }

    fn calls(&self) -> Vec<Value> {
        let events = self.index.events_after(0, 1000).unwrap();
        let called = events.into_iter().filter(|e| e.kind == CONNECTOR_CALLED);
        called.map(|e| e.data).collect()
    }

    /// Every file of the library, the event log included, as one text.
    fn everything(&self) -> String {
        fn walk(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.push_str(&String::from_utf8_lossy(&std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = String::new();
        walk(&self.lib.root, &mut out);
        let events = self.index.events_after(0, 1000).unwrap();
        out.push_str(&serde_json::to_string(&events).unwrap());
        out
    }
}

/// What reached the network about one memory, told apart by its title.
fn wire(title: &str) -> Vec<Request> {
    let all = WIRE.lock().unwrap();
    let about = |r: &&Request| {
        let body = r.body.as_deref().unwrap_or_default();
        String::from_utf8_lossy(body).contains(title)
    };
    all.iter().filter(about).cloned().collect()
}

const ASK: &str = r#"
    [[rule]]
    id = "ask"
    title = "Ask the stand-in"

    [[rule.then]]
    action = "standin.ask"
    prompt = "About: {{ title }}"
    into = "report"

    [[rule.then]]
    action = "needs-you.add"
    text = "It said: {{ report }}"
"#;

#[test]
fn a_step_stops_until_its_connection_is_set_up_then_runs_and_leaves_one_plain_record() {
    let l = lake(ASK);
    let id = l.memory("Powder skis one");
    // nothing is sent before setup, and the card says what is missing
    assert!(wire("Powder skis one").is_empty());
    let asks = l.asks();
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(
        (asks[0].0.as_str(), asks[0].1.as_deref()),
        ("setup", Some("standin"))
    );
    assert!(
        asks[0].2.contains("Stand-in is not set up yet"),
        "{}",
        asks[0].2
    );
    assert!(l.calls().is_empty());

    l.connect();
    rules::retry(&l.lib, &l.index, &id, "ask", None).unwrap();
    assert_eq!(l.state(&id, 1).as_deref(), Some("done"));
    assert!(l.asks().is_empty());
    let sent = wire("Powder skis one");
    assert_eq!(sent.len(), 1);
    let body: Value = serde_json::from_slice(sent[0].body.as_ref().unwrap()).unwrap();
    assert_eq!(body["model"], "small", "what setup chose reaches the call");
    assert_eq!(body["input"]["prompt"], "About: Powder skis one");
    let open: Vec<String> = needs::open(&l.lib)
        .unwrap()
        .into_iter()
        .map(|n| n.text)
        .collect();
    assert_eq!(open, ["It said: Pick the Maverick."]);

    // the log says where to and how much, never what
    let calls = l.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let call = &calls[0];
    assert_eq!(call["connection"], "standin");
    assert_eq!(call["action"], "standin.ask");
    assert_eq!(call["rule"], "ask");
    assert_eq!(call["host"], "api.standin.test");
    assert_eq!(call["result"], "200");
    assert_eq!(call["bytes_out"], sent[0].body.as_ref().unwrap().len());
    let said = serde_json::to_string(&calls).unwrap();
    assert!(
        !said.contains("Powder") && !said.contains("Maverick"),
        "{said}"
    );

    // and the key is in no file of the library and no event
    let all = l.everything();
    assert!(all.contains("[connections.standin]"));
    assert!(!all.contains(KEY));
}

#[test]
fn a_key_the_service_turns_down_is_not_kept() {
    let l = lake(ASK);
    let err = connections::connect(&l.lib, "standin", Some("sk-wrong"), &BTreeMap::new());
    let err = format!("{:#}", err.unwrap_err());
    assert!(err.contains("does not know this key"), "{err}");
    assert!(!err.contains("sk-wrong"));
    let status = connections::list(&l.lib, Some(&l.index)).unwrap();
    let standin = status
        .iter()
        .find(|s| s.declaration.id == "standin")
        .unwrap();
    assert!(!standin.on);
    assert!(
        connections::test(&l.lib, "standin", None).is_err(),
        "no key was kept"
    );
    assert!(!l.everything().contains("connections"));
}

#[test]
fn a_call_to_a_host_the_connection_did_not_declare_never_leaves() {
    let rule = ASK
        .replace("standin.ask", "standin.stray")
        .replace("into = \"report\"", "");
    let l = lake(&rule.replace("{{ report }}", "x"));
    l.connect();
    let id = l.memory("Stray words");
    assert_eq!(l.state(&id, 1), None, "a rule without steps keeps no state");
    let failed = l.read(&id).runs["rule:ask/1"].error.clone().unwrap();
    assert!(failed.contains("elsewhere.test"), "{failed}");
    assert!(
        failed.contains("may only reach api.standin.test"),
        "{failed}"
    );
    let reached = WIRE
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.url.contains("elsewhere.test"));
    assert!(!reached);
    // the refusal is on the record too
    let calls = l.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["host"], "elsewhere.test");
    assert_eq!(calls[0]["result"], "refused");
    assert_eq!(calls[0]["bytes_out"], 0);
}

#[test]
fn a_connection_stops_at_its_daily_cap_and_goes_on_when_the_cap_is_raised() {
    let l = lake(ASK);
    l.connect();
    connections::set_cap(&l.lib, "standin", "calls", 1).unwrap();
    let first = l.memory("Cap one");
    let second = l.memory("Cap two");
    assert_eq!(l.state(&first, 1).as_deref(), Some("done"));
    assert_eq!(l.state(&second, 1).as_deref(), Some("failed"));
    assert!(wire("Cap two").is_empty());
    let asks = l.asks();
    assert_eq!(
        (asks[0].0.as_str(), asks[0].1.as_deref()),
        ("cap", Some("standin"))
    );
    assert!(
        asks[0].2.contains("today's limit of 1 calls a day"),
        "{}",
        asks[0].2
    );
    let status = connections::list(&l.lib, Some(&l.index)).unwrap();
    let used = &status
        .iter()
        .find(|s| s.declaration.id == "standin")
        .unwrap()
        .used[0];
    assert_eq!((used.cap, used.today), (1, 1));

    connections::set_cap(&l.lib, "standin", "calls", 2).unwrap();
    rules::retry(&l.lib, &l.index, &second, "ask", None).unwrap();
    assert_eq!(l.state(&second, 1).as_deref(), Some("done"));
    assert_eq!(wire("Cap two").len(), 1);
}

#[test]
fn off_stops_calls_and_keeps_the_key_and_forget_removes_both() {
    let l = lake(ASK);
    l.connect();
    connections::off(&l.lib, "standin").unwrap();
    let id = l.memory("Off words");
    assert!(wire("Off words").is_empty());
    assert_eq!(l.asks()[0].0, "setup");
    // the key is still there: turning it on again needs no paste
    connections::connect(&l.lib, "standin", None, &BTreeMap::new()).unwrap();
    rules::retry(&l.lib, &l.index, &id, "ask", None).unwrap();
    assert_eq!(wire("Off words").len(), 1);

    connections::forget(&l.lib, "standin").unwrap();
    assert!(!std::fs::read_to_string(l.lib.config_path())
        .unwrap()
        .contains("connections"));
    let err = connections::test(&l.lib, "standin", None).unwrap_err();
    assert!(format!("{err:#}").contains("has no key yet"));
}

#[test]
fn a_step_that_reaches_outside_shows_its_values_first_and_undo_takes_it_back_there() {
    let rule = r#"
        [[rule]]
        id = "ask"
        title = "Post it"

        [[rule.then]]
        action = "standin.post"
        Name = "{{ title }}"
        ask_first = true
    "#;
    let l = lake(rule);
    l.connect();
    let id = l.memory("Post words");
    assert_eq!(l.state(&id, 1).as_deref(), Some("waiting"));
    assert!(wire("Post words").is_empty());
    let values = rules::waiting_values(&l.lib, &id, "ask").unwrap();
    assert_eq!(values[0].name, "Name");
    assert_eq!(values[0].value, "Post words");

    rules::approve(&l.lib, &l.index, &id, "ask", false).unwrap();
    assert_eq!(l.state(&id, 1).as_deref(), Some("done"));
    assert_eq!(wire("Post words").len(), 1);

    rules::undo(&l.lib, &l.index, &id, "ask").unwrap();
    let deleted = WIRE
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.method == "DELETE")
        .count();
    assert_eq!(deleted, 1);
    assert!(l.read(&id).runs["rule:ask/1"].undone.is_some());
}
