//! Rule files into a `RuleSet`: every word list in one automaton, every
//! regular expression behind one literal search, rules indexed by event.
//! Nothing here looks at a memory; see `eval` and `run` for that.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;
use regex_syntax::hir::literal::{ExtractKind, Extractor};
use regex_syntax::hir::{Hir, HirKind};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use super::fold::fold;
use crate::events;
use crate::labels::Label;

/// What a condition or a `{{ … }}` can read.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Field {
    Text,
    Title,
    Labels,
    Tags,
    Source,
    Duration,
    Language,
    Time,
    /// The person's own note about themselves, `<library>/about-me.md`.
    AboutMe,
    Property(String),
    State(String),
    Library(String),
    Event(String),
}

#[derive(PartialEq)]
enum Kind {
    Words,
    List,
    Number,
    Any,
}

const GROUPS: [&str; 4] = ["properties", "state", "library", "event"];

impl Field {
    fn plain(name: &str) -> Result<Field, String> {
        Ok(match name {
            "text" => Field::Text,
            "title" => Field::Title,
            "labels" => Field::Labels,
            "tags" => Field::Tags,
            "source" => Field::Source,
            "duration" => Field::Duration,
            "language" => Field::Language,
            "time" => Field::Time,
            "about_me" => Field::AboutMe,
            _ => {
                return Err(format!(
                "Lake has no field {name}; there are text, title, labels, tags, source, duration, \
                 language, time, about_me, properties.<name>, state.<name>, library.<name> and event.<name>"
            ))
            }
        })
    }

    fn grouped(group: &str, name: &str) -> Field {
        let name = name.to_string();
        match group {
            "properties" => Field::Property(name),
            "state" => Field::State(name),
            "library" => Field::Library(name),
            _ => Field::Event(name),
        }
    }

    /// `title` or `state.mode`, as written inside `{{ … }}`.
    fn path(path: &str) -> Result<Field, String> {
        match path.split_once('.') {
            Some((group, name)) if GROUPS.contains(&group) && !name.is_empty() => {
                Ok(Field::grouped(group, name))
            }
            _ => Field::plain(path),
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Field::Text | Field::Title | Field::Source | Field::Language | Field::AboutMe => {
                Kind::Words
            }
            Field::Labels | Field::Tags => Kind::List,
            Field::Duration | Field::Time => Kind::Number,
            _ => Kind::Any,
        }
    }
}

impl fmt::Display for Field {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Field::Text => f.write_str("text"),
            Field::Title => f.write_str("title"),
            Field::Labels => f.write_str("labels"),
            Field::Tags => f.write_str("tags"),
            Field::Source => f.write_str("source"),
            Field::Duration => f.write_str("duration"),
            Field::Language => f.write_str("language"),
            Field::Time => f.write_str("time"),
            Field::AboutMe => f.write_str("about_me"),
            Field::Property(n) => write!(f, "properties.{n}"),
            Field::State(n) => write!(f, "state.{n}"),
            Field::Library(n) => write!(f, "library.{n}"),
            Field::Event(n) => write!(f, "event.{n}"),
        }
    }
}

/// A value written in a rule, compared as a number when both sides are one.
#[derive(Debug, Clone)]
pub(crate) struct Lit {
    pub text: String,
    pub num: Option<f64>,
}

pub(crate) enum Op {
    Is(Lit),
    IsNot(Lit),
    In(Vec<Lit>),
    Has(String),
    HasAny(Vec<String>),
    HasAll(Vec<String>),
    AnyOf(Words),
    AllOf(Words),
    NoneOf(Words),
    /// Id of a pattern in the set.
    Matches(u32),
    Gt(f64),
    Lt(f64),
    Between(f64, f64),
    Exists(bool),
}

/// Phrases to listen for: ids in the set's one automaton, written out in
/// the rule or shared through a named list.
#[derive(Default)]
pub(crate) struct Words {
    pub phrases: Vec<u32>,
    pub lists: Vec<u32>,
}

pub(crate) enum Cond {
    All(Vec<Cond>),
    Any(Vec<Cond>),
    Not(Box<Cond>),
    Test {
        field: Field,
        op: Op,
        /// As the person wrote it, for `lake rules explain`.
        text: String,
    },
}

pub(crate) enum Piece {
    Text(String),
    Field(Field),
    /// A named capture of one of the rule's regular expressions.
    Match(String),
    /// What an earlier step made (`into`): all of it, or one field.
    Made(String, Option<String>),
}

pub(crate) struct Template(pub Vec<Piece>);

pub(crate) enum Arg {
    Fixed(serde_json::Value),
    Template(Template),
    /// A table: its texts are templates too.
    Table(Vec<(String, Arg)>),
}

pub(crate) enum Act {
    Emit {
        event: String,
        data: Vec<(String, Arg)>,
    },
    SetState {
        library: bool,
        key: String,
        value: Arg,
    },
    AddTag(Template),
    AddLabel(String),
    SetTitle(Template),
    /// A text added to the memory, under a name of its own.
    AddToMemory {
        title: Option<Template>,
        text: Template,
        /// The service that wrote the text, when it is a step's answer.
        by: Option<String>,
    },
    /// An action a plugin offers, with what the rule hands it.
    Plugin {
        id: String,
        args: Vec<(String, Arg)>,
    },
}

