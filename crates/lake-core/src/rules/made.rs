//! What a step of a rule makes: a document or fields, named with `into` and
//! kept as a file in the memory's folder before the next step starts
//! (docs/RULES.md, "Steps and results"). The file is the truth: a later
//! step reads it from disk, so an edit by the person is what gets used.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::library::{sha256_bytes, write_atomic};

/// Markdown with a small header: what Ask Claude writes, or a program's text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub title: String,
    pub body: String,
    /// Links the document rests on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// What its writer assumed instead of asking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumed: Vec<String>,
    /// Cut off before its end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

/// One value among fields, with where it came from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    /// What the action calls it, when that is not the name people read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub value: Value,
    /// The sentence of the input the value was read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Who chose the value: `claude`, `rule` (written in the rule),
    /// `memory` or `lake`. Left out when nobody says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Why it is empty, when a check emptied it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Made {
    Document(Document),
    Fields { fields: Vec<Field> },
}

fn plain(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl Made {
    /// What a plugin's program handed back: text is a document, an object
    /// with a `body` too, any other object is fields in the order written.
    pub fn from_program(v: &Value) -> Result<Made, String> {
        match v {
            Value::String(s) if !s.trim().is_empty() => Ok(Made::Document(Document {
                body: s.clone(),
                ..Default::default()
            })),
            Value::Object(o) if o.contains_key("body") => serde_json::from_value(v.clone())
                .map(Made::Document)
                .map_err(|e| format!("its result is not a document: {e}")),
            Value::Object(o) if !o.is_empty() => Ok(Made::Fields {
                fields: o
                    .iter()
                    .map(|(name, value)| Field {
                        name: name.clone(),
                        value: value.clone(),
                        ..Default::default()
                    })
                    .collect(),
            }),
            _ => Err("its result is neither text nor an object with something in it".into()),
        }
    }

    /// `{{ name }}`: the whole result as text.
    pub fn text(&self) -> String {
        match self {
            Made::Document(d) => d.body.clone(),
            Made::Fields { fields } => fields
                .iter()
                .map(|f| format!("{}: {}", f.name, plain(&f.value)))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    /// `{{ name.Field }}`: one field, empty when there is none by that name.
    pub fn field(&self, name: &str) -> String {
        match self {
            Made::Document(d) => match name {
                "title" => d.title.clone(),
                "body" => d.body.clone(),
                "sources" => d.sources.join("\n"),
                "assumed" => d.assumed.join("\n"),
                _ => String::new(),
            },
            Made::Fields { fields } => fields
                .iter()
                .find(|f| f.name == name)
                .or_else(|| fields.iter().find(|f| f.name.eq_ignore_ascii_case(name)))
                .map_or(String::new(), |f| plain(&f.value)),
        }
    }

    fn extension(&self) -> &'static str {
        match self {
            Made::Document(_) => "md",
            Made::Fields { .. } => "json",
        }
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Made::Document(d) => render(d).into_bytes(),
            Made::Fields { fields } => {
                let mut out = serde_json::to_vec_pretty(&serde_json::json!({ "fields": fields }))?;
                out.push(b'\n');
                out
            }
        })
    }
}

/// A header line's value: quoted when it could be read as something else.
fn quoted(s: &str) -> String {
    let s = s.replace(['\n', '\r'], " ");
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn unquoted(s: &str) -> String {
    let s = s.trim();
    match s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        Some(inner) => {
            let (mut out, mut escaped) = (String::new(), false);
            for c in inner.chars() {
                match (escaped, c) {
                    (false, '\\') => escaped = true,
                    (_, c) => {
                        out.push(c);
                        escaped = false;
                    }
                }
            }
            out
        }
        None => s.to_string(),
    }
}

