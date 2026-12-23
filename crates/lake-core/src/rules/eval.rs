//! Judging: does a rule's condition hold for these facts? A text is scanned
//! once for every phrase and pattern of the whole set, however many rules ask.
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use serde_json::{Map, Value};

use super::compile::{Arg, Cond, Field, Lit, Op, Piece, Rule, RuleSet, Template, Words};
use super::fold::fold;
use crate::events::Event;
use crate::memory::Memory;

/// What rules can see when an event is judged.
pub(crate) struct Facts<'a> {
    pub event: &'a Event,
    pub memory: Option<&'a Memory>,
    /// The memory's transcript as one text.
    pub text: &'a str,
    pub library: &'a Map<String, Value>,
    pub zone: &'a jiff::tz::TimeZone,
    /// What the earlier steps of the rule being run made, by name.
    pub made: &'a BTreeMap<String, super::made::Made>,
    /// The text of `<library>/about-me.md`, empty when there is none.
    pub about_me: &'a str,
}

pub(crate) enum Val<'a> {
    Missing,
    Text(Cow<'a, str>),
    Num(f64),
    List(Cow<'a, [String]>),
}

fn of_json(v: Option<&Value>) -> Val<'_> {
    match v {
        None | Some(Value::Null) => Val::Missing,
        Some(Value::String(s)) => Val::Text(Cow::Borrowed(s)),
        Some(Value::Number(n)) => n.as_f64().map_or(Val::Missing, Val::Num),
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => Val::List(Cow::Owned(
            items
                .iter()
                .filter_map(|i| i.as_str().map(str::to_string))
                .collect(),
        )),
        Some(other) => Val::Text(Cow::Owned(other.to_string())),
    }
}

/// A whole number without ".0", so 3 reads as "3" wherever it is shown.
fn number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

impl Val<'_> {
    fn text(&self) -> Option<Cow<'_, str>> {
        match self {
            Val::Missing => None,
            Val::Text(s) => Some(Cow::Borrowed(s)),
            Val::Num(n) => Some(Cow::Owned(number(*n))),
            Val::List(items) => Some(Cow::Owned(items.join(", "))),
        }
    }

    fn num(&self) -> Option<f64> {
        match self {
            Val::Num(n) => Some(*n),
            Val::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    fn is(&self, lit: &Lit) -> bool {
        match (self, lit.num) {
            (Val::Missing | Val::List(_), _) => false,
            (Val::Num(n), Some(m)) => *n == m,
            _ => self.text().is_some_and(|t| t == lit.text.as_str()),
        }
    }
}

impl<'a> Facts<'a> {
    pub fn get(&self, field: &Field) -> Val<'a> {
        let text = |s: &'a str| Val::Text(Cow::Borrowed(s));
        if let Field::Library(key) = field {
            return of_json(self.library.get(key));
        }
        if let Field::Event(key) = field {
            return match key.as_str() {
                "kind" => text(&self.event.kind),
                "by" => text(&self.event.by),
                key => of_json(self.event.data.get(key)),
            };
        }
        if let Field::AboutMe = field {
            return text(self.about_me);
        }
        let Some(m) = self.memory else {
            return Val::Missing;
        };
        match field {
            Field::Text => text(self.text),
            Field::Title => text(&m.title),
            Field::Labels => Val::List(Cow::Borrowed(&m.labels)),
            Field::Tags => Val::List(Cow::Borrowed(&m.tags)),
            Field::Source => text(if m.source.is_droplet() {
                "droplet"
            } else {
                "file"
            }),
            Field::Duration => Val::Num(m.duration_ms as f64 / 1000.0),
            Field::Language => m.language.as_deref().map_or(Val::Missing, text),
            Field::Time => m
                .started_at
                .as_deref()
                .unwrap_or(&m.created_at)
                .parse::<jiff::Timestamp>()
                .map_or(Val::Missing, |at| {
                    let local = at.to_zoned(self.zone.clone());
                    Val::Num(f64::from(local.hour()) * 60.0 + f64::from(local.minute()))
                }),
            Field::Property(key) => of_json(m.extra.get(key)),
            Field::State(key) => of_json(m.state.get(key)),
            Field::Library(_) | Field::Event(_) | Field::AboutMe => Val::Missing,
        }
    }
}