pub(crate) struct Action {
    pub name: String,
    /// `on_error = "continue"`: the actions after this one still run when it fails.
    pub keep_going: bool,
    /// The name its result goes by in the steps after it.
    pub into: Option<String>,
    /// Wait for the person's yes before it sends anything.
    pub ask_first: bool,
    pub act: Act,
}

pub struct Rule {
    pub id: String,
    pub title: String,
    /// The file it was read from.
    pub file: String,
    pub when: Vec<String>,
    pub priority: i64,
    /// Off rules are compiled and checked but never run.
    pub on: bool,
    pub(crate) cond: Cond,
    pub(crate) then: Vec<Action>,
}

impl Rule {
    /// Whether it runs step by step, keeping each step's state and result
    /// (docs/RULES.md, "Steps and results"). A rule that names no result
    /// runs as rules always have.
    pub fn stepped(&self) -> bool {
        self.then.iter().any(|a| a.into.is_some() || a.ask_first)
    }

    /// How many steps it has.
    pub fn steps(&self) -> usize {
        self.then.len()
    }
}

/// The names a `{{ … }}` in one step may use besides Lake's fields.
#[derive(Clone, Copy)]
struct Scope<'a> {
    /// Captures of the rule's regular expressions.
    captures: &'a [String],
    /// Results of the steps above this one.
    made: &'a [String],
    /// The action of each of those steps, in the same order.
    makers: &'a [String],
    /// Results of this step and the ones below: not there yet.
    later: &'a [String],
}

/// Something wrong with a rule file. An error leaves that rule out; the
/// others still run. A warning is only said.
#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub file: String,
    pub rule: Option<String>,
    pub error: bool,
    pub message: String,
}

pub(crate) struct Pattern {
    pub source: String,
    pub names: Vec<String>,
    regex: OnceLock<Option<regex::Regex>>,
}

impl Pattern {
    /// Compiled the first time a text could match it, so thousands of
    /// patterns cost nothing until one of them is in play.
    pub fn regex(&self) -> Option<&regex::Regex> {
        self.regex
            .get_or_init(|| match regex::Regex::new(&self.source) {
                Ok(r) => Some(r),
                Err(e) => {
                    tracing::warn!("rule pattern {}: {e}", self.source);
                    None
                }
            })
            .as_ref()
    }
}

/// Every compiled rule of a library, ready to judge events.
pub struct RuleSet {
    /// In the order they run: priority, highest first, then id.
    pub rules: Vec<Rule>,
    pub problems: Vec<Problem>,
    by_event: HashMap<String, Vec<usize>>,
    pub(crate) phrases: Option<AhoCorasick>,
    pub(crate) phrase_count: usize,
    /// The phrases of each word list a rule names.
    pub(crate) lists: Vec<Vec<u32>>,
    pub(crate) patterns: Vec<Pattern>,
    /// Lower-case literals one of which must be in a text for a pattern to
    /// match it, and the pattern each belongs to.
    pub(crate) literals: Option<AhoCorasick>,
    pub(crate) literal_of: Vec<u32>,
    /// Patterns no literal can announce: these are always tried.
    pub(crate) unannounced: Vec<u32>,
}

impl RuleSet {
    /// The rules that listen to `kind`, in running order.
    pub fn listening(&self, kind: &str) -> impl Iterator<Item = &Rule> {
        self.by_event
            .get(kind)
            .into_iter()
            .flatten()
            .map(|&i| &self.rules[i])
            .filter(|r| r.on)
    }

    pub fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }

    /// Compile every pattern now and say which cannot be: `lake rules check`
    /// is thorough where running is lazy.
    pub fn pattern_problems(&self) -> Vec<Problem> {
        self.patterns
            .iter()
            .filter_map(|p| regex::Regex::new(&p.source).err())
            .map(|e| Problem {
                file: String::new(),
                rule: None,
                error: true,
                message: e.to_string(),
            })
            .collect()
    }

    pub fn errors(&self) -> impl Iterator<Item = &Problem> {
        self.problems.iter().filter(|p| p.error)
    }
}

/// Interns what the whole set shares while rules are compiled.
#[derive(Default)]
struct Shared {
    /// The labels a condition may name.
    labels: Vec<Label>,
    lists: BTreeMap<String, Vec<String>>,
    /// The lists rules name, compiled once however many rules name them.
    list_ids: HashMap<String, u32>,
    used_lists: Vec<Vec<u32>>,
    phrases: Vec<String>,
    phrase_ids: HashMap<String, u32>,
    patterns: Vec<Pattern>,
    pattern_ids: HashMap<String, u32>,
    pattern_literals: Vec<Option<Vec<Vec<u8>>>>,
}

impl Shared {
    fn phrase(&mut self, phrase: &str) -> Result<u32, String> {
        let folded = fold(phrase);
        if folded.len() < 3 {
            return Err(format!("\"{phrase}\" has no word in it"));
        }
        let next = self.phrases.len() as u32;
        Ok(*self.phrase_ids.entry(folded.clone()).or_insert_with(|| {
            self.phrases.push(folded);
            next
        }))
    }

