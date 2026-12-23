//! ChatGPT's models, through OpenAI's Responses API with the person's own
//! key. Request shapes as documented by OpenAI in December 2026; nothing
//! here has been tried against the real service by a test, which all run
//! against a stand-in (tests/ask_chatgpt.rs). What it shares with Claude
//! is in `asker`: this file is only OpenAI's request and answer shapes.
use std::time::Duration;

use serde_json::{json, Value};

use super::asker::{self, Answer, Ask, End, Service};
use super::{
    ActionInfo, Choice, Connection, Ctx, Declaration, Makes, Output, Request, Response, SetupStep,
    Stop,
};
use crate::plugins::Reach;

pub const ID: &str = "openai";
pub const ASK: &str = "openai.ask";
/// Filling fields for another action (`connections::fill`). Lake's own:
/// rules are not offered it.
pub const FILL: &str = "openai.fill";
const HOST: &str = "api.openai.com";
/// The model a new setup starts with: the one OpenAI's documents say to
/// begin with, December 2026. The person can choose another.
pub const DEFAULT_MODEL: &str = "gpt-6.3-astra";
/// Room for the answer and the reasoning before it, which OpenAI counts
/// together and says to leave at least this much for.
const MAX_TOKENS: u32 = 25_000;
/// The most web searches one question may make.
const MAX_SEARCHES: u32 = 10;
/// Models whose names begin "gpt-" and that do not answer questions in text.
const NOT_FOR_TEXT: [&str; 6] = ["image", "realtime", "live", "audio", "transcribe", "oss"];

pub struct OpenAi {
    /// Wait between tries. Tests do not.
    wait: fn(Duration),
}

impl Default for OpenAi {
    fn default() -> Self {
        OpenAi {
            wait: std::thread::sleep,
        }
    }
}

impl OpenAi {
    /// For tests: the same connection, without the waits between tries.
    #[doc(hidden)]
    pub fn impatient() -> Self {
        OpenAi { wait: |_| {} }
    }
}

fn base(cx: &Ctx, method: &'static str, path: &str) -> Request {
    Request::new(method, format!("https://{HOST}{path}")).header(
        "authorization",
        &format!("Bearer {}", cx.key.unwrap_or_default()),
    )
}

/// What OpenAI said was wrong, in its words, or the bare status.
fn said(response: &Response) -> String {
    let told = response.json().and_then(|v| {
        let e = &v["error"];
        let message = e["message"].as_str()?;
        Some(match e["type"].as_str().or(e["code"].as_str()) {
            Some(kind) => format!("{message} ({kind})"),
            None => message.to_string(),
        })
    });
    told.unwrap_or_else(|| format!("status {}", response.status))
}

fn turned_down(response: &Response) -> Stop {
    asker::turned_down("OpenAI", response, &said(response))
}

