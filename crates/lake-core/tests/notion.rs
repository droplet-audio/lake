//! Filling fields (docs/CONNECTIONS.md) for a destination that takes them:
//! the Notion connection Lake no longer ships, kept in `support/notion.rs`
//! and registered here by hand. Against stand-ins
//! for Anthropic's, OpenAI's and Notion's services. Nothing here reaches
//! the real ones, and no real key exists: the request and answer shapes
//! are the ones the three document.
#[path = "support/notion.rs"]
mod notion;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Once};

use lake_core::connections::{self, anthropic, openai, Http, HttpError, Request, Response};
use lake_core::events::{BY_LAKE, CONNECTOR_CALLED, MEMORY_READY};
use lake_core::index::Index;
use lake_core::memory::{Memory, Run, Source};
use lake_core::rules::made::{self, Field};
use lake_core::transcript::{Segment, Transcript};
use lake_core::{needs, rules, Library};
use serde_json::{json, Value};

const KEY: &str = "sk-ant-stand-in-77c1";
const OPENAI_KEY: &str = "sk-proj-stand-in-52e8";
const TOKEN: &str = "ntn_stand-in-41d9";
static WIRE: Mutex<Vec<Request>> = Mutex::new(Vec::new());

fn answer(status: u16, body: Value) -> Result<Response, HttpError> {
    Ok(Response {
        status,
        headers: Vec::new(),
        body: body.to_string().into_bytes(),
    })
}

fn message(stop: &str, text: &str) -> Value {
    json!({ "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-6",
            "content": [{ "type": "text", "text": text }], "stop_reason": stop,
            "usage": { "input_tokens": 9, "output_tokens": 9 } })
}

/// The word in a request that says which test it belongs to, so tests
/// that run side by side do not collide.
fn case(body: &str) -> String {
    let at = body.find("case-").expect("every request names its case");
    let word = body[at..].split(|c: char| !c.is_alphanumeric() && c != '-');
    word.into_iter().next().unwrap().to_string()
}

const SENTENCE: &str = "The Maverick is $449.99 at Evo.";

/// Claude filling fields: the answer goes by the field's name, under the
/// key the request gave it.
fn filled(request: &Value, nth: usize) -> Value {
    let prompt = request["messages"][0]["content"].as_str().unwrap();
    let case = case(prompt);
    match (case.as_str(), nth) {
        ("case-garbled", 1) | ("case-hopeless", _) => {
            return message("end_turn", "Here are the fields you asked for!")
        }
        ("case-unmatched", 1) => return message("schema_enforcement_failed", ""),
        _ => {}
    }
    let mut answers = serde_json::Map::new();
    for line in prompt.lines().filter(|l| l.starts_with("- f")) {
        let (key, rest) = line[2..].split_once(": \"").unwrap();
        let name = rest.split('"').next().unwrap();
        let (value, source) = match (name, case.as_str()) {
            ("Name", "case-unnamed") => (Value::Null, Value::Null),
            ("Name", _) => (json!("Maverick"), json!(SENTENCE)),
            // the slip that moves a decimal point
            ("Price", "case-slip") => (json!(44999), json!(SENTENCE)),
            ("Price", _) => (json!(449.99), json!(SENTENCE)),
            ("Link", _) => (json!("https://evo.com/maverick"), Value::Null),
            ("Bought", _) => (json!(false), Value::Null),
            _ => (Value::Null, Value::Null),
        };
        answers.insert(key.to_string(), json!({ "value": value, "source": source }));
    }
    message("end_turn", &Value::Object(answers).to_string())
}

fn column(id: &str, name: &str, kind: &str) -> (String, Value) {
    let mut c = json!({ "id": id, "name": name, "type": kind, kind: {} });
    if kind == "select" {
        c[kind] = json!({ "options": [{ "id": "o1", "name": "Evo", "color": "blue" }, { "id": "o2", "name": "REI", "color": "green" }] });
    }
    (name.to_string(), c)
}