    /// A phrase, `list:<name>`, or several of either.
    fn words(&mut self, v: &Value) -> Result<Words, String> {
        let mut words = Words::default();
        for entry in strings(v)? {
            let Some(name) = entry.strip_prefix("list:") else {
                words.phrases.push(self.phrase(&entry)?);
                continue;
            };
            if let Some(&id) = self.list_ids.get(name) {
                words.lists.push(id);
                continue;
            }
            let list =
                self.lists.get(name).cloned().ok_or_else(|| {
                    format!("there is no word list {name} (rules/lists/{name}.txt)")
                })?;
            let ids = list
                .iter()
                .map(|phrase| self.phrase(phrase).map_err(|e| format!("list {name}: {e}")))
                .collect::<Result<_, _>>()?;
            let id = self.used_lists.len() as u32;
            self.used_lists.push(ids);
            self.list_ids.insert(name.to_string(), id);
            words.lists.push(id);
        }
        Ok(words)
    }

    fn pattern(&mut self, source: &str) -> Result<u32, String> {
        if let Some(&id) = self.pattern_ids.get(source) {
            return Ok(id);
        }
        let hir = regex_syntax::parse(source)
            .map_err(|e| format!("{source} is not a regular expression Lake can run: {e}"))?;
        let mut names = Vec::new();
        capture_names(&hir, &mut names);
        let id = self.patterns.len() as u32;
        self.patterns.push(Pattern {
            source: source.to_string(),
            names,
            regex: OnceLock::new(),
        });
        self.pattern_literals.push(required_literals(&hir));
        self.pattern_ids.insert(source.to_string(), id);
        Ok(id)
    }
}

fn capture_names(hir: &Hir, out: &mut Vec<String>) {
    match hir.kind() {
        HirKind::Capture(c) => {
            out.extend(c.name.as_deref().map(str::to_string));
            capture_names(&c.sub, out);
        }
        HirKind::Repetition(r) => capture_names(&r.sub, out),
        HirKind::Concat(subs) | HirKind::Alternation(subs) => {
            subs.iter().for_each(|h| capture_names(h, out))
        }
        _ => {}
    }
}

/// Literals, lower case, one of which is in every text the pattern matches:
/// what each match must start with or, failing that, end with. `None` when
/// the pattern promises neither.
fn required_literals(hir: &Hir) -> Option<Vec<Vec<u8>>> {
    let mut best: Option<(usize, Vec<Vec<u8>>)> = None;
    for kind in [ExtractKind::Prefix, ExtractKind::Suffix] {
        let seq = Extractor::new().kind(kind).extract(hir);
        let (Some(literals), Some(shortest)) = (seq.literals(), seq.min_literal_len()) else {
            continue;
        };
        if shortest > best.as_ref().map_or(0, |b| b.0) {
            let set: BTreeSet<Vec<u8>> = literals
                .iter()
                .map(|l| l.as_bytes().to_ascii_lowercase())
                .collect();
            best = Some((shortest, set.into_iter().collect()));
        }
    }
    best.map(|b| b.1)
}

fn strings(v: &Value) -> Result<Vec<String>, String> {
    let one = |v: &Value| {
        v.as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("{v} should be text in quotes"))
    };
    match v {
        Value::Array(items) => items.iter().map(one).collect(),
        v => Ok(vec![one(v)?]),
    }
}

fn lit(v: &Value) -> Result<Lit, String> {
    Ok(match v {
        Value::String(s) => Lit {
            text: s.clone(),
            num: None,
        },
        Value::Integer(i) => Lit {
            text: i.to_string(),
            num: Some(*i as f64),
        },
        Value::Float(f) => Lit {
            text: f.to_string(),
            num: Some(*f),
        },
        Value::Boolean(b) => Lit {
            text: b.to_string(),
            num: None,
        },
        v => return Err(format!("{v} is not a value Lake can compare with")),
    })
}

/// A number as `gt`, `lt` and `between` take it: seconds for `duration`
/// (`90`, `"90s"`, `"5m"`, `"1h30m"`), minutes after midnight for `time`
/// (`"07:30"`), the number itself elsewhere.
fn quantity(field: &Field, v: &Value) -> Result<f64, String> {
    let bad = || match field {
        Field::Duration => format!("{v} is not a length of time such as 90, \"5m\" or \"1h30m\""),
        Field::Time => format!("{v} is not a time of day such as \"07:30\""),
        _ => format!("{v} is not a number"),
    };
    match (field, v) {
        (Field::Time, Value::String(s)) => s
            .split_once(':')
            .and_then(|(h, m)| Some((h.parse::<u32>().ok()?, m.parse::<u32>().ok()?)))
            .filter(|&(h, m)| h < 24 && m < 60)
            .map(|(h, m)| f64::from(h * 60 + m))
            .ok_or_else(bad),
        (Field::Time, _) => Err(bad()),
        (Field::Duration, Value::String(s)) => {
            let (mut total, mut digits) = (0.0, String::new());
            for c in s.chars() {
                let unit = match c {
                    '0'..='9' | '.' => {
                        digits.push(c);
                        continue;
                    }
                    'h' => 3600.0,
                    'm' => 60.0,
                    's' => 1.0,
                    _ => return Err(bad()),
                };
                total += digits.parse::<f64>().map_err(|_| bad())? * unit;
                digits.clear();
            }
            if digits.is_empty() && !s.is_empty() {
                Ok(total)
            } else {
                Err(bad())
            }
        }
        (_, Value::Integer(i)) => Ok(*i as f64),
        (_, Value::Float(f)) => Ok(*f),
        _ => Err(bad()),
    }
}

