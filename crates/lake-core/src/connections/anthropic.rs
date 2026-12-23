//! Claude, through Anthropic's Messages API with the person's own key.
//! Request shapes as documented by Anthropic in December 2026 (API version
//! 2026-10-21); nothing here has been tried against the real service by a
//! test, which all run against a stand-in (tests/ask_claude.rs). What it
//! shares with the other models is in `asker`.
use std::time::Duration;

use serde_json::{json, Value};

use super::asker::{self, Answer, Ask, End, Service};
use super::{
    ActionInfo, Choice, Connection, Ctx, Declaration, Makes, Output, Request, Response, SetupStep,
    Stop,
};
use crate::plugins::Reach;

pub const ID: &str = "anthropic";
pub const ASK: &str = "anthropic.ask";
/// Filling fields for another action (`connections::fill`). Lake's own:
/// rules are not offered it.
pub const FILL: &str = "anthropic.fill";
const HOST: &str = "api.anthropic.com";
const API_VERSION: &str = "2026-10-21";
/// The model a new setup starts with. The person can choose another.
pub const DEFAULT_MODEL: &str = "claude-opus-5-6";
/// Anthropic's web search tool, as of December 2026.
const WEB_SEARCH: &str = "web_search_20260318";
/// Room for the answer and the thinking before it. More than this wants a
/// streamed request, which Lake does not make yet.
const MAX_TOKENS: u32 = 16_000;
/// How often a paused turn (a long search) is picked up again.
const MAX_RESUMES: usize = 6;

pub struct Anthropic {
    /// Wait between tries. Tests do not.
    wait: fn(Duration),
}

impl Default for Anthropic {
    fn default() -> Self {
        Anthropic {
            wait: std::thread::sleep,
        }
    }
}

impl Anthropic {
    /// For tests: the same connection, without the waits between tries.
    #[doc(hidden)]
    pub fn impatient() -> Self {
        Anthropic { wait: |_| {} }
    }
}

fn base(cx: &Ctx, method: &'static str, path: &str) -> Request {
    Request::new(method, format!("https://{HOST}{path}"))
        .header("x-api-key", cx.key.unwrap_or_default())
        .header("anthropic-version", API_VERSION)
}

/// What Anthropic said was wrong, in its words, or the bare status.
fn said(response: &Response) -> String {
    let told = response.json().and_then(|v| {
        let e = &v["error"];
        Some(format!(
            "{} ({})",
            e["message"].as_str()?,
            e["type"].as_str()?
        ))
    });
    told.unwrap_or_else(|| format!("status {}", response.status))
}

fn turned_down(response: &Response) -> Stop {
    asker::turned_down("Anthropic", response, &said(response))
}

impl Service for Anthropic {
    fn name(&self) -> &'static str {
        "Claude"
    }

    /// One turn of the Messages API: the request, and again for as long as
    /// Anthropic pauses a long search to be picked up (`pause_turn`).
    fn ask(&self, cx: &Ctx, ask: &Ask) -> Result<Answer, Stop> {
        let mut body = json!({
            "model": asker::model(cx, DEFAULT_MODEL),
            "max_tokens": MAX_TOKENS,
            "output_config": { "effort": "medium" },
            "system": ask.brief,
            "messages": [{ "role": "user", "content": ask.asked }],
        });
        if let Some(schema) = ask.schema {
            body["max_tokens"] = json!(8000);
            body["output_config"] = json!({
                "effort": "low",
                "format": { "type": "json_schema", "schema": schema },
            });
        }
        if ask.search {
            body["tools"] = json!([{ "type": WEB_SEARCH, "name": "web_search", "max_uses": 10 }]);
        }
        let mut resumes = 0;
        loop {
            let request = base(cx, "POST", "/v1/messages")
                .json(&body)
                .timeout(Duration::from_secs(600));
            let response = asker::send("Anthropic", self.wait, cx, &request, said)?;
            let message = response
                .json()
                .ok_or_else(|| Stop::failed("Anthropic's answer could not be read"))?;
            let stop = message["stop_reason"].as_str().unwrap_or_default();
            if stop == "pause_turn" && resumes < MAX_RESUMES {
                resumes += 1;
                // the paused answer goes back unchanged and the service goes on
                let paused = json!({ "role": "assistant", "content": message["content"] });
                if let Some(messages) = body["messages"].as_array_mut() {
                    messages.push(paused);
                }
                if let Some(id) = message["container"]["id"].as_str() {
                    body["container"] = json!(id);
                }
                continue;
            }
            let details = &message["stop_details"];
            let mut answer = Answer::new(match stop {
                "end_turn" | "stop_sequence" => End::Done,
                "max_tokens" => End::Cut,
                "pause_turn" => End::Searching,
                "schema_enforcement_failed" => End::Malformed,
                "refusal" => End::Refused(
                    details["explanation"]
                        .as_str()
                        .or(details["category"].as_str())
                        .map(str::to_string),
                ),
                other => End::Other(other.to_string()),
            });
            let blocks = message["content"].as_array().into_iter().flatten();
            for block in blocks.filter(|b| b["type"] == "text") {
                let cited = block["citations"].as_array().into_iter().flatten();
                answer.push(
                    block["text"].as_str().unwrap_or_default(),
                    cited.filter_map(|c| c["url"].as_str()),
                );
            }
            return Ok(answer);
        }
    }
}