/// The Deals database as Notion describes it. `ds-renamed` calls Shop
/// "Store"; `ds-gone` has lost it.
fn data_source(id: &str) -> Value {
    let mut columns = vec![
        column("title", "Name", "title"),
        column("prc", "Price", "number"),
        column("lnk", "Link", "url"),
        column("bgt", "Bought", "checkbox"),
        column("nts", "Notes", "rich_text"),
        column("ppl", "People", "people"),
    ];
    match id {
        "ds-gone" => {}
        "ds-renamed" => columns.push(column("shop", "Store", "select")),
        _ => columns.push(column("shop", "Shop", "select")),
    }
    json!({ "object": "data_source", "id": id, "title": [{ "plain_text": "Deals" }],
            "properties": columns.into_iter().collect::<serde_json::Map<_, _>>() })
}

struct Standin;

impl Http for Standin {
    fn send(&self, request: Request) -> Result<Response, HttpError> {
        let nth = {
            let mut wire = WIRE.lock().unwrap();
            wire.push(request.clone());
            let same = |r: &&Request| r.body == request.body && r.url == request.url;
            wire.iter().filter(same).count()
        };
        let header = |name: &str| {
            let found = request.headers.iter().find(|(n, _)| n == name);
            found.map(|(_, v)| v.clone()).unwrap_or_default()
        };
        let text = String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).to_string();
        let body: Value = serde_json::from_str(&text).unwrap_or_default();
        if request.url.starts_with("https://api.anthropic.com/") {
            assert_eq!(header("x-api-key"), KEY);
            if request.url.contains("/v1/models") {
                return answer(
                    200,
                    json!({ "data": [{ "id": "claude-opus-5-6", "display_name": "Claude Opus 5.6" }] }),
                );
            }
            if !body["output_config"]["format"].is_null() {
                return answer(200, filled(&body, nth));
            }
            let report = format!(
                "# Powder skis\n\n{SENTENCE} Last year it was $1,450.\n\nBuy it at https://evo.com/maverick today.\n\n({})",
                case(&text)
            );
            return answer(200, message("end_turn", &report));
        }
        if request.url.starts_with("https://api.openai.com/") {
            assert_eq!(header("authorization"), format!("Bearer {OPENAI_KEY}"));
            if request.url.ends_with("/v1/models") {
                return answer(200, json!({ "data": [{ "id": "gpt-6.3-astra" }] }));
            }
            let asked = body["input"][1]["content"].clone();
            let text = match body["text"]["format"].is_null() {
                true => format!("# Powder skis\n\n{SENTENCE}\n\n({})", case(&text)),
                // the same answers as Claude's, in OpenAI's shape
                false => {
                    let claude = filled(&json!({ "messages": [{ "content": asked }] }), nth);
                    claude["content"][0]["text"].as_str().unwrap().to_string()
                }
            };
            return answer(
                200,
                json!({ "id": "resp_1", "status": "completed", "output": [{ "type": "message", "role": "assistant",
                        "content": [{ "type": "output_text", "text": text, "annotations": [] }] }] }),
            );
        }
        let path = request
            .url
            .strip_prefix("https://api.notion.com")
            .expect("a known host");
        if header("authorization") != format!("Bearer {TOKEN}") {
            return answer(
                401,
                json!({ "object": "error", "status": 401, "code": "unauthorized", "message": "API token is invalid." }),
            );
        }
        assert_eq!(header("notion-version"), "2026-03-11");
        let missing = json!({ "object": "error", "status": 404, "code": "object_not_found", "message": "Could not find it." });
        match (request.method, path) {
            ("GET", "/v1/users/me") => answer(
                200,
                json!({ "object": "user", "type": "bot", "bot": { "workspace_name": "Andras's Notion" } }),
            ),
            ("POST", "/v1/search") => {
                assert_eq!(
                    body["filter"],
                    json!({ "property": "object", "value": "data_source" })
                );
                answer(
                    200,
                    json!({ "results": [data_source("ds-deals")], "has_more": false, "next_cursor": null }),
                )
            }
            ("GET", "/v1/databases/db-whole") => answer(
                200,
                json!({ "object": "database", "data_sources": [{ "id": "ds-deals", "name": "Deals" }] }),
            ),
            ("GET", path) if path.starts_with("/v1/data_sources/ds-") => {
                answer(200, data_source(path.rsplit('/').next().unwrap()))
            }
            ("GET", _) => answer(404, missing),
            ("POST", "/v1/pages") => {
                let n = WIRE
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|r| r.url.ends_with("/v1/pages"))
                    .count();
                answer(
                    200,
                    json!({ "object": "page", "id": format!("page-{n}"), "url": format!("https://www.notion.so/page-{n}") }),
                )
            }
            ("PATCH", path) if path.starts_with("/v1/pages/page-") => {
                answer(200, json!({ "object": "page", "in_trash": true }))
            }
            other => panic!("the stand-in has no {other:?}"),
        }
    }
}

