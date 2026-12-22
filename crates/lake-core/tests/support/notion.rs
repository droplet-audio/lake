//! A destination that takes fields, for the tests of field filling: the
//! Notion connection Lake had until the person said they do not use it
//! (December 2026). Lake itself has no such connection now; this keeps the
//! form, fill and finish path of `lake_core::connections` exercised, and
//! is where to start if a destination with fields is wanted again.
//!
//! Set up with an internal integration token the person makes in Notion
//! and shares databases with. Every run reads the database's columns
//! first, so the fields are the ones Notion has now; a rule names a column
//! by Notion's id for it, which outlives a rename.
use std::time::Duration;

use serde_json::{json, Map, Value};

use lake_core::connections::fill::{self, Form, Kind, Wanted, MAX_FIELDS, UNCONFIRMED};
use lake_core::connections::{
    ActionInfo, Cap, Choice, Connection, Ctx, Declaration, Makes, Output, Request, Response,
    SetupStep, Stop,
};
use lake_core::plugins::Reach;
use lake_core::rules::made::{Field, Made};

pub const ID: &str = "notion";
pub const CREATE_PAGE: &str = "notion.create-page";
const HOST: &str = "api.notion.com";
/// The version Notion's reference documents (read December 2026).
const API_VERSION: &str = "2026-03-11";
/// Notion takes at most this many characters in one piece of text.
const TEXT_PIECE: usize = 2000;

pub struct Notion {
    wait: fn(Duration),
}

impl Default for Notion {
    fn default() -> Self {
        Notion {
            wait: std::thread::sleep,
        }
    }
}

/// One column of a database, of a kind Lake fills.
#[derive(Debug, Clone)]
struct Column {
    id: String,
    name: String,
    /// Notion's word for the kind: title, rich_text, number, select,
    /// status, url, date, checkbox.
    kind: String,
    options: Vec<String>,
}

impl Column {
    fn key(&self) -> String {
        format!("field:{}", self.id)
    }

    fn wanted(&self) -> Kind {
        match self.kind.as_str() {
            "number" => Kind::Number,
            "select" | "status" => Kind::Choice,
            "url" => Kind::Link,
            "date" => Kind::Date,
            "checkbox" => Kind::Tick,
            _ => Kind::Text,
        }
    }
}

struct Database {
    id: String,
    name: String,
    columns: Vec<Column>,
}

fn request(cx: &Ctx, method: &'static str, path: &str) -> Request {
    Request::new(method, format!("https://{HOST}{path}"))
        .header(
            "authorization",
            &format!("Bearer {}", cx.key.unwrap_or_default()),
        )
        .header("notion-version", API_VERSION)
}

fn said(response: &Response) -> String {
    let told = response
        .json()
        .and_then(|v| v["message"].as_str().map(str::to_string));
    told.unwrap_or_else(|| format!("status {}", response.status))
}

fn turned_down(response: &Response) -> Stop {
    match response.status {
        401 => Stop::setup(
            "Notion did not accept the token. Set the connection up again with one that works",
        ),
        403 => Stop::failed(format!(
            "Notion does not let Lake's integration do that: {}. In Notion, give the integration \
             leave to insert content",
            said(response)
        )),
        _ => Stop::failed(format!(
            "Notion turned the request down: {}",
            said(response)
        )),
    }
}

fn plain(rich: &Value) -> String {
    let pieces = rich.as_array().into_iter().flatten();
    pieces
        .filter_map(|piece| piece["plain_text"].as_str())
        .collect()
}

/// Text as Notion takes it: pieces of at most 2,000 characters.
fn rich(text: &str) -> Value {
    let chars: Vec<char> = text.chars().collect();
    let pieces: Vec<Value> = chars
        .chunks(TEXT_PIECE)
        .map(|piece| json!({ "text": { "content": piece.iter().collect::<String>() } }))
        .collect();
    Value::Array(pieces)
}

/// A database id as people have it: bare, with dashes, or the address of
/// the database's page.
fn bare(id: &str) -> String {
    let id = id.trim();
    let id = id.split(['?', '#']).next().unwrap_or(id);
    let last = id.rsplit('/').next().unwrap_or(id);
    // a page address ends "Title-<32 hex digits>"
    let hex: String = last.chars().filter(char::is_ascii_hexdigit).collect();
    match (id.starts_with("https://"), hex.len() >= 32) {
        (true, true) => hex[hex.len() - 32..].to_string(),
        _ => last.to_string(),
    }
}