fn label(name: &str, labels: &[Label]) -> Result<String, String> {
    crate::labels::find(labels, name).ok_or_else(|| format!("Lake has no label {name}"))
}

fn op(field: &Field, name: &str, v: &Value, shared: &mut Shared) -> Result<Op, String> {
    let kind = field.kind();
    let fits = match name {
        "is" | "is_not" | "in" => kind != Kind::List,
        "has" | "has_any" | "has_all" => kind == Kind::List,
        "any_of" | "all_of" | "none_of" | "matches" => kind == Kind::Words || kind == Kind::Any,
        "gt" | "lt" | "between" => kind == Kind::Number || kind == Kind::Any,
        "exists" => true,
        _ => {
            return Err(format!(
                "Lake has no operator {name}; there are is, is_not, in, has, has_any, has_all, \
                 any_of, all_of, none_of, matches, gt, lt, between and exists"
            ))
        }
    };
    if !fits {
        return Err(format!("{name} cannot be asked of {field}"));
    }
    let entries = |v: &Value| -> Result<Vec<String>, String> {
        let all = strings(v)?;
        match field {
            Field::Labels => all.iter().map(|l| label(l, &shared.labels)).collect(),
            _ => Ok(all),
        }
    };
    Ok(match name {
        "is" => Op::Is(lit(v)?),
        "is_not" => Op::IsNot(lit(v)?),
        "in" => Op::In(
            v.as_array()
                .ok_or("in takes a list of values")?
                .iter()
                .map(lit)
                .collect::<Result<_, _>>()?,
        ),
        "has" => match entries(v)?.as_slice() {
            [one] => Op::Has(one.clone()),
            _ => return Err("has takes one value; has_any and has_all take several".into()),
        },
        "has_any" => Op::HasAny(entries(v)?),
        "has_all" => Op::HasAll(entries(v)?),
        "any_of" => Op::AnyOf(shared.words(v)?),
        "all_of" => Op::AllOf(shared.words(v)?),
        "none_of" => Op::NoneOf(shared.words(v)?),
        "matches" => Op::Matches(
            shared.pattern(
                v.as_str()
                    .ok_or("matches takes one regular expression in quotes")?,
            )?,
        ),
        "gt" => Op::Gt(quantity(field, v)?),
        "lt" => Op::Lt(quantity(field, v)?),
        "between" => match v.as_array().map(Vec::as_slice) {
            Some([lo, hi]) => Op::Between(quantity(field, lo)?, quantity(field, hi)?),
            _ => return Err("between takes two values, as in [\"09:00\", \"17:00\"]".into()),
        },
        _ => Op::Exists(v.as_bool().ok_or("exists takes true or false")?),
    })
}

fn joined(mut parts: Vec<Cond>) -> Cond {
    if parts.len() == 1 {
        parts.remove(0)
    } else {
        Cond::All(parts)
    }
}

/// `{ any_of = [...] }` and the like for one field. Several operators in one
/// table must all hold.
fn tests(field: Field, ops: &Value, shared: &mut Shared) -> Result<Cond, String> {
    let ops = ops
        .as_table()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("{field} needs an operator, as in {field}.is = \"…\""))?;
    let mut parts = Vec::new();
    for (name, v) in ops {
        parts.push(Cond::Test {
            op: op(&field, name, v, shared)?,
            text: format!("{field} {name} {v}"),
            field: field.clone(),
        });
    }
    Ok(joined(parts))
}

/// A condition table. Several entries side by side must all hold.
fn cond(v: &Value, shared: &mut Shared) -> Result<Cond, String> {
    let table = v.as_table().ok_or_else(|| {
        format!("{v} is not a condition; one looks like {{ text.any_of = [\"…\"] }}")
    })?;
    let mut parts = Vec::new();
    for (key, v) in table {
        parts.push(match key.as_str() {
            "all" | "any" => {
                let items = v
                    .as_array()
                    .ok_or_else(|| format!("{key} takes a list of conditions"))?
                    .iter()
                    .map(|c| cond(c, shared))
                    .collect::<Result<Vec<_>, _>>()?;
                if key == "all" {
                    Cond::All(items)
                } else {
                    Cond::Any(items)
                }
            }
            "not" => Cond::Not(Box::new(cond(v, shared)?)),
            group if GROUPS.contains(&group) => {
                let names = v.as_table().filter(|t| !t.is_empty()).ok_or_else(|| {
                    format!("{group} needs a name, as in {group}.<name>.is = \"…\"")
                })?;
                let mut inner = Vec::new();
                for (name, ops) in names {
                    inner.push(tests(Field::grouped(group, name), ops, shared)?);
                }
                joined(inner)
            }
            plain => tests(Field::plain(plain)?, v, shared)?,
        });
    }
    Ok(joined(parts))
}