struct Lake {
    _tmp: tempfile::TempDir,
    lib: Library,
    index: Index,
}

/// The rule of the spec: a report, then a page in Deals with the report's
/// values, asked about first, then a line in Needs you.
fn rule(database: &str, ask_first: bool) -> String {
    format!(
        r#"
    [[rule]]
    id = "ski"
    title = "Research lands in Notion"

    [[rule.then]]
    action = "anthropic.ask"
    prompt = "Find the best deals."
    into = "report"

    [[rule.then]]
    action = "notion.create-page"
    database = "{database}"
    title = "{{{{ report.title }}}}"
    content = "{{{{ report }}}}"
    fill_from = "report"
    fill_hint = "The one deal the report recommends."
    ask_first = {ask_first}
    into = "page"

    [rule.then.fields]
    shop = {{ always = "Evo", name = "Shop" }}
    nts = {{ empty = true }}

    [[rule.then]]
    action = "needs-you.add"
    text = "Saved {{{{ page.Name }}}} at {{{{ page.Price }}}}: {{{{ page.url }}}}"
"#
    )
}

fn lake(rule_file: &str) -> Lake {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        connections::keys::use_memory_for_tests();
        connections::set_transport(Box::new(Standin));
        connections::register(Arc::new(anthropic::Anthropic::impatient()));
        connections::register(Arc::new(notion::Notion::impatient()));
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
    let problems = rules::load(&lib).unwrap().problems.clone();
    assert!(problems.is_empty(), "{problems:?}");
    connections::connect(&lib, "anthropic", Some(KEY), &BTreeMap::new()).unwrap();
    connections::connect(&lib, "notion", Some(TOKEN), &BTreeMap::new()).unwrap();
    connections::connect(&lib, "openai", Some(OPENAI_KEY), &BTreeMap::new()).unwrap();
    Lake {
        _tmp: tmp,
        lib,
        index,
    }
}

impl Lake {
    /// A memory that says `said`, taken through the rules.
    fn memory(&self, said: &str) -> String {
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
        self.index
            .emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))
            .unwrap();
        rules::drain(&self.lib, &self.index).unwrap();
        id
    }

    fn step(&self, id: &str, n: usize) -> Run {
        let m = Library::read_memory(&self.lib.find_dir(id).unwrap()).unwrap();
        m.runs[&format!("rule:ski/{n}")].clone()
    }

    /// The values step 2 shows before it sends.
    fn values(&self, id: &str) -> Vec<Field> {
        let rel = self.step(id, 2).values.expect("a values file");
        made::read_fields(&self.lib.find_dir(id).unwrap(), &rel).unwrap()
    }

    fn open(&self) -> Vec<String> {
        let all = needs::open(&self.lib).unwrap();
        all.into_iter().map(|n| n.text).collect()
    }
}

fn value<'a>(fields: &'a [Field], name: &str) -> &'a Field {
    let found = fields.iter().find(|f| f.name == name);
    found.unwrap_or_else(|| panic!("no {name} among {fields:?}"))
}

/// The requests whose body carries these words, as JSON.
fn sent(url_end: &str, words: &str) -> Vec<Value> {
    let wire = WIRE.lock().unwrap();
    let mut out = Vec::new();
    for r in wire.iter().filter(|r| r.url.ends_with(url_end)) {
        let body = String::from_utf8_lossy(r.body.as_deref().unwrap_or_default()).to_string();
        if body.contains(words) {
            out.push(serde_json::from_str(&body).unwrap());
        }
    }
    out
}