impl Service for OpenAi {
    fn name(&self) -> &'static str {
        "ChatGPT"
    }

    /// One response of the Responses API, not kept by OpenAI as a
    /// conversation (`store: false`) and not streamed.
    fn ask(&self, cx: &Ctx, ask: &Ask) -> Result<Answer, Stop> {
        let mut body = json!({
            "model": asker::model(cx, DEFAULT_MODEL),
            "store": false,
            "max_output_tokens": MAX_TOKENS,
            "reasoning": { "effort": "medium" },
            "input": [
                { "role": "developer", "content": ask.brief },
                { "role": "user", "content": ask.asked },
            ],
        });
        if let Some(schema) = ask.schema {
            body["reasoning"] = json!({ "effort": "low" });
            body["text"] = json!({
                "format": { "type": "json_schema", "name": "fields", "strict": true, "schema": schema },
            });
        }
        if ask.search {
            body["tools"] = json!([{ "type": "web_search" }]);
            body["max_tool_calls"] = json!(MAX_SEARCHES);
        }
        let request = base(cx, "POST", "/v1/responses")
            .json(&body)
            .timeout(Duration::from_secs(600));
        let response = asker::send("OpenAI", self.wait, cx, &request, said)?;
        let response = response
            .json()
            .ok_or_else(|| Stop::failed("OpenAI's answer could not be read"))?;
        let status = response["status"].as_str().unwrap_or_default();
        let mut answer = Answer::new(match status {
            "completed" => End::Done,
            "incomplete" => match response["incomplete_details"]["reason"].as_str() {
                Some("max_output_tokens") => End::Cut,
                Some("content_filter") => {
                    End::Refused(Some("OpenAI's content filter stopped the answer".into()))
                }
                other => End::Other(other.unwrap_or(status).to_string()),
            },
            "failed" => {
                return Err(Stop::failed(format!(
                    "OpenAI could not answer: {}",
                    response["error"]["message"]
                        .as_str()
                        .or(response["error"]["code"].as_str())
                        .unwrap_or("it did not say why")
                )))
            }
            other => End::Other(other.to_string()),
        });
        let items = response["output"].as_array().into_iter().flatten();
        for item in items.filter(|i| i["type"] == "message") {
            for part in item["content"].as_array().into_iter().flatten() {
                match part["type"].as_str() {
                    Some("output_text") => {
                        let noted = part["annotations"].as_array().into_iter().flatten();
                        answer.push(
                            part["text"].as_str().unwrap_or_default(),
                            noted
                                .filter(|a| a["type"] == "url_citation")
                                .filter_map(|a| a["url"].as_str()),
                        );
                    }
                    // a refusal comes in place of the text, whatever the status
                    Some("refusal") => {
                        answer.end = End::Refused(part["refusal"].as_str().map(str::to_string));
                    }
                    _ => {}
                }
            }
        }
        Ok(answer)
    }
}

impl Connection for OpenAi {
    fn declaration(&self) -> Declaration {
        Declaration {
            id: ID.into(),
            name: "ChatGPT".into(),
            about: "Lets your rules ask OpenAI's models, the ones behind ChatGPT, to read a memory and write about it, with a web search when you turn that on.".into(),
            hosts: vec![HOST.into()],
            sends: "The words of the one memory a rule picked, the rule's prompt, your About me note if the prompt uses it, and any earlier result the prompt names. When a step leaves fields for ChatGPT to fill: the result they are filled from, and the names of those fields and of their options".into(),
            never: "Audio, voices, other memories, file paths, or your name unless it is in those words".into(),
            costs: "Billed by OpenAI to your own API key, apart from any ChatGPT subscription".into(),
            keeps: "OpenAI keeps requests for up to 30 days to watch for abuse. Lake asks it not to store them as conversations".into(),
            caps: asker::caps(),
        }
    }

    fn setup(&self) -> Vec<SetupStep> {
        vec![
            SetupStep::Key {
                label: "Paste your key".into(),
                help: "Make an API key on OpenAI's platform, then paste it here. A ChatGPT subscription does not come with one. Lake keeps it in this computer's keychain and nowhere else.".into(),
                page: "https://platform.openai.com/api-keys".into(),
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
            title: "Ask ChatGPT".into(),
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
        let response = cx.http.send(base(cx, "GET", "/v1/models"))?;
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
        let response = cx.http.send(base(cx, "GET", "/v1/models"))?;
        if !response.ok() {
            return Err(turned_down(&response));
        }
        let listed = response.json().unwrap_or_default();
        // OpenAI lists every kind of model and gives them no other name
        let mut models: Vec<Choice> = listed["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str())
            .filter(|id| id.starts_with("gpt-") && !NOT_FOR_TEXT.iter().any(|w| id.contains(w)))
            .map(|id| Choice {
                value: id.to_string(),
                label: id.to_string(),
            })
            .collect();
        models.sort_by(|a, b| b.value.cmp(&a.value));
        if !models.iter().any(|m| m.value == DEFAULT_MODEL) {
            models.insert(
                0,
                Choice {
                    value: DEFAULT_MODEL.into(),
                    label: DEFAULT_MODEL.into(),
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
            other => Err(Stop::failed(format!("ChatGPT has no action {other}"))),
        }
    }
}
