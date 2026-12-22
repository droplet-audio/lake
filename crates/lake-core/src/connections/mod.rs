//! Connections: how Lake reaches one outside service with a key the person
//! gave it (docs/CONNECTIONS.md). Each is compiled into Lake behind the
//! `Connection` trait and says in fixed data which hosts it may reach and
//! what it sends. Lake makes every call: through `call`, which checks that
//! the connection is set up and under its daily cap, lets only declared
//! hosts through (`http::Guard`), and writes `connector.called` to the log.
pub mod anthropic;
pub(crate) mod asker;
pub mod fill;
pub mod http;
pub mod keys;
pub mod notion;
pub mod openai;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use serde::Serialize;
use serde_json::{json, Value};

use crate::index::Index;
use crate::library::Library;
use crate::plugins::Reach;
use crate::rules::made::{Field, Made};
pub use http::{Guard, Http, HttpError, Request, Response};

/// What a connection is allowed to do, as fixed data. The table in
/// docs/NETWORK.md, the first setup screen and `lake connect` all show
/// this and nothing else.
#[derive(Debug, Clone, Serialize)]
pub struct Declaration {
    pub id: String,
    pub name: String,
    /// One sentence: what setting it up lets rules do.
    pub about: String,
    /// The only hosts it may reach. Empty for a connection whose hosts the
    /// person types per step (`hosts_for`).
    pub hosts: Vec<String>,
    pub sends: String,
    pub never: String,
    pub costs: String,
    /// What the service does with what it gets, as far as Lake can say.
    pub keeps: String,
    /// Daily caps by name: the default, and what it counts in words.
    pub caps: Vec<Cap>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cap {
    pub name: String,
    pub label: String,
    pub default: u32,
}

/// One screen of setting a connection up. Two kinds only.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SetupStep {
    /// Paste a key. `page` is the service's own page where one is made.
    Key {
        label: String,
        help: String,
        page: String,
    },
    /// Choose from a list the connection fetches (`Connection::choices`).
    Choose {
        id: String,
        label: String,
        help: String,
        default: String,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// What a result is, for an action that makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Makes {
    Document,
    Fields,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionInfo {
    /// `<connection>.<verb>`, as a rule writes it.
    pub id: String,
    pub title: String,
    /// Whether a rule may ask the person first, and how the card starts:
    /// `Inside` never asks, `Own` stays in the person's own space, `Others`
    /// can reach other people.
    #[serde(serialize_with = "reach_name")]
    pub reach: Reach,
    pub makes: Option<Makes>,
    /// It can take minutes: the app runs it off the pipeline.
    pub slow: bool,
    /// Doing it twice changes nothing outside (it only reads or asks), so a
    /// call lost when Lake quit is simply made again.
    pub again: bool,
}

fn reach_name<S: serde::Serializer>(reach: &Reach, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(reach.name().unwrap_or("inside"))
}

/// What a connection works with for one call.
pub struct Ctx<'a> {
    pub http: &'a dyn Http,
    /// The key from the keychain. `None` only while the person is setting up.
    pub key: Option<&'a str>,
    /// What the person chose in setup (`[connections.<id>]` in `lake.toml`).
    pub settings: &'a BTreeMap<String, String>,
}

/// What a call came to.
#[derive(Debug, Default)]
pub struct Output {
    /// What it did, in a few words.
    pub note: String,
    pub made: Option<Made>,
    /// What `undo` needs to take it back, if the service allows that.
    pub receipt: Option<Value>,
    /// Set when what came back is kept but the step still fails, such as
    /// an answer cut off before its end.
    pub fail: Option<String>,
}

/// Why a call stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub kind: StopKind,
    /// For the person, in plain words. Never holds a key.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    /// The connection is off, has no key, or the service turned the key down.
    Setup,
    /// Today's cap is used up.
    Cap,
    /// Anything else.
    Failed,
}

impl Stop {
    pub fn failed(message: impl Into<String>) -> Stop {
        Stop {
            kind: StopKind::Failed,
            message: message.into(),
        }
    }

    pub fn setup(message: impl Into<String>) -> Stop {
        Stop {
            kind: StopKind::Setup,
            message: message.into(),
        }
    }