impl Connection for Anthropic {
    fn declaration(&self) -> Declaration {
        Declaration {
            id: ID.into(),
            name: "Claude".into(),
            about: "Lets your rules ask Claude to read a memory and write about it, with a web search when you turn that on.".into(),
            hosts: vec![HOST.into()],
            sends: "The words of the one memory a rule picked, the rule's prompt, your About me note if the prompt uses it, and any earlier result the prompt names. When a step leaves fields for Claude to fill: the result they are filled from, and the names of those fields and of their options".into(),
            never: "Audio, voices, other memories, file paths, or your name unless it is in those words".into(),
            costs: "Billed by Anthropic to your own key".into(),
            keeps: "Anthropic keeps requests for up to 30 days".into(),
            caps: asker::caps(),
        }
    }

    fn setup(&self) -> Vec<SetupStep> {
        vec![
            SetupStep::Key {
                label: "Paste your key".into(),
                help: "Make a key in the Claude Console, then paste it here. Lake keeps it in this computer's keychain and nowhere else.".into(),
                page: "https://platform.claude.com/docs/en/get-api-key".into(),
            },
            SetupStep::Choose {
                id: "model".into(),
                label: "Model".into(),
                help: "Larger models answer better and cost more.".into(),
                default: DEFAULT_MODEL.into(),
            },
        ]
    }

    fn actions(&self) -> Vec<ActionInfo> {
        vec![ActionInfo {
            id: ASK.into(),
            title: "Ask Claude".into(),
            reach: Reach::Inside,
            makes: Some(Makes::Document),
            slow: true,
            again: true,
        }]
    }

    fn inner(&self) -> Vec<ActionInfo> {
        vec![ActionInfo {
            id: FILL.into(),
            title: "Fill fields".into(),
            reach: Reach::Inside,
            makes: Some(Makes::Fields),
            slow: false,
            again: true,
        }]
    }

    /// The models list: it spends nothing and sends none of the person's text.
    fn test(&self, cx: &Ctx) -> Result<String, Stop> {
        let response = cx.http.send(base(cx, "GET", "/v1/models?limit=1"))?;
        if !response.ok() {
            return Err(turned_down(&response));
        }
        Ok("Checked by listing the models it can use. Nothing was billed and none of your text was sent.".into())
    }

    fn choices(&self, cx: &Ctx, step: &str) -> Result<Vec<Choice>, Stop> {
        if step != "model" {
            return Err(Stop::failed(format!(
                "there is nothing to choose for {step}"
            )));
        }
        let response = cx.http.send(base(cx, "GET", "/v1/models?limit=100"))?;
        if !response.ok() {
            return Err(turned_down(&response));
        }
        let listed = response.json().unwrap_or_default();
        let mut models: Vec<Choice> = listed["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = m["id"].as_str()?;
                Some(Choice {
                    value: id.to_string(),
                    label: m["display_name"].as_str().unwrap_or(id).to_string(),
                })
            })
            .collect();
        if !models.iter().any(|m| m.value == DEFAULT_MODEL) {
            models.insert(
                0,
                Choice {
                    value: DEFAULT_MODEL.into(),
                    label: "Claude Opus 5.6".into(),
                },
            );
        }
        Ok(models)
    }

    fn meter(&self, _action: &str, input: &Value) -> String {
        asker::meter(input)
    }

    fn call(&self, cx: &Ctx, action: &str, input: &Value) -> Result<Output, Stop> {
        match action {
            ASK => asker::ask(self, cx, input),
            FILL => asker::fill(self, cx, input),
            other => Err(Stop::failed(format!("Claude has no action {other}"))),
        }
    }
}