#[test]
fn setup_names_the_workspace_and_the_databases_the_token_can_see() {
    let l = lake(&rule("ds-deals", true));
    let told = connections::test(&l.lib, "notion", None).unwrap();
    assert!(
        told.contains("Andras's Notion") && told.contains("1 database: Deals"),
        "{told}"
    );
    let cfg = std::fs::read_to_string(l.lib.config_path()).unwrap();
    assert!(!cfg.contains(TOKEN));
    let err = connections::test(&l.lib, "notion", Some("ntn_wrong")).unwrap_err();
    assert!(
        format!("{err:#}").contains("did not accept the token"),
        "{err:#}"
    );
    let picks = connections::choices(&l.lib, "notion", "database", None).unwrap();
    assert_eq!(
        (picks[0].value.as_str(), picks[0].label.as_str()),
        ("ds-deals", "Deals")
    );
}

#[test]
fn a_report_becomes_a_page_once_the_person_has_seen_the_values() {
    let l = lake(&rule("ds-deals", true));
    let id = l.memory("Skis for case-good please");
    assert_eq!(l.step(&id, 1).state.as_deref(), Some("done"));
    assert_eq!(l.step(&id, 2).state.as_deref(), Some("waiting"));
    assert!(
        sent("/v1/pages", "case-good").is_empty(),
        "nothing is sent before the yes"
    );

    // the card: what Claude filled with the sentence it came from, what
    // the rule fixed, and nothing for the column the rule leaves empty
    let values = l.values(&id);
    let names: Vec<&str> = values.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Name",
            "Bought",
            "Link",
            "Price",
            "Shop",
            "Page text",
            "Database"
        ]
    );
    let price = value(&values, "Price");
    assert_eq!(price.value, json!(449.99));
    assert_eq!(price.by.as_deref(), Some("claude"));
    assert_eq!(price.source.as_deref(), Some(SENTENCE));
    assert_eq!(value(&values, "Name").value, json!("Maverick"));
    assert_eq!(
        value(&values, "Link").value,
        json!("https://evo.com/maverick")
    );
    let shop = value(&values, "Shop");
    assert_eq!(
        (&shop.value, shop.by.as_deref()),
        (&json!("Evo"), Some("rule"))
    );

    // the fill call: one, forced into a closed form, told the field and
    // option names and the hint, and nothing of the library
    let fills = sent("/v1/messages", "Fill these fields");
    let fills: Vec<&Value> = fills
        .iter()
        .filter(|b| b.to_string().contains("case-good"))
        .collect();
    assert_eq!(fills.len(), 1);
    let format = &fills[0]["output_config"]["format"];
    assert_eq!(format["type"], "json_schema");
    assert_eq!(format["schema"]["additionalProperties"], false);
    let one = &format["schema"]["properties"]["f1"];
    assert_eq!(one["required"], json!(["value", "source"]));
    assert_eq!(one["additionalProperties"], false);
    let prompt = fills[0]["messages"][0]["content"].as_str().unwrap();
    assert!(
        prompt.contains("The one deal the report recommends."),
        "{prompt}"
    );
    assert!(
        !prompt.contains("Shop") && !prompt.contains("Notes"),
        "only the fields left to Claude: {prompt}"
    );
    assert!(!fills[0].to_string().contains(&id));

    rules::approve(&l.lib, &l.index, &id, "ski", false).unwrap();
    assert_eq!(l.step(&id, 2).state.as_deref(), Some("done"));
    let pages = sent("/v1/pages", "case-good");
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    assert_eq!(
        page["parent"],
        json!({ "type": "data_source_id", "data_source_id": "ds-deals" })
    );
    // by Notion's id for each column, in Notion's shapes
    let p = &page["properties"];
    assert_eq!(p["title"]["title"][0]["text"]["content"], "Maverick");
    assert_eq!(p["prc"], json!({ "number": 449.99 }));
    assert_eq!(p["lnk"], json!({ "url": "https://evo.com/maverick" }));
    assert_eq!(p["shop"], json!({ "select": { "name": "Evo" } }));
    assert_eq!(p["bgt"], json!({ "checkbox": false }));
    assert!(p.get("nts").is_none() && p.get("ppl").is_none());
    assert!(page["markdown"].as_str().unwrap().starts_with(SENTENCE));

    // the page is a result the next step reads
    assert!(l.open()[0].starts_with("Saved Maverick at 449.99: https://www.notion.so/page-"));

    // the log says where and how much, never what
    let events = l.index.events_of(CONNECTOR_CALLED, 50).unwrap();
    let mine: Vec<_> = events
        .iter()
        .filter(|e| e.memory_id.as_deref() == Some(id.as_str()))
        .collect();
    let actions: Vec<&str> = mine
        .iter()
        .filter_map(|e| e.data["action"].as_str())
        .collect();
    for action in ["anthropic.ask", "anthropic.fill", "notion.create-page"] {
        assert!(actions.contains(&action), "{actions:?}");
    }
    let logged = serde_json::to_string(&mine.iter().map(|e| &e.data).collect::<Vec<_>>()).unwrap();
    assert!(
        !logged.contains("Maverick") && !logged.contains(TOKEN) && !logged.contains(KEY),
        "{logged}"
    );

    // taking the rule's work back moves the page to Notion's trash
    rules::undo(&l.lib, &l.index, &id, "ski").unwrap();
    let wire = WIRE.lock().unwrap();
    let trashed: Vec<&Request> = wire.iter().filter(|r| r.method == "PATCH").collect();
    assert_eq!(trashed.len(), 1);
    assert_eq!(
        trashed[0].body.as_deref(),
        Some(br#"{"in_trash":true}"#.as_slice())
    );
}