    /// The name the card in Needs you goes by (`memory::Ask::kind`).
    pub fn ask(&self) -> &'static str {
        match self.kind {
            StopKind::Setup => "setup",
            StopKind::Cap => "cap",
            StopKind::Failed => "failed",
        }
    }
}

impl From<HttpError> for Stop {
    fn from(e: HttpError) -> Stop {
        Stop::failed(e.to_string())
    }
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub trait Connection: Send + Sync {
    fn declaration(&self) -> Declaration;
    fn setup(&self) -> Vec<SetupStep>;
    fn actions(&self) -> Vec<ActionInfo>;
    /// Actions Lake itself uses and rules are not offered.
    fn inner(&self) -> Vec<ActionInfo> {
        Vec::new()
    }
    /// Check the key without spending anything or sending any of the
    /// person's text. Says what was checked.
    fn test(&self, cx: &Ctx) -> Result<String, Stop>;
    /// The list a `Choose` step offers.
    fn choices(&self, _cx: &Ctx, step: &str) -> Result<Vec<Choice>, Stop> {
        Err(Stop::failed(format!(
            "there is nothing to choose for {step}"
        )))
    }
    /// The hosts one call may reach. A connection whose hosts are fixed
    /// keeps this; one that sends where the person said names that host.
    fn hosts_for(&self, _action: &str, _input: &Value) -> Vec<String> {
        self.declaration().hosts
    }
    /// The cap one call counts under.
    fn meter(&self, _action: &str, _input: &Value) -> String {
        "calls".into()
    }
    /// The exact values an action that reaches outside would send, for the
    /// person to see first. Left as it is, that is what the rule wrote.
    fn propose(&self, _cx: &Ctx, _action: &str, input: &Value) -> Result<Vec<Field>, Stop> {
        Ok(fields_of(input))
    }
    /// For an action that takes fields: the ones it has and the ones left
    /// for Claude, read from the service as it is now. Lake fills those
    /// (`fill::fill`) and hands all of them to `finish`.
    fn form(&self, _cx: &Ctx, _action: &str, _input: &Value) -> Result<Option<fill::Form>, Stop> {
        Ok(None)
    }
    /// The last word on a filled form before the person sees it.
    fn finish(
        &self,
        _action: &str,
        _input: &Value,
        fields: Vec<Field>,
    ) -> Result<Vec<Field>, Stop> {
        Ok(fields)
    }
    fn call(&self, cx: &Ctx, action: &str, input: &Value) -> Result<Output, Stop>;
    fn undo(&self, _cx: &Ctx, _action: &str, _receipt: &Value) -> Result<(), Stop> {
        Err(Stop::failed("this cannot be taken back from Lake"))
    }
}

/// An object as fields, each marked as written in the rule.
pub fn fields_of(input: &Value) -> Vec<Field> {
    input
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| Field {
            name: name.clone(),
            value: value.clone(),
            by: Some("rule".into()),
            ..Default::default()
        })
        .collect()
}

/// What a step would send, as far as can be said without asking the
/// service: the rule's own values, a row for each field it fixes, and a
/// line for the ones Claude fills when the rule really runs.
pub fn on_paper(input: &Value) -> Vec<Field> {
    let mut fields = Vec::new();
    for field in fields_of(input) {
        match (field.name.as_str(), &field.value) {
            // the text the fields are filled from is shown as the content
            ("fill_from" | "fill_with", _) => {}
            ("fields", Value::Object(named)) => {
                for (id, how) in named {
                    fields.push(Field {
                        name: how["name"].as_str().unwrap_or(id).to_string(),
                        key: Some(format!("field:{id}")),
                        value: how.get("always").cloned().unwrap_or(Value::Null),
                        by: Some("rule".into()),
                        note: (how["empty"] == true).then(|| "the rule leaves it empty".into()),
                        ..Default::default()
                    });
                }
            }
            _ => fields.push(field),
        }
    }
    if input.get("fill_from").is_some() || input.get("fields").is_some() {
        fields.push(Field {
            name: "Other fields".into(),
            by: Some(fill::by(input["fill_with"].as_str().unwrap_or_default()).into()),
            value: json!("filled when the rule really runs"),
            ..Default::default()
        });
    }
    fields
}