impl Notion {
    /// For tests: no waiting between tries.
    pub fn impatient() -> Self {
        Notion { wait: |_| {} }
    }

    /// Send; when Notion says "slow down" it made nothing, so wait as long
    /// as it asks and send again. Reads are also sent again after an error
    /// of Notion's own; a write is not, since it may have gone through.
    fn send(&self, cx: &Ctx, request: &Request) -> Result<Response, Stop> {
        let reads = request.method == "GET";
        let mut last = String::new();
        for attempt in 0..3 {
            match cx.http.send(request.clone()) {
                Ok(r) if r.ok() => return Ok(r),
                Ok(r) if r.status == 429 || (reads && matches!(r.status, 500..=504 | 529)) => {
                    let asked = r.header("retry-after").and_then(|s| s.parse::<u64>().ok());
                    (self.wait)(Duration::from_secs(asked.unwrap_or(2 << attempt).min(60)));
                    last = said(&r);
                }
                Ok(r) => return Err(turned_down(&r)),
                Err(e @ lake_core::connections::HttpError::Refused(_)) => return Err(e.into()),
                Err(e) if reads => last = e.to_string(),
                Err(e) => return Err(e.into()),
            }
        }
        Err(Stop::failed(format!(
            "Notion could not be reached after 3 tries: {last}. Retry in a while"
        )))
    }

    /// The database as it is now. `id` is a data source's id, or the id or
    /// address of a database, whose first data source is taken.
    fn database(&self, cx: &Ctx, id: &str) -> Result<Database, Stop> {
        let id = bare(id);
        if id.is_empty() {
            return Err(Stop::failed(
                "the step does not say which Notion database the page goes in",
            ));
        }
        let hidden = || {
            Stop::failed(
                "Notion cannot find that database, or it is not shared with Lake's integration. \
                 In Notion, open the database's ••• menu, then Connections, and add the integration",
            )
        };
        let found = |r: &Response| !matches!(r.status, 400 | 404);
        let mut response = cx
            .http
            .send(request(cx, "GET", &format!("/v1/data_sources/{id}")))?;
        if !found(&response) {
            // perhaps the id of the database itself, as its address has it
            let whole = cx
                .http
                .send(request(cx, "GET", &format!("/v1/databases/{id}")))?;
            if !found(&whole) {
                return Err(hidden());
            }
            if !whole.ok() {
                return Err(turned_down(&whole));
            }
            let sources = whole.json().unwrap_or_default();
            let first = sources["data_sources"][0]["id"]
                .as_str()
                .ok_or_else(hidden)?;
            response = self.send(
                cx,
                &request(cx, "GET", &format!("/v1/data_sources/{first}")),
            )?;
        } else if !response.ok() {
            response = self.send(cx, &request(cx, "GET", &format!("/v1/data_sources/{id}")))?;
        }
        let source = response
            .json()
            .ok_or_else(|| Stop::failed("Notion's answer about the database could not be read"))?;
        let mut columns: Vec<Column> = source["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, p)| {
                let kind = p["type"].as_str()?;
                let fills = [
                    "title",
                    "rich_text",
                    "number",
                    "select",
                    "status",
                    "url",
                    "date",
                    "checkbox",
                ];
                if !fills.contains(&kind) {
                    return None;
                }
                let options = p[kind]["options"].as_array().into_iter().flatten();
                Some(Column {
                    id: p["id"].as_str()?.to_string(),
                    name: p["name"].as_str().unwrap_or(name).to_string(),
                    kind: kind.to_string(),
                    options: options
                        .filter_map(|o| o["name"].as_str().map(str::to_string))
                        .collect(),
                })
            })
            .collect();
        // the title first, the rest by name
        columns.sort_by_key(|c| (c.kind != "title", c.name.to_lowercase()));
        Ok(Database {
            id: source["id"].as_str().unwrap_or(&id).to_string(),
            name: match plain(&source["title"]) {
                name if name.trim().is_empty() => "the database".to_string(),
                name => name,
            },
            columns,
        })
    }

    fn create(&self, cx: &Ctx, input: &Value) -> Result<Output, Stop> {
        let db = self.database(cx, input["database"].as_str().unwrap_or_default())?;
        let mut properties = Map::new();
        let mut made = Vec::new();
        let mut titled = false;
        // a rule's own table of fields, for a call no form came before
        let pinned = input["fields"].as_object().into_iter().flatten();
        let pinned =
            pinned.filter_map(|(id, how)| Some((format!("field:{id}"), how.get("always")?)));
        let direct = input.as_object().into_iter().flatten();
        let direct = direct.map(|(key, value)| (key.clone(), value));
        for (key, value) in pinned.chain(direct) {
            let Some(id) = key.strip_prefix("field:") else {
                continue;
            };
            let column = db.columns.iter().find(|c| c.id == id).ok_or_else(|| {
                Stop::failed(format!(
                    "{} no longer has a field this step was to fill. Retry the step, so Lake reads \
                     the database again",
                    db.name
                ))
            })?;
            if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()) {
                continue;
            }
            properties.insert(column.id.clone(), property(column, value)?);
            titled |= column.kind == "title";
            made.push(Field {
                name: column.name.clone(),
                value: value.clone(),
                ..Default::default()
            });
        }
        let content = input["content"].as_str().unwrap_or_default().trim();
        if let (false, Some(title)) = (titled, db.columns.iter().find(|c| c.kind == "title")) {
            let name = fallback_title(input, content);
            properties.insert(title.id.clone(), json!({ "title": rich(&name) }));
            made.insert(
                0,
                Field {
                    name: title.name.clone(),
                    value: json!(name),
                    ..Default::default()
                },
            );
        }
        let mut body = json!({
            "parent": { "type": "data_source_id", "data_source_id": db.id },
            "properties": properties,
        });
        if !content.is_empty() {
            body["markdown"] = json!(content);
        }
        let response = self.send(cx, &request(cx, "POST", "/v1/pages").json(&body))?;
        let page = response.json().ok_or_else(|| {
            Stop::failed("Notion made the page, but its answer could not be read")
        })?;
        let url = page["url"].as_str().unwrap_or_default();
        made.push(Field {
            name: "url".into(),
            value: json!(url),
            ..Default::default()
        });
        Ok(Output {
            note: format!("made a page in {}", db.name),
            made: Some(Made::Fields { fields: made }),
            receipt: page["id"].as_str().map(|id| json!({ "page": id })),
            ..Default::default()
        })
    }
}

