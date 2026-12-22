//! Rules made in the app: a plain shape a screen can show and edit, and the
//! one file Lake writes them to. Every other rule file is the person's and is
//! never written.
use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use super::{compile, sources};
use crate::{plugins, Library};

/// The file in the rules folder that holds the rules made in the app.
pub const APP_FILE: &str = "app.toml";

const HEADER: &str = "# Rules made in Lake's Rules page. Lake rewrites this file when you change one\n# there, so keep rules you write by hand in a file of their own.\n\n";

/// One test: `labels has reminder`, `text any_of [..]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimpleCond {
    pub field: String,
    pub op: String,
    pub values: Vec<String>,
}

/// One action and what it is handed, as written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimpleAct {
    pub action: String,
    #[serde(default)]
    pub args: BTreeMap<String, String>,
    /// What it is handed that is yes or no: `ask_first`, `search`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub flags: BTreeMap<String, bool>,
    /// For an action that fills fields: what the rule says about each, by
    /// the service's id for it. A field not here is left to Claude.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, SimpleField>,
}

/// What a rule says about one field: always this value, or always empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SimpleField {
    /// The field's name when the rule was made, for messages.
    #[serde(default)]
    pub name: String,
    /// The value it always gets; may use `{{ … }}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub empty: bool,
}

/// A rule plain enough for a form: groups of tests and a list of actions.
/// Every test of a group must hold, and one group is enough: `a and b or c`
/// is the groups `[a, b]` and `[c]`. No group at all is always true.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Simple {
    /// Empty for a rule that is not saved yet.
    #[serde(default)]
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub groups: Vec<Vec<SimpleCond>>,
    pub then: Vec<SimpleAct>,
}