/// The connection that fills fields from what `action` wrote, when it has
/// one of its own: a result is read again only by the service that wrote it.
pub fn filler(action: &str) -> Option<String> {
    let (id, _) = action.split_once('.')?;
    let fills = format!("{id}.fill");
    let c = find(id)?;
    c.inner()
        .iter()
        .any(|a| a.id == fills)
        .then(|| id.to_string())
}

type Registry = Mutex<Vec<Arc<dyn Connection>>>;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(built_in()))
}

/// The connections compiled into Lake.
fn built_in() -> Vec<Arc<dyn Connection>> {
    vec![
        Arc::new(anthropic::Anthropic::default()),
        Arc::new(openai::OpenAi::default()),
        Arc::new(notion::Notion::default()),
    ]
}

/// Every connection Lake has.
pub fn all() -> Vec<Arc<dyn Connection>> {
    registry().lock().unwrap().clone()
}

/// Add a connection for this process. Tests use it for a stand-in; one
/// with the same id is replaced.
#[doc(hidden)]
pub fn register(connection: Arc<dyn Connection>) {
    let id = connection.declaration().id;
    let mut all = registry().lock().unwrap();
    all.retain(|c| c.declaration().id != id);
    all.push(connection);
}

pub fn find(id: &str) -> Option<Arc<dyn Connection>> {
    all().into_iter().find(|c| c.declaration().id == id)
}

/// The connection that offers an action, with what it says about it.
pub fn action(action: &str) -> Option<(Arc<dyn Connection>, ActionInfo)> {
    all().into_iter().find_map(|c| {
        let info = c.actions().into_iter().find(|a| a.id == action)?;
        Some((c, info))
    })
}

type Transport = Box<dyn Http + Send + Sync>;
static TRANSPORT: OnceLock<Mutex<Arc<Transport>>> = OnceLock::new();

fn transport_slot() -> &'static Mutex<Arc<Transport>> {
    TRANSPORT.get_or_init(|| Mutex::new(Arc::new(Box::new(http::NoNetwork))))
}

/// What carries requests for this process. Until one is set, nothing does.
pub fn set_transport(transport: Transport) {
    *transport_slot().lock().unwrap() = Arc::new(transport);
}

fn transport() -> Arc<Transport> {
    transport_slot().lock().unwrap().clone()
}

/// A connection as the person set it up, in `lake.toml` under
/// `[connections.<id>]`. The key is never here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Setup {
    pub on: bool,
    /// Daily caps the person changed, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub caps: BTreeMap<String, u32>,
    /// What they chose in setup, by the step's id.
    #[serde(flatten)]
    pub settings: BTreeMap<String, String>,
}

/// A connection as a screen or `lake connect` shows it.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    #[serde(flatten)]
    pub declaration: Declaration,
    pub on: bool,
    /// A key is in the keychain. `None` when the keychain could not be asked.
    pub has_key: Option<bool>,
    pub settings: BTreeMap<String, String>,
    pub setup: Vec<SetupStep>,
    pub actions: Vec<ActionInfo>,
    /// Each cap as it stands: the limit, and how much of today is used.
    pub used: Vec<Used>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Used {
    pub name: String,
    pub label: String,
    pub cap: u32,
    pub today: usize,
}