/// The page's name when no field gave one: the step's `title`, else the
/// first heading of the page, else its first line.
fn fallback_title(input: &Value, content: &str) -> String {
    let given = input["title"].as_str().map(str::trim).unwrap_or_default();
    let line = content.lines().map(str::trim).find(|l| !l.is_empty());
    let name = match given {
        "" => line.unwrap_or("Untitled").trim_start_matches('#').trim(),
        given => given,
    };
    name.chars().take(200).collect()
}

/// A value as Notion wants it for a column of that kind.
fn property(column: &Column, value: &Value) -> Result<Value, Stop> {
    let wrong = |what: &str| {
        Stop::failed(format!(
            "{} takes {what} in Notion, and the step has {value} for it",
            column.name
        ))
    };
    let text = || match value {
        Value::String(s) => s.trim().to_string(),
        other => other.to_string(),
    };
    Ok(match column.kind.as_str() {
        "title" => json!({ "title": rich(&text()) }),
        "rich_text" => json!({ "rich_text": rich(&text()) }),
        "number" => {
            // a value the person typed on the card arrives as text
            let typed = || {
                text()
                    .replace([',', '$', '€', '£', ' '], "")
                    .parse::<f64>()
                    .ok()
            };
            let n = value
                .as_f64()
                .or_else(typed)
                .ok_or_else(|| wrong("a number"))?;
            json!({ "number": n })
        }
        kind @ ("select" | "status") => {
            // Notion would quietly make a new option for a name it has not got
            let name = text();
            if !column.options.contains(&name) {
                return Err(Stop::failed(format!(
                    "{} has no option \"{name}\" in Notion; it has {}",
                    column.name,
                    column.options.join(", ")
                )));
            }
            json!({ kind: { "name": name } })
        }
        "url" => match text() {
            link if link.starts_with("https://") || link.starts_with("http://") => {
                json!({ "url": link })
            }
            _ => return Err(wrong("a link")),
        },
        "date" => {
            let day = fill::day(&text(), jiff::Zoned::now().date());
            let day = day.ok_or_else(|| wrong("a day"))?;
            json!({ "date": { "start": day.to_string() } })
        }
        "checkbox" => match (value.as_bool(), text().to_lowercase().as_str()) {
            (Some(tick), _) => json!({ "checkbox": tick }),
            (None, "true" | "yes") => json!({ "checkbox": true }),
            (None, "false" | "no") => json!({ "checkbox": false }),
            _ => return Err(wrong("a tick or none")),
        },
        _ => return Err(wrong("something Lake cannot fill")),
    })
}