/// Operators that take a list. The others take one value.
const LISTS: [&str; 6] = ["in", "has_any", "has_all", "any_of", "all_of", "none_of"];
/// A rule about these can come true after the memory is ready, when the
/// person changes it.
const CHANGING: [&str; 3] = ["labels", "tags", "title"];
const READY: &str = "memory.ready";
const CHANGED: &str = "memory.changed";

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Integer(n) => Some(n.to_string()),
        Value::Float(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `{ labels.has = "x", text.any_of = [..] }` as tests, if it is only that.
fn tests(table: &Table) -> Option<Vec<SimpleCond>> {
    let mut out = Vec::new();
    for (field, ops) in table {
        if ["all", "any", "not"].contains(&field.as_str()) {
            return None;
        }
        for (op, v) in ops.as_table()? {
            // a nested table is a longer field name (`state.item.is`), not for a form
            let values = match v {
                Value::Array(items) => items.iter().map(text).collect::<Option<_>>()?,
                Value::Boolean(_) | Value::Table(_) | Value::Datetime(_) => return None,
                one => vec![text(one)?],
            };
            out.push(SimpleCond {
                field: field.clone(),
                op: op.clone(),
                values,
            });
        }
    }
    Some(out)
}

/// Tests that must all hold: `{ a.is = 1, b.has = 2 }`, or `{ all = [..] }`
/// of such tables when one field is asked the same thing twice.
fn group(table: &Table) -> Option<Vec<SimpleCond>> {
    match table.get("all") {
        Some(Value::Array(items)) if table.len() == 1 => {
            let mut out = Vec::new();
            for item in items {
                out.append(&mut tests(item.as_table()?)?);
            }
            Some(out)
        }
        _ => tests(table),
    }
}

fn group_table(group: &[SimpleCond]) -> Table {
    let single = |c: &SimpleCond| {
        let value = if LISTS.contains(&c.op.as_str()) {
            Value::Array(c.values.iter().cloned().map(Value::String).collect())
        } else {
            Value::String(c.values.first().cloned().unwrap_or_default())
        };
        Table::from_iter([(c.op.clone(), value)])
    };
    let twice = group.iter().enumerate().any(|(i, c)| {
        group[..i]
            .iter()
            .any(|d| d.field == c.field && d.op == c.op)
    });
    if twice {
        let each = group.iter().map(|c| {
            Value::Table(Table::from_iter([(
                c.field.clone(),
                Value::Table(single(c)),
            )]))
        });
        return Table::from_iter([("all".to_string(), Value::Array(each.collect()))]);
    }
    let mut out = Table::new();
    for c in group {
        if let Value::Table(ops) = out
            .entry(c.field.clone())
            .or_insert_with(|| Value::Table(Table::new()))
        {
            ops.extend(single(c));
        }
    }
    out
}

impl Simple {
    /// A rule as written, if a form can hold all of it.
    pub fn from_table(rule: &Table) -> Option<Simple> {
        let known = ["id", "title", "when", "if", "then"];
        if rule.keys().any(|k| !known.contains(&k.as_str())) {
            return None;
        }
        match rule.get("when") {
            None => {}
            Some(Value::Array(a))
                if a.iter()
                    .all(|e| matches!(e.as_str(), Some(READY | CHANGED)))
                    && a.iter().any(|e| e.as_str() == Some(READY)) => {}
            Some(_) => return None,
        }
        let groups = match rule.get("if") {
            None => Vec::new(),
            Some(Value::Table(t)) => match t.get("any") {
                Some(Value::Array(items)) if t.len() == 1 => items
                    .iter()
                    .map(|item| group(item.as_table()?))
                    .collect::<Option<_>>()?,
                _ => vec![group(t)?],
            },
            Some(_) => return None,
        };
        let mut then = Vec::new();
        for a in rule.get("then")?.as_array()? {
            let mut args = BTreeMap::new();
            let mut flags = BTreeMap::new();
            let mut fields = BTreeMap::new();
            let mut action = None;
            for (k, v) in a.as_table()? {
                match (k.as_str(), v) {
                    ("action", v) => action = Some(v.as_str()?.to_string()),
                    ("fields", Value::Table(t)) => {
                        for (id, how) in t {
                            let field: SimpleField = how.clone().try_into().ok()?;
                            fields.insert(id.clone(), field);
                        }
                    }
                    (_, Value::Boolean(b)) => drop(flags.insert(k.clone(), *b)),
                    (_, v) => drop(args.insert(k.clone(), v.as_str()?.to_string())),
                }
            }
            then.push(SimpleAct {
                action: action?,
                args,
                flags,
                fields,
            });
        }
        Some(Simple {
            id: rule.get("id")?.as_str()?.to_string(),
            title: rule
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            groups,
            then,
        })
    }

    fn to_table(&self) -> Table {
        let mut groups: Vec<Value> = self
            .groups
            .iter()
            .filter(|g| !g.is_empty())
            .map(|g| Value::Table(group_table(g)))
            .collect();
        let cond = match groups.len() {
            0 => None,
            1 => groups.pop(),
            _ => Some(Value::Table(Table::from_iter([(
                "any".to_string(),
                Value::Array(groups),
            )]))),
        };
        let then = self.then.iter().map(|a| {
            let mut t = Table::from_iter([("action".to_string(), Value::String(a.action.clone()))]);
            t.extend(
                a.args
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone()))),
            );
            t.extend(a.flags.iter().map(|(k, v)| (k.clone(), Value::Boolean(*v))));
            if !a.fields.is_empty() {
                let fields = a
                    .fields
                    .iter()
                    .filter_map(|(id, how)| Some((id.clone(), Value::try_from(how).ok()?)));
                t.insert("fields".into(), Value::Table(fields.collect()));
            }
            Value::Table(t)
        });
        let mut rule = Table::new();
        rule.insert("id".into(), Value::String(self.id.clone()));
        rule.insert("title".into(), Value::String(self.title.clone()));
        let mut conds = self.groups.iter().flatten();
        if conds.any(|c| CHANGING.contains(&c.field.as_str())) {
            let when = [READY, CHANGED].map(|e| Value::String(e.into()));
            rule.insert("when".into(), Value::Array(when.to_vec()));
        }
        if let Some(cond) = cond {
            rule.insert("if".into(), cond);
        }
        rule.insert("then".into(), Value::Array(then.collect()));
        rule
    }
}

/// The `[[rule]]` tables of a rule file, by id. A file that does not parse has none.
pub(crate) fn tables(source: &str) -> Vec<Table> {
    let Ok(mut file) = source.parse::<Table>() else {
        return Vec::new();
    };
    match file.remove("rule") {
        Some(Value::Array(rules)) => rules
            .into_iter()
            .filter_map(|r| r.try_into().ok())
            .collect(),
        _ => Vec::new(),
    }
}