/// The start of today on this computer's clock, as the log writes times.
fn today_began() -> String {
    let now = jiff::Zoned::now();
    now.start_of_day()
        .map(|z| z.timestamp())
        .unwrap_or_else(|_| now.timestamp())
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn known(id: &str) -> Result<Arc<dyn Connection>> {
    find(id).ok_or_else(|| {
        let ids: Vec<String> = all().iter().map(|c| c.declaration().id).collect();
        match ids.is_empty() {
            true => anyhow::anyhow!("Lake has no connection {id}; this build has none"),
            false => anyhow::anyhow!("Lake has no connection {id}; there are {}", ids.join(", ")),
        }
    })
}

/// Every connection with how it is set up. `index` is for today's use.
pub fn list(lib: &Library, index: Option<&Index>) -> Result<Vec<Status>> {
    let cfg = lib.config()?;
    let since = today_began();
    let mut out = Vec::new();
    for c in all() {
        let declaration = c.declaration();
        let setup = cfg
            .connections
            .get(&declaration.id)
            .cloned()
            .unwrap_or_default();
        let has_key = match setup.on {
            // the keychain is only asked about a connection someone turned on,
            // so a library with none never opens it
            true => keys::store()
                .get(&keys::account(lib, &declaration.id))
                .ok()
                .map(|k| k.is_some()),
            false => Some(false),
        };
        let used = declaration
            .caps
            .iter()
            .map(|cap| Used {
                name: cap.name.clone(),
                label: cap.label.clone(),
                cap: setup.caps.get(&cap.name).copied().unwrap_or(cap.default),
                today: index
                    .and_then(|i| i.connector_calls(&declaration.id, &cap.name, &since).ok())
                    .unwrap_or(0),
            })
            .collect();
        out.push(Status {
            on: setup.on,
            has_key,
            settings: setup.settings,
            setup: c.setup(),
            actions: c.actions(),
            used,
            declaration,
        });
    }
    Ok(out)
}

fn save_setup(lib: &Library, id: &str, change: impl FnOnce(&mut Setup)) -> Result<()> {
    let mut cfg = lib.config()?;
    let mut setup = cfg.connections.get(id).cloned().unwrap_or_default();
    change(&mut setup);
    if setup == Setup::default() {
        cfg.connections.remove(id);
    } else {
        cfg.connections.insert(id.to_string(), setup);
    }
    cfg.save(&lib.config_path())
}

/// Try a key the person pasted, or the one in the keychain when `key` is
/// `None`, without keeping anything. Says what was checked.
pub fn test(lib: &Library, id: &str, key: Option<&str>) -> Result<String> {
    let c = known(id)?;
    let kept;
    let key = match key {
        Some(key) => key.trim(),
        None => {
            kept = keys::store().get(&keys::account(lib, id))?;
            kept.as_deref().ok_or_else(|| {
                anyhow::anyhow!("{id} has no key yet; `lake connect {id}` sets it up")
            })?
        }
    };
    anyhow::ensure!(!key.is_empty(), "the key is empty");
    let setup = lib
        .config()?
        .connections
        .get(id)
        .cloned()
        .unwrap_or_default();
    let (http, hosts) = (transport(), c.declaration().hosts);
    let guard = Guard::new(http.as_ref().as_ref(), &hosts);
    let cx = Ctx {
        http: &guard,
        key: Some(key),
        settings: &setup.settings,
    };
    c.test(&cx)
        .map_err(|stop| anyhow::anyhow!("{}", stop.message))
}

/// The list a `Choose` step of setup offers, fetched with the pasted key or
/// the kept one.
pub fn choices(lib: &Library, id: &str, step: &str, key: Option<&str>) -> Result<Vec<Choice>> {
    let c = known(id)?;
    let kept = match key {
        Some(key) => Some(key.trim().to_string()),
        None => keys::store().get(&keys::account(lib, id))?,
    };
    let setup = lib
        .config()?
        .connections
        .get(id)
        .cloned()
        .unwrap_or_default();
    let (http, hosts) = (transport(), c.declaration().hosts);
    let guard = Guard::new(http.as_ref().as_ref(), &hosts);
    let cx = Ctx {
        http: &guard,
        key: kept.as_deref(),
        settings: &setup.settings,
    };
    c.choices(&cx, step)
        .map_err(|stop| anyhow::anyhow!("{}", stop.message))
}

/// Finish setup: test the key, and only if it works put it in the keychain,
/// keep what was chosen and turn the connection on. Without a key, the one
/// already kept is tested and the choices are changed.
pub fn connect(
    lib: &Library,
    id: &str,
    key: Option<&str>,
    settings: &BTreeMap<String, String>,
) -> Result<String> {
    let c = known(id)?;
    for name in settings.keys() {
        let chosen = c
            .setup()
            .iter()
            .any(|s| matches!(s, SetupStep::Choose { id, .. } if id == name));
        anyhow::ensure!(chosen, "{id} has nothing called {name} to choose");
    }
    let note = test(lib, id, key)?;
    if let Some(key) = key {
        keys::store().set(&keys::account(lib, id), key.trim())?;
    }
    save_setup(lib, id, |setup| {
        setup.on = true;
        for step in c.setup() {
            if let SetupStep::Choose { id, default, .. } = step {
                let value = settings.get(&id).cloned();
                let value = value
                    .or_else(|| setup.settings.get(&id).cloned())
                    .unwrap_or(default);
                setup.settings.insert(id, value);
            }
        }
    })?;
    Ok(note)
}

/// Change a daily cap.
pub fn set_cap(lib: &Library, id: &str, name: &str, cap: u32) -> Result<()> {
    let c = known(id)?;
    let caps = c.declaration().caps;
    let Some(known) = caps.iter().find(|c| c.name == name) else {
        let names: Vec<&str> = caps.iter().map(|c| c.name.as_str()).collect();
        anyhow::bail!("{id} has no cap {name}; it has {}", names.join(", "));
    };
    save_setup(lib, id, |setup| {
        if cap == known.default {
            setup.caps.remove(name);
        } else {
            setup.caps.insert(name.to_string(), cap);
        }
    })
}

/// Turn a connection off. Its key stays in the keychain; rules that use it
/// stop at that step and say so.
pub fn off(lib: &Library, id: &str) -> Result<()> {
    known(id)?;
    save_setup(lib, id, |setup| setup.on = false)
}

/// Turn a connection off and delete its key and everything chosen for it.
pub fn forget(lib: &Library, id: &str) -> Result<()> {
    known(id)?;
    keys::store().delete(&keys::account(lib, id))?;
    save_setup(lib, id, |setup| *setup = Setup::default())
}

/// Who a call is for, for the log.
#[derive(Debug, Clone, Copy, Default)]
pub struct For<'a> {
    pub rule: Option<&'a str>,
    pub memory: Option<&'a str>,
    /// The plugin that asked, through `lake connect call`.
    pub plugin: Option<&'a str>,
}