/// `Some(answer)` when a condition comes out the same for every memory.
fn always(c: &Cond) -> Option<bool> {
    match c {
        Cond::All(items) => {
            let known: Vec<_> = items.iter().map(always).collect();
            if known.contains(&Some(false)) {
                Some(false)
            } else if known.iter().all(|k| *k == Some(true)) {
                Some(true)
            } else {
                None
            }
        }
        Cond::Any(items) => {
            let known: Vec<_> = items.iter().map(always).collect();
            if known.contains(&Some(true)) {
                Some(true)
            } else if known.iter().all(|k| *k == Some(false)) {
                Some(false)
            } else {
                None
            }
        }
        Cond::Not(inner) => always(inner).map(|b| !b),
        Cond::Test { field, op, .. } => match op {
            Op::In(v) if v.is_empty() => Some(false),
            Op::HasAny(v) if v.is_empty() => Some(false),
            Op::AnyOf(w) if w.phrases.is_empty() && w.lists.is_empty() => Some(false),
            // a time of day may wrap past midnight; nothing else may
            Op::Between(lo, hi) if lo > hi && *field != Field::Time => Some(false),
            _ => None,
        },
    }
}

/// The capture names a rule's actions may use: those of its patterns that
/// are not under a `not`.
fn captures(c: &Cond, patterns: &[Pattern], out: &mut Vec<String>) {
    match c {
        Cond::All(items) | Cond::Any(items) => {
            items.iter().for_each(|i| captures(i, patterns, out))
        }
        Cond::Test {
            op: Op::Matches(id),
            ..
        } => out.extend(patterns[*id as usize].names.iter().cloned()),
        _ => {}
    }
}

fn template(text: &str, names: Scope) -> Result<Template, String> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        let close = rest[open..]
            .find("}}")
            .ok_or_else(|| format!("\"{text}\" opens {{{{ and never closes it"))?;
        if open > 0 {
            pieces.push(Piece::Text(rest[..open].to_string()));
        }
        let path = rest[open + 2..open + close].trim();
        let (first, field) = match path.split_once('.') {
            Some((first, field)) => (first, Some(field.trim())),
            None => (path, None),
        };
        pieces.push(match path.strip_prefix("match.") {
            Some(name) if names.captures.iter().any(|n| n == name) => {
                Piece::Match(name.to_string())
            }
            Some(name) => {
                return Err(format!(
                    "{{{{ match.{name} }}}} needs a (?P<{name}>…) in one of this rule's matches"
                ))
            }
            None if !first.is_empty() && names.made.iter().any(|n| n == first) => {
                Piece::Made(first.to_string(), field.map(str::to_string))
            }
            None if !first.is_empty() && names.later.iter().any(|n| n == first) => {
                return Err(format!(
                    "{{{{ {path} }}}} reads what a later step makes; a step can only use the results of the steps above it"
                ))
            }
            None => Piece::Field(Field::path(path).map_err(|e| {
                if names.made.iter().chain(names.later).all(String::is_empty) {
                    e
                } else {
                    format!("{e}; no earlier step makes {first} either")
                }
            })?),
        });
        rest = &rest[open + close + 2..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest.to_string()));
    }
    Ok(Template(pieces))
}

/// An argument of a connection's action: the texts inside its tables are
/// templates too, so a field's value can name a result.
fn deep(v: &Value, names: Scope) -> Result<Arg, String> {
    match v {
        Value::Table(t) => Ok(Arg::Table(
            t.iter()
                .map(|(k, v)| Ok((k.clone(), deep(v, names)?)))
                .collect::<Result<_, String>>()?,
        )),
        v => arg(v, names),
    }
}

fn arg(v: &Value, names: Scope) -> Result<Arg, String> {
    Ok(match v {
        Value::String(s) => Arg::Template(template(s, names)?),
        v => Arg::Fixed(serde_json::to_value(v).map_err(|e| e.to_string())?),
    })
}

fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        })
}

/// The events a rule can wait for: Lake's own, or one a rule emits.
fn trigger(kind: &str) -> Result<(), String> {
    const LAKE: [&str; 8] = [
        events::DROPLET_CONNECTED,
        events::CLIP_SYNCED,
        events::MEMORY_IMPORTED,
        events::MEMORY_TRANSCRIBED,
        events::MEMORY_READY,
        events::MEMORY_CHANGED,
        events::MEMORY_DELETED,
        events::HOOK_RAN,
    ];
    if LAKE.contains(&kind) {
        return Ok(());
    }
    custom_event(kind)
}