#[test]
fn a_report_chatgpt_wrote_has_its_fields_filled_by_chatgpt_and_claude_never_sees_it() {
    let rule = rule("ds-deals", true).replace("anthropic.ask", "openai.ask");
    let l = lake(&rule);
    let id = l.memory("Skis for case-chatgpt please");
    assert_eq!(l.step(&id, 2).state.as_deref(), Some("waiting"));
    let values = l.values(&id);
    let price = value(&values, "Price");
    assert_eq!(price.value, json!(449.99));
    assert_eq!(price.by.as_deref(), Some("chatgpt"));
    assert_eq!(price.source.as_deref(), Some(SENTENCE));
    assert!(values.iter().all(|f| f.name != "fill_with"));
    // the fill went to OpenAI, in the form its strict mode takes
    let fills = sent("/v1/responses", "Fill these fields");
    let fill = fills
        .iter()
        .find(|b| b.to_string().contains("case-chatgpt"))
        .expect("a fill call to OpenAI");
    let format = &fill["text"]["format"];
    assert_eq!(
        (&format["type"], &format["strict"]),
        (&json!("json_schema"), &json!(true))
    );
    assert_eq!(format["schema"]["additionalProperties"], false);
    assert_eq!(fill["store"], false);
    assert!(
        sent("/v1/messages", "case-chatgpt").is_empty(),
        "nothing of it went to Anthropic"
    );
}

#[test]
fn with_only_chatgpt_set_up_it_fills_the_fields_from_what_was_said() {
    let only_notion = rule("ds-deals", true)
        .replace("fill_from = \"report\"\n", "")
        .replace("{{ report.title }}", "{{ title }}")
        .replace("{{ report }}", "{{ text }}");
    let at = only_notion.find("[[rule.then]]").unwrap();
    let next = at + only_notion[at + 1..].find("[[rule.then]]").unwrap() + 1;
    let l = lake(&format!("{}{}", &only_notion[..at], &only_notion[next..]));
    connections::off(&l.lib, "anthropic").unwrap();
    let id = l.memory(&format!("{SENTENCE} That is for case-alone."));
    let m = Library::read_memory(&l.lib.find_dir(&id).unwrap()).unwrap();
    assert_eq!(m.runs["rule:ski/1"].state.as_deref(), Some("waiting"));
    let rel = m.runs["rule:ski/1"].values.clone().expect("a values file");
    let values = made::read_fields(&l.lib.find_dir(&id).unwrap(), &rel).unwrap();
    assert_eq!(value(&values, "Price").by.as_deref(), Some("chatgpt"));
    assert_eq!(sent("/v1/responses", "case-alone").len(), 1);
    assert!(sent("/v1/messages", "case-alone").is_empty());
}

#[test]
fn a_number_that_is_not_in_its_source_sentence_is_emptied_and_says_why() {
    let l = lake(&rule("ds-deals", true));
    let id = l.memory("Skis for case-slip please");
    let values = l.values(&id);
    let price = value(&values, "Price");
    assert_eq!(
        price.value,
        Value::Null,
        "44999 is not what the report says"
    );
    assert_eq!(
        price.note.as_deref(),
        Some("could not confirm: the number did not match the text")
    );
    assert_eq!(
        value(&values, "Name").value,
        json!("Maverick"),
        "the others stand"
    );
    rules::approve(&l.lib, &l.index, &id, "ski", false).unwrap();
    let page = sent("/v1/pages", "case-slip").remove(0);
    assert!(page["properties"].get("prc").is_none(), "{page}");
    assert!(!page["properties"].to_string().contains("44999"));
}