/// What a call is: the real thing, or only working out what would be sent.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Form,
    Propose,
    Call,
    Undo,
}

enum Answer {
    Form(Option<fill::Form>),
    Fields(Vec<Field>),
    Output(Output),
    Undone,
}

fn run(
    lib: &Library,
    index: Option<&Index>,
    who: For,
    action_id: &str,
    input: &Value,
    phase: Phase,
) -> Result<Answer, Stop> {
    let inner = || {
        all().into_iter().find_map(|c| {
            let info = c.inner().into_iter().find(|a| a.id == action_id)?;
            Some((c, info))
        })
    };
    let (c, info) = action(action_id)
        .or_else(inner)
        .ok_or_else(|| Stop::failed(format!("Lake has no action {action_id}")))?;
    let declaration = c.declaration();
    let (id, name) = (declaration.id.clone(), declaration.name.clone());
    let cfg = lib.config().map_err(|e| Stop::failed(format!("{e:#}")))?;
    let setup = cfg.connections.get(&id).cloned().unwrap_or_default();
    if !setup.on {
        return Err(Stop::setup(format!("{name} is not set up yet")));
    }
    let key = keys::store()
        .get(&keys::account(lib, &id))
        .map_err(|e| Stop::setup(format!("{e:#}")))?
        .ok_or_else(|| Stop::setup(format!("{name} has no key in the keychain any more")))?;
    let meter = c.meter(action_id, input);
    if let (Phase::Call, Some(cap), Some(index)) = (
        phase,
        declaration.caps.iter().find(|cap| cap.name == meter),
        index,
    ) {
        let limit = setup.caps.get(&meter).copied().unwrap_or(cap.default);
        let today = index
            .connector_calls(&id, &meter, &today_began())
            .unwrap_or(0);
        if today >= limit as usize {
            return Err(Stop {
                kind: StopKind::Cap,
                message: format!(
                    "{name} reached today's limit of {limit} {}. Raise it in the connection's setup, or retry tomorrow",
                    cap.label
                ),
            });
        }
    }
    let http = transport();
    let hosts = c.hosts_for(action_id, input);
    let guard = Guard::new(http.as_ref().as_ref(), &hosts);
    let cx = Ctx {
        http: &guard,
        key: Some(&key),
        settings: &setup.settings,
    };
    let answer = match phase {
        Phase::Form => c.form(&cx, action_id, input).map(Answer::Form),
        Phase::Propose => c.propose(&cx, action_id, input).map(Answer::Fields),
        Phase::Call => c.call(&cx, action_id, input).map(Answer::Output),
        Phase::Undo => c.undo(&cx, action_id, input).map(|()| Answer::Undone),
    };
    // one line in the log per call that reached for the network: where to
    // and how much, never what
    let sent = guard.sent();
    if let (Some(index), Some(last)) = (index, sent.last()) {
        let result = match &answer {
            Err(stop) if last.result == "200" => stop.ask().to_string(),
            _ => last.result.clone(),
        };
        let data = json!({
            "connection": id,
            "action": info.id,
            "rule": who.rule,
            "plugin": who.plugin,
            "host": last.host,
            "requests": sent.len(),
            "bytes_out": sent.iter().map(|s| s.bytes_out).sum::<usize>(),
            "result": result,
            "meter": meter,
            "counts": phase == Phase::Call,
        });
        let by = match (who.rule, who.plugin) {
            (Some(rule), _) => format!("rule:{rule}"),
            (None, Some(plugin)) => format!("plugin:{plugin}"),
            (None, None) => crate::events::BY_USER.to_string(),
        };
        if let Err(e) = index.emit(crate::events::CONNECTOR_CALLED, who.memory, &by, data) {
            tracing::warn!("connections: {e:#}");
        }
    }
    answer.map_err(|mut stop| {
        // a key the service turns down is a matter for setup, whoever noticed
        if sent.last().is_some_and(|s| s.result == "401") {
            stop.kind = StopKind::Setup;
        }
        stop
    })
}