/// A name a rule may emit: lower case with a dot, outside Lake's own families.
fn custom_event(kind: &str) -> Result<(), String> {
    const TAKEN: [&str; 8] = [
        "memory", "droplet", "clip", "hook", "action", "rule", "plugin", "lake",
    ];
    match kind.split_once('.') {
        Some((family, _)) if is_name(kind) && !TAKEN.contains(&family) => Ok(()),
        Some((family, _)) if TAKEN.contains(&family) => Err(format!(
            "{kind} is not an event a rule can use: names that start with {family}. are Lake's (docs/EVENTS.md)"
        )),
        _ => Err(format!(
            "{kind} is not an event name; one looks like shopping.changed"
        )),
    }
}

/// The name a step gives its result: letters, digits and `_`, and not a
/// word `{{ … }}` already means.
fn result_name(table: &Table) -> Result<Option<String>, String> {
    let name = match table.get("into") {
        None => return Ok(None),
        Some(Value::String(s)) => s.clone(),
        Some(v) => return Err(format!("into is a name such as \"report\", not {v}")),
    };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "into = \"{name}\" is not a name: letters, digits and _ only"
        ));
    }
    if name == "match" || GROUPS.contains(&name.as_str()) || Field::plain(&name).is_ok() {
        return Err(format!(
            "into = \"{name}\" would hide Lake's own {{{{ {name} }}}}; pick another name"
        ));
    }
    Ok(Some(name))
}

/// A rule is a straight list of steps. A key that could only mean
/// something else, holding more steps or a condition, is refused by name.
fn straight(table: &Table) -> Result<(), String> {
    const SHAPES: [(&str, &str); 8] = [
        ("if", "branches"),
        ("else", "branches"),
        ("branch", "branches"),
        ("then", "branches"),
        ("for_each", "loops"),
        ("loop", "loops"),
        ("repeat", "loops"),
        ("parallel", "parallel steps"),
    ];
    for (key, shape) in SHAPES {
        let nested = matches!(table.get(key), Some(Value::Table(_) | Value::Array(_)));
        if nested {
            return Err(format!(
                "{key}: a rule is a straight list of steps and has no {shape}; \
                 use another rule, or hand the work on with an event"
            ));
        }
    }
    Ok(())
}