#[test]
fn a_field_the_rule_names_that_notion_has_lost_stops_the_run_with_its_name() {
    let l = lake(&rule("ds-gone", false));
    let id = l.memory("Skis for case-gone please");
    let step = l.step(&id, 2);
    assert_eq!(step.state.as_deref(), Some("failed"));
    let why = step.error.unwrap();
    assert!(
        why.starts_with("Notion has no Shop field in Deals any more."),
        "{why}"
    );
    assert!(sent("/v1/messages", "Fill these fields")
        .iter()
        .all(|b| !b.to_string().contains("case-gone")));
    assert!(sent("/v1/pages", "case-gone").is_empty());
    assert!(
        l.open()
            .iter()
            .any(|n| n.contains("Notion has no Shop field")),
        "{:?}",
        l.open()
    );
}

#[test]
fn a_renamed_column_is_still_filled_because_the_rule_keeps_its_id() {
    let l = lake(&rule("ds-renamed", false));
    let id = l.memory("Skis for case-renamed please");
    assert_eq!(
        l.step(&id, 2).state.as_deref(),
        Some("done"),
        "{:?}",
        l.step(&id, 2).error
    );
    let page = sent("/v1/pages", "case-renamed").remove(0);
    assert_eq!(
        page["properties"]["shop"],
        json!({ "select": { "name": "Evo" } })
    );
    let rel = l.step(&id, 2).result.unwrap();
    let made = made::read(&l.lib.find_dir(&id).unwrap(), &rel).unwrap();
    assert_eq!(made.field("Store"), "Evo");
}

#[test]
fn an_answer_that_is_not_the_form_is_asked_for_once_more_and_then_fails() {
    let l = lake(&rule("ds-deals", false));
    for case in ["case-garbled", "case-unmatched"] {
        let id = l.memory(&format!("Skis for {case} please"));
        assert_eq!(
            l.step(&id, 2).state.as_deref(),
            Some("done"),
            "{case}: {:?}",
            l.step(&id, 2).error
        );
        assert_eq!(sent("/v1/pages", case).len(), 1);
    }
    let id = l.memory("Skis for case-hopeless please");
    let step = l.step(&id, 2);
    assert_eq!(step.state.as_deref(), Some("failed"));
    assert!(step
        .error
        .unwrap()
        .contains("Claude could not fill the fields"));
    assert!(sent("/v1/pages", "case-hopeless").is_empty());
    let fills = sent("/v1/messages", "Fill these fields");
    assert_eq!(
        fills
            .iter()
            .filter(|b| b.to_string().contains("case-hopeless"))
            .count(),
        2
    );
}

#[test]
fn a_page_claude_gave_no_name_takes_the_steps_title_and_a_database_goes_by_its_own_id_too() {
    let l = lake(&rule("https://www.notion.so/andras/db-whole", false));
    let id = l.memory("Skis for case-unnamed please");
    assert_eq!(
        l.step(&id, 2).state.as_deref(),
        Some("done"),
        "{:?}",
        l.step(&id, 2).error
    );
    let page = sent("/v1/pages", "case-unnamed").remove(0);
    assert_eq!(
        page["properties"]["title"]["title"][0]["text"]["content"],
        "Powder skis"
    );
    assert_eq!(page["parent"]["data_source_id"], "ds-deals");
}