impl Connection for Notion {
    fn declaration(&self) -> Declaration {
        Declaration {
            id: ID.into(),
            name: "Notion".into(),
            about: "Lets your rules make a page in a Notion database you shared with Lake.".into(),
            hosts: vec![HOST.into()],
            sends: "The page a rule step makes: its text and the field values the step shows you, to the one database the step names".into(),
            never: "Audio, voices, other memories, or anything to a page or database the step does not name".into(),
            costs: "Nothing beyond your Notion plan".into(),
            keeps: "Notion keeps the page until you delete it there".into(),
            caps: vec![Cap {
                name: "calls".into(),
                label: "pages a day".into(),
                default: 50,
            }],
        }
    }

    fn setup(&self) -> Vec<SetupStep> {
        vec![SetupStep::Key {
            label: "Paste your integration token".into(),
            help: "In Notion, make an internal integration that may insert content, copy its token here, then share each database Lake should write to with it (the database's ••• menu, Connections). Lake keeps the token in this computer's keychain and nowhere else.".into(),
            page: "https://www.notion.so/profile/integrations".into(),
        }]
    }

    fn actions(&self) -> Vec<ActionInfo> {
        vec![ActionInfo {
            id: CREATE_PAGE.into(),
            title: "Make a Notion page".into(),
            reach: Reach::Own,
            makes: Some(Makes::Fields),
            slow: false,
            again: false,
        }]
    }

    /// Who the token is, and the databases it can see. Writes nothing.
    fn test(&self, cx: &Ctx) -> Result<String, Stop> {
        let me = self.send(cx, &request(cx, "GET", "/v1/users/me"))?;
        let me = me.json().unwrap_or_default();
        let workspace = me["bot"]["workspace_name"]
            .as_str()
            .unwrap_or("your workspace");
        let seen = self.choices(cx, "database")?;
        let names: Vec<&str> = seen.iter().map(|c| c.label.as_str()).collect();
        Ok(match names.len() {
            0 => format!(
                "Connected to {workspace}, but no database is shared with the integration yet. \
                 In Notion, open a database's ••• menu, then Connections, and add it."
            ),
            n => format!(
                "Connected to {workspace}. It can write to {n} database{}: {}. Nothing was written.",
                if n == 1 { "" } else { "s" },
                names.join(", ")
            ),
        })
    }

    /// The databases the integration was given, for a step to pick from.
    fn choices(&self, cx: &Ctx, step: &str) -> Result<Vec<Choice>, Stop> {
        if let Some(database) = step.strip_prefix("fields:") {
            // the fields of one database, as a rule's step lists them
            let db = self.database(cx, database)?;
            let named = |c: &Column| Choice {
                value: c.id.clone(),
                label: c.name.clone(),
            };
            return Ok(db.columns.iter().map(named).collect());
        }
        if step != "database" {
            return Err(Stop::failed(format!(
                "there is nothing to choose for {step}"
            )));
        }
        let mut found = Vec::new();
        let mut cursor: Option<String> = None;
        // a hundred a page; five pages is more databases than a list can show
        for _ in 0..5 {
            let mut body = json!({
                "filter": { "property": "object", "value": "data_source" },
                "page_size": 100,
            });
            if let Some(cursor) = &cursor {
                body["start_cursor"] = json!(cursor);
            }
            let request = request(cx, "POST", "/v1/search").json(&body);
            // a search changes nothing, so it is safe to send again
            let response = match cx.http.send(request.clone()) {
                Ok(r) if r.ok() => r,
                Ok(r) if r.status == 429 => self.send(cx, &request)?,
                Ok(r) => return Err(turned_down(&r)),
                Err(e) => return Err(e.into()),
            };
            let page = response.json().unwrap_or_default();
            for source in page["results"].as_array().into_iter().flatten() {
                if let Some(id) = source["id"].as_str() {
                    let name = plain(&source["title"]);
                    found.push(Choice {
                        value: id.to_string(),
                        label: match name.trim() {
                            "" => "Untitled".to_string(),
                            name => name.to_string(),
                        },
                    });
                }
            }
            cursor = page["next_cursor"].as_str().map(str::to_string);
            if page["has_more"] != true || cursor.is_none() {
                break;
            }
        }
        Ok(found)
    }