/// Which of the set's phrases and patterns are in one text.
struct Scan {
    phrases: Vec<bool>,
    /// For each word list: is any of its phrases in the text, are all.
    lists: Vec<(bool, bool)>,
    patterns: Vec<bool>,
}

impl Scan {
    fn any(&self, w: &Words) -> bool {
        w.phrases.iter().any(|&p| self.phrases[p as usize])
            || w.lists.iter().any(|&l| self.lists[l as usize].0)
    }

    fn all(&self, w: &Words) -> bool {
        w.phrases.iter().all(|&p| self.phrases[p as usize])
            && w.lists.iter().all(|&l| self.lists[l as usize].1)
    }
}

impl RuleSet {
    fn scan(&self, text: &str) -> Scan {
        let mut scan = Scan {
            phrases: vec![false; self.phrase_count],
            lists: Vec::new(),
            patterns: vec![false; self.patterns.len()],
        };
        if let Some(phrases) = &self.phrases {
            for found in phrases.find_overlapping_iter(&fold(text)) {
                scan.phrases[found.pattern().as_usize()] = true;
            }
        }
        let heard = |&p: &u32| scan.phrases[p as usize];
        scan.lists = self
            .lists
            .iter()
            .map(|list| (list.iter().any(heard), list.iter().all(heard)))
            .collect();
        // a pattern is only run where one of its literals was seen
        let mut tried = vec![false; self.patterns.len()];
        let mut run = |id: u32, scan: &mut Scan| {
            let id = id as usize;
            if !std::mem::replace(&mut tried[id], true) {
                scan.patterns[id] = self.patterns[id].regex().is_some_and(|r| r.is_match(text));
            }
        };
        if let Some(literals) = &self.literals {
            for found in literals.find_overlapping_iter(&text.to_ascii_lowercase()) {
                run(self.literal_of[found.pattern().as_usize()], &mut scan);
            }
        }
        for &id in &self.unannounced {
            run(id, &mut scan);
        }
        scan
    }
}

/// One event's facts held against any number of rules.
pub(crate) struct Judge<'a> {
    set: &'a RuleSet,
    pub facts: &'a Facts<'a>,
    scans: RefCell<HashMap<Field, Rc<Scan>>>,
}

impl<'a> Judge<'a> {
    pub fn new(set: &'a RuleSet, facts: &'a Facts<'a>) -> Self {
        Judge {
            set,
            facts,
            scans: RefCell::default(),
        }
    }

    fn scan(&self, field: &Field) -> Rc<Scan> {
        if let Some(scan) = self.scans.borrow().get(field) {
            return scan.clone();
        }
        let text = self
            .facts
            .get(field)
            .text()
            .unwrap_or_default()
            .into_owned();
        let scan = Rc::new(self.set.scan(&text));
        self.scans.borrow_mut().insert(field.clone(), scan.clone());
        scan
    }

    fn test(&self, field: &Field, op: &Op) -> bool {
        let has = |wanted: &String| match self.facts.get(field) {
            Val::List(items) => items.iter().any(|i| i.eq_ignore_ascii_case(wanted)),
            _ => false,
        };
        let num = || self.facts.get(field).num();
        match op {
            Op::Is(lit) => self.facts.get(field).is(lit),
            Op::IsNot(lit) => !self.facts.get(field).is(lit),
            Op::In(lits) => {
                let val = self.facts.get(field);
                lits.iter().any(|l| val.is(l))
            }
            Op::Has(wanted) => has(wanted),
            Op::HasAny(wanted) => wanted.iter().any(has),
            Op::HasAll(wanted) => wanted.iter().all(has),
            Op::AnyOf(words) => self.scan(field).any(words),
            Op::AllOf(words) => self.scan(field).all(words),
            Op::NoneOf(words) => !self.scan(field).any(words),
            Op::Matches(id) => self.scan(field).patterns[*id as usize],
            Op::Gt(n) => num().is_some_and(|v| v > *n),
            Op::Lt(n) => num().is_some_and(|v| v < *n),
            // a time of day may wrap: between 22:00 and 06:00 is the night
            Op::Between(lo, hi) if lo > hi => num().is_some_and(|v| v >= *lo || v <= *hi),
            Op::Between(lo, hi) => num().is_some_and(|v| v >= *lo && v <= *hi),
            Op::Exists(wanted) => !matches!(self.facts.get(field), Val::Missing) == *wanted,
        }
    }