/// `app.` and the title in lower case, with a number when that is taken.
fn new_id(title: &str, taken: &[&str]) -> String {
    let folded = super::fold(title);
    let slug = folded
        .split_whitespace()
        .take(6)
        .collect::<Vec<_>>()
        .join("-");
    let base = format!("app.{}", if slug.is_empty() { "rule" } else { &slug });
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id.as_str()) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Write the app's rule file with `change` applied, after checking that the
/// whole set still reads without a mistake in that file. Nothing is written
/// when it does not.
fn rewrite(lib: &Library, change: impl FnOnce(&mut Vec<Table>) -> Result<()>) -> Result<()> {
    let path = lib.rules_dir().join(APP_FILE);
    let (mut all, lists) = sources(lib)?;
    let old = all.iter().position(|(name, _)| name == APP_FILE);
    let mut rules = tables(old.map_or("", |i| all[i].1.as_str()));
    if let Some(i) = old {
        anyhow::ensure!(
            all[i].1.trim().is_empty() || all[i].1.parse::<Table>().is_ok(),
            "{} cannot be read; fix or remove it first",
            path.display()
        );
        all.remove(i);
    }
    change(&mut rules)?;
    if rules.is_empty() {
        // no rule left: no file left, rather than one that says nothing
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("remove {}", path.display()))
            }
            _ => Ok(()),
        };
    }
    let file = Table::from_iter([(
        "rule".to_string(),
        Value::Array(rules.into_iter().map(Value::Table).collect()),
    )]);
    let text = format!("{HEADER}{}", toml::to_string(&file)?);
    all.push((APP_FILE.to_string(), text.clone()));
    let offered = plugins::offered(&plugins::load(lib));
    let cfg = lib.config()?;
    let labels = crate::labels::all(&cfg.labels);
    let set = compile(&all, lists, &cfg.rules.off, &offered, &labels);
    let mut wrong = set.problems.clone();
    wrong.extend(set.pattern_problems());
    if let Some(p) = wrong.iter().find(|p| p.error && p.file == APP_FILE) {
        anyhow::bail!("{}", p.message);
    }
    std::fs::create_dir_all(lib.rules_dir())?;
    crate::library::write_atomic(&path, text.as_bytes())
        .with_context(|| format!("write {}", path.display()))
}

/// Save a rule made in the app: a new one (no id) gets an id from its title,
/// one that is there is replaced. Returns its id.
pub fn save(lib: &Library, rule: &Simple) -> Result<String> {
    let mut rule = rule.clone();
    rule.title = rule.title.trim().to_string();
    anyhow::ensure!(!rule.title.is_empty(), "a rule needs a name");
    anyhow::ensure!(!rule.then.is_empty(), "a rule needs something to do");
    if rule.id.is_empty() {
        let (all, _) = sources(lib)?;
        let taken: Vec<String> = all
            .iter()
            .flat_map(|(_, text)| tables(text))
            .filter_map(|t| Some(t.get("id")?.as_str()?.to_string()))
            .collect();
        rule.id = new_id(
            &rule.title,
            &taken.iter().map(String::as_str).collect::<Vec<_>>(),
        );
    }
    let id = rule.id.clone();
    rewrite(lib, |rules| {
        let table = rule.to_table();
        match rules
            .iter_mut()
            .find(|r| r.get("id").and_then(Value::as_str) == Some(&rule.id))
        {
            Some(old) => *old = table,
            None if rule.id.starts_with("app.") => rules.push(table),
            None => anyhow::bail!("{} was not made in the app; change it in its file", rule.id),
        }
        Ok(())
    })?;
    Ok(id)
}

/// Remove a rule made in the app. What it did to memories stays, and stays undoable.
pub fn delete(lib: &Library, id: &str) -> Result<()> {
    rewrite(lib, |rules| {
        let before = rules.len();
        rules.retain(|r| r.get("id").and_then(Value::as_str) != Some(id));
        anyhow::ensure!(
            rules.len() < before,
            "{id} was not made in the app; remove it from its file"
        );
        Ok(())
    })?;
    let mut cfg = lib.config()?;
    if cfg.rules.off.iter().any(|r| r == id) {
        cfg.rules.off.retain(|r| r != id);
        cfg.save(&lib.config_path())?;
    }
    Ok(())
}