fn action(
    table: &Table,
    names: Scope,
    offered: &Offered,
    labels: &[Label],
) -> Result<Action, String> {
    straight(table)?;
    let mut t = table.clone();
    let into = result_name(&t)?;
    t.remove("into");
    let ask_first = match t.remove("ask_first") {
        None => false,
        Some(Value::Boolean(b)) => b,
        Some(v) => return Err(format!("ask_first is true or false, not {v}")),
    };
    let text = |t: &mut Table, key: &str, of: &str| match t.remove(key) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s),
        _ => Err(format!("{of} needs {key} = \"…\"")),
    };
    let name = text(&mut t, "action", "an action")?;
    let keep_going = match t.remove("on_error") {
        None => false,
        Some(Value::String(s)) if s == "stop" => false,
        Some(Value::String(s)) if s == "continue" => true,
        Some(v) => return Err(format!("on_error is \"stop\" or \"continue\", not {v}")),
    };
    let act = match name.as_str() {
        "emit" => {
            let event = text(&mut t, "event", "emit")?;
            custom_event(&event)?;
            let data = match t.remove("data") {
                None => Vec::new(),
                Some(Value::Table(d)) => d
                    .iter()
                    .map(|(k, v)| Ok((k.clone(), arg(v, names)?)))
                    .collect::<Result<_, String>>()?,
                Some(v) => {
                    return Err(format!(
                        "data is a table such as {{ item = \"…\" }}, not {v}"
                    ))
                }
            };
            Act::Emit { event, data }
        }
        "state.set" => Act::SetState {
            library: match t.remove("scope") {
                None => false,
                Some(Value::String(s)) if s == "memory" => false,
                Some(Value::String(s)) if s == "library" => true,
                Some(v) => return Err(format!("scope is \"memory\" or \"library\", not {v}")),
            },
            key: text(&mut t, "key", "state.set")?,
            value: arg(&t.remove("value").ok_or("state.set needs a value")?, names)?,
        },
        "tag.add" => Act::AddTag(template(&text(&mut t, "tag", "tag.add")?, names)?),
        "label.add" => Act::AddLabel(label(&text(&mut t, "label", "label.add")?, labels)?),
        "title.set" => Act::SetTitle(template(&text(&mut t, "title", "title.set")?, names)?),
        "memory.add" => {
            let text = template(&text(&mut t, "text", "memory.add")?, names)?;
            // the service that wrote what is added, when the text is an answer
            let by = text.0.iter().find_map(|piece| match piece {
                Piece::Made(name, _) => {
                    let n = names.made.iter().position(|made| made == name)?;
                    let id = crate::connections::filler(&names.makers[n])?;
                    Some(crate::connections::fill::by(&id).to_string())
                }
                _ => None,
            });
            Act::AddToMemory {
                by,
                text,
                title: match t.remove("title") {
                    None => None,
                    Some(Value::String(s)) => Some(template(&s, names)?),
                    Some(v) => return Err(format!("title is text such as \"Report\", not {v}")),
                },
            }
        }
        other => match offered.get(other) {
            Some(None) if crate::connections::action(other).is_some() => {
                // the result a connection fills fields from, by its name
                if let Some(Value::String(from)) = t.get("fill_from").cloned() {
                    if !names.made.contains(&from) {
                        return Err(format!(
                            "fill_from = \"{from}\" names a result no earlier step makes"
                        ));
                    }
                    // the service that wrote it fills from it, so the text
                    // goes to no second one
                    let maker = names.made.iter().position(|n| *n == from);
                    let with = maker.and_then(|n| crate::connections::filler(&names.makers[n]));
                    if let (Some(with), false) = (with, t.contains_key("fill_with")) {
                        t.insert("fill_with".into(), Value::String(with));
                    }
                    t.insert(
                        "fill_from".into(),
                        Value::String(format!("{{{{ {from} }}}}")),
                    );
                }
                Act::Plugin {
                    id: name.clone(),
                    args: std::mem::take(&mut t)
                        .iter()
                        .map(|(k, v)| Ok((k.clone(), deep(v, names)?)))
                        .collect::<Result<_, String>>()?,
                }
            }
            Some(None) => Act::Plugin {
                id: name.clone(),
                args: std::mem::take(&mut t)
                    .iter()
                    .map(|(k, v)| Ok((k.clone(), arg(v, names)?)))
                    .collect::<Result<_, String>>()?,
            },
            Some(Some(why)) => return Err(format!("{other} cannot be used: {why}")),
            None => {
                let known: Vec<&str> = crate::plugins::CORE_ACTIONS
                    .into_iter()
                    .chain(offered.keys().map(String::as_str))
                    .collect();
                return Err(format!(
                    "Lake has no action {other}; there are {}",
                    known.join(", ")
                ));
            }
        },
    };
    if let (Some(into), false) = (&into, crate::plugins::makes(&name)) {
        return Err(format!(
            "{name} makes nothing, so there is nothing for into = \"{into}\" to name"
        ));
    }
    if ask_first && crate::plugins::reach(&name) == crate::plugins::Reach::Inside {
        return Err(format!(
            "{name} sends nothing outside Lake, so there is nothing to ask before (ask_first)"
        ));
    }
    match t.keys().next() {
        Some(extra) => Err(format!("{name} does not take {extra}")),
        None => Ok(Action {
            name,
            keep_going,
            into,
            ask_first,
            act,
        }),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleDef {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    when: Option<Vec<String>>,
    #[serde(default)]
    priority: i64,
    #[serde(default, rename = "if")]
    cond: Option<Value>,
    then: Vec<Table>,
}

fn rule(
    def: RuleDef,
    file: &str,
    shared: &mut Shared,
    offered: &Offered,
    labels: &[Label],
) -> Result<Rule, String> {
    if !is_name(&def.id) {
        return Err("an id is lower-case letters, digits, - and _, with dots between parts".into());
    }
    let when = def
        .when
        .unwrap_or_else(|| vec![events::MEMORY_READY.to_string()]);
    if when.is_empty() {
        return Err("when is empty, so nothing could ever start this rule".into());
    }
    when.iter().try_for_each(|kind| trigger(kind))?;
    let cond = match &def.cond {
        Some(v) => cond(v, shared)?,
        None => Cond::All(Vec::new()),
    };
    let mut names = Vec::new();
    captures(&cond, &shared.patterns, &mut names);
    if def.then.is_empty() {
        return Err("then is empty, so this rule would do nothing".into());
    }
    // the name each step gives its result, in order: a step may use the
    // ones above it
    let into: Vec<String> = def
        .then
        .iter()
        .map(|t| match t.get("into") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        })
        .collect();
    let makers: Vec<String> = def
        .then
        .iter()
        .map(|t| match t.get("action") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        })
        .collect();
    let mut then = Vec::new();
    for (n, t) in def.then.iter().enumerate() {
        let scope = Scope {
            captures: &names,
            made: &into[..n],
            makers: &makers[..n],
            later: &into[n..],
        };
        let step =
            action(t, scope, offered, labels).map_err(|e| format!("action {}: {e}", n + 1))?;
        if let Some(name) = step.into.as_ref().filter(|name| into[..n].contains(name)) {
            return Err(format!(
                "action {}: an earlier step already calls its result {name}",
                n + 1
            ));
        }
        then.push(step);
    }
    Ok(Rule {
        title: def.title.unwrap_or_else(|| def.id.clone()),
        id: def.id,
        file: file.to_string(),
        when,
        priority: def.priority,
        on: true,
        cond,
        then,
    })
}

/// The events `rule` causes that are not Lake's own: where chains between
/// rules can close into a ring.
fn emits(rule: &Rule) -> impl Iterator<Item = &str> {
    rule.then.iter().filter_map(|a| match &a.act {
        Act::Emit { event, .. } => Some(event.as_str()),
        _ => None,
    })
}