    pub fn holds(&self, cond: &Cond) -> bool {
        match cond {
            Cond::All(items) => items.iter().all(|c| self.holds(c)),
            Cond::Any(items) => items.iter().any(|c| self.holds(c)),
            Cond::Not(inner) => !self.holds(inner),
            Cond::Test { field, op, .. } => self.test(field, op),
        }
    }

    /// The condition as a tree, each line saying whether it holds.
    pub fn explain(&self, cond: &Cond) -> String {
        fn line(judge: &Judge, cond: &Cond, depth: usize, out: &mut String) {
            let (label, inner): (&str, &[Cond]) = match cond {
                Cond::All(items) if items.is_empty() => ("always", &[]),
                Cond::All(items) => ("all of", items),
                Cond::Any(items) => ("any of", items),
                Cond::Not(inner) => ("not", std::slice::from_ref(&**inner)),
                Cond::Test { text, .. } => (text, &[]),
            };
            let mark = if judge.holds(cond) { "yes" } else { "no " };
            out.push_str(&format!("{mark} {}{label}\n", "  ".repeat(depth)));
            inner.iter().for_each(|c| line(judge, c, depth + 1, out));
        }
        let mut out = String::new();
        line(self, cond, 0, &mut out);
        out
    }

    /// What the rule's patterns captured by name, for its actions.
    pub fn captures(&self, rule: &Rule) -> BTreeMap<String, String> {
        fn collect(judge: &Judge, cond: &Cond, out: &mut BTreeMap<String, String>) {
            match cond {
                Cond::All(items) | Cond::Any(items) => {
                    items.iter().for_each(|c| collect(judge, c, out))
                }
                Cond::Test {
                    field,
                    op: Op::Matches(id),
                    ..
                } => {
                    let pattern = &judge.set.patterns[*id as usize];
                    if pattern.names.is_empty() || !judge.scan(field).patterns[*id as usize] {
                        return;
                    }
                    let text = judge
                        .facts
                        .get(field)
                        .text()
                        .unwrap_or_default()
                        .into_owned();
                    if let Some(found) = pattern.regex().and_then(|r| r.captures(&text)) {
                        for name in &pattern.names {
                            if let Some(m) = found.name(name) {
                                out.insert(name.clone(), m.as_str().trim().to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let mut out = BTreeMap::new();
        collect(self, &rule.cond, &mut out);
        out
    }
}

impl Template {
    pub fn render(&self, facts: &Facts, captures: &BTreeMap<String, String>) -> String {
        let mut out = String::new();
        for piece in &self.0 {
            match piece {
                Piece::Text(s) => out.push_str(s),
                Piece::Field(f) => out.push_str(&facts.get(f).text().unwrap_or_default()),
                Piece::Match(name) => out.push_str(captures.get(name).map_or("", String::as_str)),
                Piece::Made(name, field) => {
                    if let Some(made) = facts.made.get(name) {
                        out.push_str(&match field {
                            Some(field) => made.field(field),
                            None => made.text(),
                        });
                    }
                }
            }
        }
        out
    }
}

impl Arg {
    pub fn value(&self, facts: &Facts, captures: &BTreeMap<String, String>) -> Value {
        match self {
            Arg::Fixed(v) => v.clone(),
            Arg::Template(t) => Value::String(t.render(facts, captures)),
            Arg::Table(pairs) => Value::Object(
                pairs
                    .iter()
                    .map(|(k, v)| (k.clone(), v.value(facts, captures)))
                    .collect(),
            ),
        }
    }
}