/// Do an action of a connection. Refused when the connection is off, has no
/// key or is over today's cap, and for any host it did not declare.
pub fn call(
    lib: &Library,
    index: Option<&Index>,
    who: For,
    action: &str,
    input: &Value,
) -> Result<Output, Stop> {
    match run(lib, index, who, action, input, Phase::Call)? {
        Answer::Output(output) => Ok(output),
        _ => unreachable!("a call answers with an output"),
    }
}

/// The exact values an action would send, without sending them.
pub fn propose(
    lib: &Library,
    index: Option<&Index>,
    who: For,
    action: &str,
    input: &Value,
) -> Result<Vec<Field>, Stop> {
    let form = match run(lib, index, who, action, input, Phase::Form)? {
        Answer::Form(form) => form,
        _ => unreachable!("a form answers with a form"),
    };
    let Some(mut form) = form else {
        return match run(lib, index, who, action, input, Phase::Propose)? {
            Answer::Fields(fields) => Ok(fields),
            _ => unreachable!("a proposal answers with fields"),
        };
    };
    // the fields left to Claude: one short call, checked here
    for filled in fill::fill(lib, index, who, &form)? {
        if let Some(field) = form.fields.iter_mut().find(|f| f.key == filled.key) {
            *field = filled;
        }
    }
    let (c, _) = self::action(action).expect("it answered just now");
    c.finish(action, input, form.fields)
}

/// Take back what a call did, with the receipt it left.
pub fn undo(
    lib: &Library,
    index: Option<&Index>,
    who: For,
    action: &str,
    receipt: &Value,
) -> Result<(), Stop> {
    run(lib, index, who, action, receipt, Phase::Undo).map(|_| ())
}

/// A connection's row in docs/NETWORK.md, "Connections the person sets
/// up", from its declaration. A test holds the file to this.
pub fn network_row(d: &Declaration) -> String {
    let hosts = match d.hosts.is_empty() {
        true => "the address the person typed for that step".to_string(),
        false => {
            let hosts: Vec<String> = d.hosts.iter().map(|h| format!("`{h}`")).collect();
            hosts.join(", ")
        }
    };
    format!(
        "| {} (`{}`) | {hosts} | {} | {} | yes: off until the person sets it up with their own key; `lake connect off {}` turns it off |\n",
        d.name, d.id, d.sends, d.never, d.id
    )
}

#[cfg(test)]
mod tests {
    /// docs/NETWORK.md lists every connection compiled into Lake, in the
    /// words of its declaration.
    #[test]
    fn the_network_document_has_a_row_for_every_connection() {
        // a Windows checkout may hold the file with its own line ends
        let doc = include_str!("../../../../docs/NETWORK.md").replace("\r\n", "\n");
        let table: String = super::built_in()
            .iter()
            .map(|c| super::network_row(&c.declaration()))
            .collect();
        let head =
            "| Connection | Hosts | What is sent | Never sent | Opt-in? |\n|---|---|---|---|---|\n";
        assert!(
            doc.contains(&format!("{head}{table}\n")),
            "docs/NETWORK.md, \"Connections the person sets up\", should hold exactly:\n{head}{table}"
        );
    }
}