#[test]
fn the_builder_keeps_a_steps_switches_and_fields_and_the_rule_it_writes_runs() {
    use rules::{Simple, SimpleAct, SimpleField};
    let l = lake("");
    let args = |pairs: &[(&str, &str)]| {
        let pairs = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        pairs.collect::<BTreeMap<_, _>>()
    };
    let ask = SimpleAct {
        action: "anthropic.ask".into(),
        args: args(&[("prompt", "Find the best deals."), ("into", "report")]),
        flags: BTreeMap::from([("search".to_string(), true)]),
        fields: BTreeMap::new(),
    };
    let shop = SimpleField {
        name: "Shop".into(),
        always: Some("Evo".into()),
        empty: false,
    };
    let notes = SimpleField {
        name: "Notes".into(),
        always: None,
        empty: true,
    };
    let page = SimpleAct {
        action: "notion.create-page".into(),
        args: args(&[
            ("database", "ds-deals"),
            ("content", "{{ report }}"),
            ("title", "{{ report.title }}"),
            ("fill_from", "report"),
            ("into", "page"),
        ]),
        flags: BTreeMap::from([("ask_first".to_string(), true)]),
        fields: BTreeMap::from([("shop".to_string(), shop), ("nts".to_string(), notes)]),
    };
    let rule = Simple {
        id: String::new(),
        title: "Research lands in Notion".into(),
        groups: Vec::new(),
        then: vec![ask, page],
    };
    let id = rules::save(&l.lib, &rule).unwrap();
    let listing = rules::list(&l.lib, &l.index).unwrap();
    let saved = listing.rules.iter().find(|r| r.id == id).unwrap();
    let simple = saved.simple.clone().expect("the form can hold it");
    assert_eq!(simple.then, rule.then);
    let file = std::fs::read_to_string(l.lib.rules_dir().join(rules::APP_FILE)).unwrap();
    assert!(
        file.contains("ask_first = true") && file.contains("search = true"),
        "{file}"
    );
    assert!(
        file.contains("always = \"Evo\"") && file.contains("empty = true"),
        "{file}"
    );

    // and it runs as written: the card waits with the rule's own value in it
    let memory = l.memory("Skis for case-built please");
    let m = Library::read_memory(&l.lib.find_dir(&memory).unwrap()).unwrap();
    let step = &m.runs[&format!("rule:{id}/2")];
    assert_eq!(step.state.as_deref(), Some("waiting"));
    let values = made::read_fields(
        &l.lib.find_dir(&memory).unwrap(),
        step.values.as_ref().unwrap(),
    )
    .unwrap();
    assert_eq!(value(&values, "Shop").value, json!("Evo"));
    assert_eq!(value(&values, "Price").value, json!(449.99));
    let picks = connections::choices(&l.lib, "notion", "fields:ds-deals", None).unwrap();
    let names: Vec<&str> = picks.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(names, ["Name", "Bought", "Link", "Notes", "Price", "Shop"]);
}

#[test]
fn trying_a_rule_sends_nothing_and_shows_the_last_real_report_and_what_would_go() {
    let l = lake(&rule("ds-deals", true));
    let id = l.memory("Skis for case-tried please");
    // other tests share the wire: count this one's requests by its word
    let mine = || sent("", "case-tried").len();
    let before = mine();
    let files = |dir: &std::path::Path| {
        let mut all = Vec::new();
        let mut open = vec![dir.to_path_buf()];
        while let Some(d) = open.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                match e.path().is_dir() {
                    true => open.push(e.path()),
                    false => all.push((e.path(), std::fs::read(e.path()).unwrap())),
                }
            }
        }
        all.sort();
        all
    };
    let dir = l.lib.find_dir(&id).unwrap();
    let on_disk = files(&dir);

    let tried = rules::try_rule(&l.lib, &l.index, &id, "ski").unwrap();
    assert!(tried.holds);
    assert_eq!(tried.steps.len(), 3);
    // the report is the one the real run made, and says so
    let report = &tried.steps[0];
    assert!(report.reused.is_some());
    assert!(report.made.as_ref().unwrap().text().starts_with(SENTENCE));
    // the page step: what the rule itself fixes, the text, and a line for what Claude will fill
    let page = &tried.steps[1];
    assert_eq!(value(&page.values, "Shop").value, json!("Evo"));
    assert!(value(&page.values, "content")
        .value
        .as_str()
        .unwrap()
        .starts_with(SENTENCE));
    assert_eq!(
        value(&page.values, "Other fields").value,
        json!("filled when the rule really runs")
    );
    assert!(page.values.iter().all(|f| f.name != "fill_from"));
    // nobody was asked, nothing was written, nothing waits
    assert_eq!(mine(), before, "no request left");
    assert_eq!(files(&dir), on_disk);
    assert!(rules::try_rule(&l.lib, &l.index, &id, "no.such").is_err());
}