fn render(d: &Document) -> String {
    let mut out = format!("---\ntitle: {}\n", quoted(&d.title));
    for (key, items) in [("sources", &d.sources), ("assumed", &d.assumed)] {
        if !items.is_empty() {
            out.push_str(&format!("{key}:\n"));
            for item in items {
                out.push_str(&format!("  - {}\n", quoted(item)));
            }
        }
    }
    if d.incomplete {
        out.push_str("incomplete: true\n");
    }
    out.push_str("---\n\n");
    out.push_str(d.body.trim_end());
    out.push('\n');
    out
}

/// Read a document back. A file without the header (the person rewrote it)
/// is all body.
fn parse(text: &str) -> Document {
    let mut d = Document::default();
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"));
    let Some((head, body)) = rest.and_then(|r| r.split_once("\n---")) else {
        d.body = text.trim().to_string();
        return d;
    };
    let mut list: Option<&str> = None;
    for line in head.lines() {
        if let Some(item) = line.trim_start().strip_prefix("- ") {
            match list {
                Some("sources") => d.sources.push(unquoted(item)),
                Some("assumed") => d.assumed.push(unquoted(item)),
                _ => {}
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        list = None;
        match (key.trim(), value.trim()) {
            ("title", v) => d.title = unquoted(v),
            ("incomplete", v) => d.incomplete = v == "true",
            (key @ ("sources" | "assumed"), "") => {
                list = Some(if key == "sources" {
                    "sources"
                } else {
                    "assumed"
                })
            }
            _ => {}
        }
    }
    d.body = body.trim().to_string();
    d
}

/// Where step `n` of `rule` keeps a result called `name`, inside the
/// memory's folder: `runs/<rule>/<n>-<name>.md` or `.json`.
pub fn path_of(rule: &str, n: usize, name: &str, made: &Made) -> String {
    format!("runs/{rule}/{n}-{name}.{}", made.extension())
}

/// Write a result into the memory's folder. Returns its path inside the
/// folder and its SHA-256. A file the person changed since Lake wrote it
/// (`was` is the hash Lake recorded) is never overwritten: the new result
/// goes beside it as `<name>.new.<ext>`, and `kept` says so.
pub fn write(dir: &Path, rel: &str, made: &Made, was: Option<&str>) -> Result<Written> {
    let bytes = made.bytes()?;
    let path = dir.join(rel);
    let edited = match (crate::library::read(&path), was) {
        (Ok(old), Some(was)) => sha256_bytes(&old) != was,
        // a file Lake has no record of writing is the person's
        (Ok(_), None) => true,
        (Err(_), _) => false,
    };
    let (rel, path) = if edited {
        let p = PathBuf::from(rel);
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("md");
        let beside = p.with_extension(format!("new.{ext}"));
        let rel = beside.to_string_lossy().replace('\\', "/");
        (rel.clone(), dir.join(rel))
    } else {
        (rel.to_string(), path)
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    write_atomic(&path, &bytes)?;
    Ok(Written {
        rel,
        sha256: sha256_bytes(&bytes),
        kept: edited,
    })
}

/// Write a file that is Lake's own record (the values a step sends),
/// replacing what was there.
pub fn save(dir: &Path, rel: &str, made: &Made) -> Result<()> {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    write_atomic(&path, &made.bytes()?)
}

/// Where step `n` of `rule` lists the values it sends.
pub fn values_path(rule: &str, n: usize) -> String {
    format!("runs/{rule}/{n}-values.json")
}

/// The fields of a file of values.
pub fn read_fields(dir: &Path, rel: &str) -> Result<Vec<Field>> {
    match read(dir, rel)? {
        Made::Fields { fields } => Ok(fields),
        Made::Document(_) => anyhow::bail!("{rel} is not a list of values"),
    }
}

pub struct Written {
    pub rel: String,
    pub sha256: String,
    /// The person's edited file was kept and this one written beside it.
    pub kept: bool,
}

/// Read a result file back, as it is on disk now.
pub fn read(dir: &Path, rel: &str) -> Result<Made> {
    let path = dir.join(rel);
    let text = crate::library::read_to_string(&path)
        .with_context(|| format!("read {}", path.display()))?;
    if rel.ends_with(".json") {
        #[derive(Deserialize)]
        struct File {
            fields: Vec<Field>,
        }
        let file: File =
            serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        Ok(Made::Fields {
            fields: file.fields,
        })
    } else {
        Ok(Made::Document(parse(&text)))
    }
}

/// Remove a result file Lake wrote, unless the person changed it since.
/// Says whether it is gone.
pub fn remove(dir: &Path, rel: &str, was: Option<&str>) -> bool {
    remove_if(dir, rel, |now| Some(sha256_bytes(now).as_str()) == was)
}

/// Remove one of Lake's own records, whatever is in it.
pub fn remove_record(dir: &Path, rel: &str) -> bool {
    remove_if(dir, rel, |_| true)
}

fn remove_if(dir: &Path, rel: &str, ours: impl Fn(&[u8]) -> bool) -> bool {
    let path = dir.join(rel);
    match crate::library::read(&path) {
        Ok(now) if ours(&now) => {
            let gone = std::fs::remove_file(&path).is_ok();
            // the rule's folder and `runs`, when this was the last file in them
            for parent in path.ancestors().skip(1).take(2) {
                if std::fs::remove_dir(parent).is_err() {
                    break;
                }
            }
            gone
        }
        Ok(_) => false,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_is_read_back_as_written_and_a_rewritten_one_is_all_body() {
        let d = Document {
            title: "Skis: \"the\" pick".into(),
            body: "# Pick\n\nAtomic Maverick, $449.99.\n\n---\n\nmore".into(),
            sources: vec!["https://evo.com/a?b=1".into()],
            assumed: vec!["You ski on piste: mostly".into()],
            incomplete: true,
        };
        assert_eq!(parse(&render(&d)), d);
        let plain = parse("Just my own words.\n");
        assert_eq!(plain.body, "Just my own words.");
        assert_eq!(plain.title, "");
    }

    #[test]
    fn a_file_the_person_edited_is_kept_and_the_new_one_goes_beside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let made = |body: &str| {
            Made::Document(Document {
                body: body.into(),
                ..Default::default()
            })
        };
        let first = write(tmp.path(), "runs/r/1-report.md", &made("one"), None).unwrap();
        assert!(!first.kept);
        // made again, untouched in between: replaced
        let again = write(tmp.path(), &first.rel, &made("two"), Some(&first.sha256)).unwrap();
        assert_eq!(
            (again.rel.as_str(), again.kept),
            ("runs/r/1-report.md", false)
        );
        std::fs::write(tmp.path().join(&again.rel), "mine").unwrap();
        let third = write(tmp.path(), &again.rel, &made("three"), Some(&again.sha256)).unwrap();
        assert_eq!(
            (third.rel.as_str(), third.kept),
            ("runs/r/1-report.new.md", true)
        );
        assert_eq!(
            read(tmp.path(), "runs/r/1-report.md").unwrap().text(),
            "mine"
        );
        // undo leaves the person's file and takes Lake's
        assert!(!remove(
            tmp.path(),
            "runs/r/1-report.md",
            Some(&again.sha256)
        ));
        assert!(remove(tmp.path(), &third.rel, Some(&third.sha256)));
        assert!(tmp.path().join("runs/r/1-report.md").exists());
    }

    #[test]
    fn fields_keep_their_order_and_are_read_by_name() {
        let made = Made::from_program(&serde_json::json!({ "Name": "Maverick", "Price": 449.99 }))
            .unwrap();
        assert_eq!(made.field("Price"), "449.99");
        assert_eq!(made.field("name"), "Maverick");
        assert_eq!(made.field("Shop"), "");
        let tmp = tempfile::tempdir().unwrap();
        let w = write(tmp.path(), &path_of("r", 2, "page", &made), &made, None).unwrap();
        assert_eq!(w.rel, "runs/r/2-page.json");
        assert_eq!(read(tmp.path(), &w.rel).unwrap(), made);
        assert!(Made::from_program(&serde_json::json!(3)).is_err());
    }
}