    /// Read the database, and sort its fields into the ones the rule gives
    /// a value and the ones left for Claude.
    fn form(&self, cx: &Ctx, action: &str, input: &Value) -> Result<Option<Form>, Stop> {
        if action != CREATE_PAGE {
            return Ok(None);
        }
        let db = self.database(cx, input["database"].as_str().unwrap_or_default())?;
        let none = Map::new();
        let pinned = input["fields"].as_object().unwrap_or(&none);
        if let Some((id, how)) = pinned
            .iter()
            .find(|(id, _)| !db.columns.iter().any(|c| c.id == **id))
        {
            let name = how["name"].as_str().unwrap_or(id);
            return Err(Stop::failed(format!(
                "Notion has no {name} field in {} any more. Open the rule and choose what to do \
                 with it",
                db.name
            )));
        }
        let content = input["content"].as_str().unwrap_or_default();
        let from = match input["fill_from"].as_str() {
            Some(from) if !from.trim().is_empty() => from,
            _ => content,
        };
        let mut form = Form {
            from: from.to_string(),
            hint: input["fill_hint"].as_str().unwrap_or_default().to_string(),
            with: input["fill_with"].as_str().unwrap_or_default().to_string(),
            ..Default::default()
        };
        for column in &db.columns {
            let how = pinned.get(&column.id);
            let mut field = Field {
                name: column.name.clone(),
                key: Some(column.key()),
                ..Default::default()
            };
            match how {
                Some(how) if how["empty"] == true => continue,
                Some(how) if how.get("always").is_some() => {
                    field.value = how["always"].clone();
                    field.by = Some("rule".into());
                }
                // left to Claude: the first dozen; the rest stay empty
                _ if form.fill.len() < MAX_FIELDS && !from.trim().is_empty() => {
                    field.by = Some(fill::by(&form.with).into());
                    form.fill.push(Wanted {
                        key: column.key(),
                        name: column.name.clone(),
                        kind: column.wanted(),
                        options: column.options.clone(),
                        needed: how.is_some_and(|how| how["needed"] == true),
                    });
                }
                _ => continue,
            }
            form.fields.push(field);
        }
        form.fields.push(Field {
            name: "Page text".into(),
            key: Some("content".into()),
            value: json!(content),
            by: Some("rule".into()),
            ..Default::default()
        });
        form.fields.push(Field {
            name: "Database".into(),
            key: Some("database".into()),
            value: json!(db.id),
            by: Some("rule".into()),
            ..Default::default()
        });
        Ok(Some(form))
    }

    /// The page's name is the one field a page cannot go without: one a
    /// check emptied stops the step, and one the text did not give falls
    /// back to the step's title or the page's first heading.
    fn finish(
        &self,
        _action: &str,
        input: &Value,
        mut fields: Vec<Field>,
    ) -> Result<Vec<Field>, Stop> {
        // the title is first of the columns
        if let Some(title) = fields.first_mut().filter(|f| f.value.is_null()) {
            let why = title.note.clone().unwrap_or_default();
            if why.starts_with(UNCONFIRMED) {
                return Err(Stop::failed(format!(
                    "{}, the page's name, was left empty: {why}",
                    title.name
                )));
            }
            let content = input["content"].as_str().unwrap_or_default();
            title.value = json!(fallback_title(input, content.trim()));
            title.by = Some("lake".into());
            title.note = None;
        }
        Ok(fields)
    }

    fn call(&self, cx: &Ctx, action: &str, input: &Value) -> Result<Output, Stop> {
        match action {
            CREATE_PAGE => self.create(cx, input),
            other => Err(Stop::failed(format!("Notion has no action {other}"))),
        }
    }

    /// Move the page to Notion's trash, where the person can still get it
    /// back for thirty days.
    fn undo(&self, cx: &Ctx, _action: &str, receipt: &Value) -> Result<(), Stop> {
        let page = receipt["page"]
            .as_str()
            .ok_or_else(|| Stop::failed("Lake did not keep which page this step made"))?;
        let request =
            request(cx, "PATCH", &format!("/v1/pages/{page}")).json(&json!({ "in_trash": true }));
        self.send(cx, &request).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::bare;

    #[test]
    fn a_database_is_named_by_its_id_or_its_address() {
        let id = "2f8a1c0de4b54f6a9d3e7c1b0a5f6e7d";
        assert_eq!(bare(id), id);
        assert_eq!(
            bare(" 2f8a1c0d-e4b5-4f6a-9d3e-7c1b0a5f6e7d "),
            "2f8a1c0d-e4b5-4f6a-9d3e-7c1b0a5f6e7d"
        );
        assert_eq!(
            bare(&format!("https://www.notion.so/me/Deals-{id}?v=1")),
            id
        );
    }
}