/// Rules that set each other off through the events they emit, one warning
/// per ring. Each rule still acts once, so a ring ends; it is rarely meant.
fn rings(rules: &[Rule], problems: &mut Vec<Problem>) {
    let mut listeners: HashMap<&str, BTreeSet<usize>> = HashMap::new();
    for (j, rule) in rules.iter().enumerate() {
        for kind in &rule.when {
            listeners.entry(kind).or_default().insert(j);
        }
    }
    let next = |i: usize| -> Vec<usize> {
        let woken: BTreeSet<usize> = emits(&rules[i])
            .filter_map(|event| listeners.get(event))
            .flatten()
            .copied()
            .collect();
        woken.into_iter().collect()
    };
    // 0 unseen, 1 on the path, 2 finished
    fn walk(
        i: usize,
        next: &dyn Fn(usize) -> Vec<usize>,
        state: &mut [u8],
        path: &mut Vec<usize>,
        found: &mut Vec<Vec<usize>>,
    ) {
        state[i] = 1;
        path.push(i);
        for j in next(i) {
            if state[j] == 1 {
                let from = path.iter().position(|&p| p == j).unwrap_or(0);
                found.push(path[from..].to_vec());
            } else if state[j] == 0 {
                walk(j, next, state, path, found);
            }
        }
        path.pop();
        state[i] = 2;
    }
    let (mut state, mut found) = (vec![0u8; rules.len()], Vec::new());
    for i in 0..rules.len() {
        if state[i] == 0 {
            walk(i, &next, &mut state, &mut Vec::new(), &mut found);
        }
    }
    for ring in found {
        let ids: Vec<&str> = ring.iter().map(|&i| rules[i].id.as_str()).collect();
        problems.push(Problem {
            file: rules[ring[0]].file.clone(),
            rule: Some(rules[ring[0]].id.clone()),
            error: false,
            message: format!(
                "{} → {} set each other off; each acts once and the chain ends there",
                ids.join(" → "),
                ids[0]
            ),
        });
    }
}

/// The actions plugins offer (`plugins::offered`).
pub type Offered = BTreeMap<String, Option<String>>;

/// Compile rule files (name and text), with the word lists they may name,
/// the ids of the rules that are switched off, and what plugins offer.
pub fn compile(
    files: &[(String, String)],
    lists: BTreeMap<String, Vec<String>>,
    off: &[String],
    offered: &Offered,
    labels: &[Label],
) -> RuleSet {
    let mut shared = Shared {
        lists,
        labels: labels.to_vec(),
        ..Default::default()
    };
    let (mut rules, mut problems): (Vec<Rule>, Vec<Problem>) = (Vec::new(), Vec::new());
    let mut ids = std::collections::HashSet::new();
    for (file, text) in files {
        let mut problem = |rule: Option<&str>, error: bool, message: String| {
            problems.push(Problem {
                file: file.clone(),
                rule: rule.map(str::to_string),
                error,
                message,
            })
        };
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct File {
            #[serde(default)]
            rule: Vec<Table>,
        }
        let parsed: File = match toml::from_str(text) {
            Ok(f) => f,
            Err(e) => {
                problem(None, true, e.to_string().trim().to_string());
                continue;
            }
        };
        for table in parsed.rule {
            let id = table.get("id").and_then(Value::as_str).map(str::to_string);
            let compiled = Value::Table(table)
                .try_into::<RuleDef>()
                .map_err(|e| e.to_string().trim().to_string())
                .and_then(|def| rule(def, file, &mut shared, offered, labels));
            match compiled {
                Err(e) => problem(id.as_deref(), true, e),
                Ok(r) if !ids.insert(r.id.clone()) => {
                    problem(Some(&r.id), true, "another rule already has this id".into())
                }
                Ok(mut r) => {
                    if always(&r.cond) == Some(false) {
                        problem(Some(&r.id), false, "its condition can never hold".into());
                    }
                    r.on = !off.contains(&r.id);
                    rules.push(r);
                }
            }
        }
    }
    rules.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
    rings(&rules, &mut problems);

    let mut by_event: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, r) in rules.iter().enumerate() {
        for kind in &r.when {
            let listeners = by_event.entry(kind.clone()).or_default();
            if listeners.last() != Some(&i) {
                listeners.push(i);
            }
        }
    }
    let (mut literals, mut literal_of, mut unannounced) = (Vec::new(), Vec::new(), Vec::new());
    for (id, found) in shared.pattern_literals.into_iter().enumerate() {
        match found {
            Some(set) => {
                for literal in set {
                    literals.push(literal);
                    literal_of.push(id as u32);
                }
            }
            None => unannounced.push(id as u32),
        }
    }
    let mut automaton = |patterns: &[Vec<u8>]| match AhoCorasick::new(patterns) {
        Ok(built) => (!patterns.is_empty()).then_some(built),
        Err(e) => {
            problems.push(Problem {
                file: String::new(),
                rule: None,
                error: true,
                message: format!("the word lists and patterns could not be compiled together: {e}"),
            });
            None
        }
    };
    let phrase_bytes: Vec<Vec<u8>> = shared
        .phrases
        .iter()
        .map(|p| p.clone().into_bytes())
        .collect();
    let (phrases, literals) = (automaton(&phrase_bytes), automaton(&literals));
    RuleSet {
        rules,
        problems,
        by_event,
        phrases,
        phrase_count: phrase_bytes.len(),
        lists: shared.used_lists,
        patterns: shared.patterns,
        literals,
        literal_of,
        unannounced,
    }
}
