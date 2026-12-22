//! Filling fields: when an action needs values and the person left them to
//! a model. One short, hidden call to the connection that wrote the text
//! (Claude when nothing says), forced into JSON, and then checked here on
//! the computer whatever the service promises. A value that fails a check is emptied and says why; it is
//! never sent as it came.
use serde_json::{json, Map, Value};

use super::{anthropic, For, Stop};
use crate::index::Index;
use crate::library::Library;
use crate::rules::made::Field;

/// How the note of a value a check emptied begins.
pub const UNCONFIRMED: &str = "could not confirm";

/// The most fields one call is asked to fill.
pub const MAX_FIELDS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    /// One of `Wanted::options`.
    Choice,
    Link,
    Date,
    Tick,
}

/// One field Claude is asked for.
#[derive(Debug, Clone)]
pub struct Wanted {
    /// The key of the field in `Form::fields` this fills.
    pub key: String,
    pub name: String,
    pub kind: Kind,
    pub options: Vec<String>,
    /// The action cannot go without it: empty stops the step.
    pub needed: bool,
}

/// What an action that takes fields wants before it can go: the values it
/// already has, and the ones Claude is to fill, from which text.
#[derive(Debug, Default)]
pub struct Form {
    pub fields: Vec<Field>,
    pub fill: Vec<Wanted>,
    pub from: String,
    pub hint: String,
    /// The connection asked to fill them (`fill_with`). Empty is Claude.
    pub with: String,
}

fn shape(w: &Wanted) -> Value {
    let value = match w.kind {
        Kind::Number => json!({ "type": ["number", "null"] }),
        Kind::Tick => json!({ "type": ["boolean", "null"] }),
        Kind::Choice => {
            json!({ "anyOf": [{ "type": "string", "enum": w.options }, { "type": "null" }] })
        }
        Kind::Text | Kind::Link | Kind::Date => json!({ "type": ["string", "null"] }),
    };
    json!({
        "type": "object",
        "properties": { "value": value, "source": { "type": ["string", "null"] } },
        "required": ["value", "source"],
        "additionalProperties": false,
    })
}

/// The request for a fill call: what `anthropic.fill` and `openai.fill` take.
fn request(form: &Form) -> Value {
    let mut properties = Map::new();
    let mut asked = String::new();
    for (n, w) in form.fill.iter().enumerate() {
        let key = format!("f{}", n + 1);
        let what = match w.kind {
            Kind::Text => "text".to_string(),
            Kind::Number => "a number, digits only, as written in the text".to_string(),
            Kind::Choice => format!("one of: {}", w.options.join(" | ")),
            Kind::Link => "a link that starts with https://, copied from the text".to_string(),
            Kind::Date => "a day as YYYY-MM-DD if the text gives a calendar date; if it only says something like \"next Tuesday\", those words as written".to_string(),
            Kind::Tick => "true or false".to_string(),
        };
        asked.push_str(&format!("- {key}: \"{}\" ({what})\n", w.name));
        properties.insert(key, shape(w));
    }
    let keys: Vec<String> = properties.keys().cloned().collect();
    let hint = match form.hint.trim() {
        "" => String::new(),
        hint => format!("What to pick: {hint}\n\n"),
    };
    json!({
        "prompt": format!(
            "Fill these fields from the text below.\n\n{asked}\n{hint}\
             For each field give the value and, as source, the one sentence of the text it comes \
             from, copied exactly. Give null for a value the text does not state: never guess, \
             never calculate.\n\n<text>\n{}\n</text>",
            form.from.trim()
        ),
        "schema": {
            "type": "object",
            "properties": properties,
            "required": keys,
            "additionalProperties": false,
        },
    })
}

fn squeezed(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A number as people write it down, without grouping: 449.99, 450.
fn digits(n: f64) -> String {
    let s = format!("{n}");
    s.strip_suffix(".0").unwrap_or(&s).to_string()
}

/// "tomorrow", "next Tuesday", "in 3 days": the day meant, counted here
/// from today. Claude reads the words; Lake does the arithmetic.
pub(crate) fn day(words: &str, today: jiff::civil::Date) -> Option<jiff::civil::Date> {
    use jiff::civil::Weekday;
    let w = words.trim().to_lowercase();
    if let Ok(date) = w.get(..10).unwrap_or(&w).parse::<jiff::civil::Date>() {
        return Some(date);
    }
    let days = |n: i64| today.checked_add(jiff::Span::new().days(n)).ok();
    match w.as_str() {
        "today" | "tonight" => return Some(today),
        "tomorrow" => return days(1),
        "yesterday" => return days(-1),
        _ => {}
    }
    let parts: Vec<&str> = w.split_whitespace().collect();
    if let ["in", n, unit] = parts[..] {
        let n: i64 = n.parse().ok().or(match n {
            "a" | "an" | "one" => Some(1),
            "two" => Some(2),
            "three" => Some(3),
            _ => None,
        })?;
        return match unit.trim_end_matches('s') {
            "day" => days(n),
            "week" => days(7 * n),
            _ => None,
        };
    }
    let weekday = |name: &str| {
        Some(match name {
            "monday" => Weekday::Monday,
            "tuesday" => Weekday::Tuesday,
            "wednesday" => Weekday::Wednesday,
            "thursday" => Weekday::Thursday,
            "friday" => Weekday::Friday,
            "saturday" => Weekday::Saturday,
            "sunday" => Weekday::Sunday,
            _ => return None,
        })
    };
    let name = match parts[..] {
        [name] | ["on", name] | ["this", name] | ["next", name] => name,
        _ => return None,
    };
    // the next such day after today, as people mean it
    let ahead = today.weekday().until(weekday(name)?);
    days(i64::from(if ahead == 0 { 7 } else { ahead }))
}

/// Hold one answer against the text it was filled from. `Err` is why the
/// value cannot be trusted, in the words the person reads.
fn check(w: &Wanted, value: &Value, source: Option<&str>, from: &str) -> Result<Value, String> {
    let text = squeezed(from);
    let source = source.map(squeezed).filter(|s| !s.is_empty());
    if let Some(sentence) = &source {
        if !text.contains(sentence.as_str()) {
            return Err("the sentence it gave as its source is not in the text".into());
        }
    }
    match (w.kind, value) {
        (Kind::Number, Value::Number(n)) => {
            let Some(sentence) = &source else {
                return Err("it gave no sentence the number comes from".into());
            };
            let wanted = digits(n.as_f64().unwrap_or_default());
            let written = sentence.replace(',', "");
            // the same digits, not part of a longer number
            let found = written.match_indices(&wanted).any(|(at, _)| {
                let before = written[..at].chars().next_back();
                let after = written[at + wanted.len()..].chars().next();
                let mut rest = written[at + wanted.len()..].chars();
                let decimal =
                    rest.next() == Some('.') && rest.next().is_some_and(|c| c.is_ascii_digit());
                !before.is_some_and(|c| c.is_ascii_digit() || c == '.')
                    && !after.is_some_and(|c| c.is_ascii_digit())
                    && !decimal
            });
            match found {
                true => Ok(value.clone()),
                false => Err("the number did not match the text".into()),
            }
        }
        (Kind::Choice, Value::String(s)) => match w.options.contains(s) {
            true => Ok(value.clone()),
            false => Err(format!("\"{s}\" is not one of the options")),
        },
        (Kind::Link, Value::String(s)) => {
            let known = s.starts_with("https://") && !s.contains(char::is_whitespace);
            match (known, text.contains(s.as_str())) {
                (false, _) => Err("the link does not start with https://".into()),
                (true, false) => Err("the link is not in the text".into()),
                (true, true) => Ok(value.clone()),
            }
        }
        (Kind::Date, Value::String(s)) => match day(s, jiff::Zoned::now().date()) {
            Some(date) => Ok(json!(date.to_string())),
            None => Err(format!("\"{s}\" is not a day Lake can place")),
        },
        (Kind::Tick, Value::Bool(_)) => Ok(value.clone()),
        (Kind::Text, Value::String(s)) if !s.trim().is_empty() => Ok(json!(s.trim())),
        _ => Err("it is not the kind of value the field takes".into()),
    }
}

/// Who filled a field, as `memory.json` and the app say it.
pub fn by(with: &str) -> &'static str {
    match with {
        super::openai::ID => "chatgpt",
        _ => "claude",
    }
}

/// Ask Claude for the fields of `form.fill` and check each answer. Fields
/// come back in the order asked: filled and marked `claude`, or empty with
/// the reason in `note`. A needed field left empty stops the step.
pub fn fill(
    lib: &Library,
    index: Option<&Index>,
    who: For,
    form: &Form,
) -> Result<Vec<Field>, Stop> {
    if form.fill.is_empty() {
        return Ok(Vec::new());
    }
    if form.from.trim().is_empty() {
        return Err(Stop::failed("there is no text to fill the fields from"));
    }
    let input = request(form);
    // the step says who (the service that wrote the text); when it does not,
    // Claude, or the one model the person has set up
    let on = |id: &str| {
        let cfg = lib.config().ok();
        cfg.is_some_and(|c| c.connections.get(id).is_some_and(|s| s.on))
    };
    let others = super::all().into_iter().map(|c| c.declaration().id);
    let other = || {
        others
            .into_iter()
            .find(|id| on(id) && super::filler(&format!("{id}.fill")).is_some())
    };
    let chosen = match form.with.trim() {
        "" if on(anthropic::ID) => anthropic::ID.to_string(),
        "" => other().unwrap_or_else(|| anthropic::ID.to_string()),
        with => with.to_string(),
    };
    let with = chosen.as_str();
    if super::filler(&format!("{with}.fill")).is_none() {
        return Err(Stop::failed(format!(
            "fill_with = \"{with}\" names no connection that can fill fields"
        )));
    }
    let output = super::call(lib, index, who, &format!("{with}.fill"), &input)?;
    let answers = match output.made {
        Some(crate::rules::made::Made::Fields { fields }) => fields,
        _ => Vec::new(),
    };
    let mut fields = Vec::new();
    for (n, w) in form.fill.iter().enumerate() {
        let asked = format!("f{}", n + 1);
        let answer = answers.iter().find(|f| f.name == asked);
        let value = answer.map_or(Value::Null, |f| f.value.clone());
        let source = answer.and_then(|f| f.source.as_deref());
        let mut field = Field {
            name: w.name.clone(),
            key: Some(w.key.clone()),
            value: Value::Null,
            by: Some(by(with).into()),
            ..Default::default()
        };
        if value.is_null() {
            field.note = Some("the text does not say".into());
        } else {
            match check(w, &value, source, &form.from) {
                Ok(value) => {
                    field.value = value;
                    field.source = source.map(squeezed).filter(|s| !s.is_empty());
                }
                Err(why) => field.note = Some(format!("{UNCONFIRMED}: {why}")),
            }
        }
        if w.needed && field.value.is_null() {
            return Err(Stop::failed(format!(
                "{} is needed and was left empty: {}",
                w.name,
                field.note.unwrap_or_default()
            )));
        }
        fields.push(field);
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(kind: Kind) -> Wanted {
        Wanted {
            key: "f".into(),
            name: "Field".into(),
            kind,
            options: vec!["Evo".into(), "REI".into()],
            needed: false,
        }
    }

    #[test]
    fn a_number_must_stand_in_its_source_sentence_digit_for_digit() {
        let text = "The Maverick is $1,209.49 at Evo.\nIt was $1,450 last year.";
        let from = Some("The Maverick is $1,209.49 at Evo.");
        let number = |n: f64, from| check(&wanted(Kind::Number), &json!(n), from, text);
        assert_eq!(number(1209.49, from), Ok(json!(1209.49)));
        // the slip that turns $209.49 into $20,949, and its cousins
        assert!(number(120949.0, from).is_err());
        assert!(number(209.49, from).is_err());
        assert!(number(1209.0, from).is_err());
        assert!(
            number(1450.0, from).is_err(),
            "right number, wrong sentence"
        );
        assert_eq!(
            number(1450.0, Some("It was $1,450 last year.")),
            Ok(json!(1450.0))
        );
        assert!(number(1450.0, None).is_err());
        assert!(
            number(1450.0, Some("It was $1,450 two years ago.")).is_err(),
            "a made-up sentence"
        );
    }

    #[test]
    fn choices_links_and_ticks_are_held_to_what_the_field_takes() {
        let text = "Buy at https://evo.com/maverick today.";
        let c = |kind, v: Value| check(&wanted(kind), &v, None, text);
        assert!(c(Kind::Choice, json!("Evo")).is_ok());
        assert!(c(Kind::Choice, json!("Amazon")).is_err());
        assert!(c(Kind::Link, json!("https://evo.com/maverick")).is_ok());
        assert!(c(Kind::Link, json!("http://evo.com/maverick")).is_err());
        assert!(
            c(Kind::Link, json!("https://evil.example/maverick")).is_err(),
            "not in the text"
        );
        assert!(c(Kind::Tick, json!(true)).is_ok());
        assert!(c(Kind::Tick, json!("yes")).is_err());
    }

    #[test]
    fn lake_places_the_day_itself() {
        let tuesday: jiff::civil::Date = "2026-12-22".parse().unwrap();
        let on = |words: &str| day(words, tuesday).map(|d| d.to_string());
        assert_eq!(on("2027-01-05").as_deref(), Some("2027-01-05"));
        assert_eq!(on("tomorrow").as_deref(), Some("2026-12-23"));
        assert_eq!(on("next Friday").as_deref(), Some("2026-12-25"));
        assert_eq!(on("Tuesday").as_deref(), Some("2026-12-29"), "not today");
        assert_eq!(on("in two weeks").as_deref(), Some("2027-01-05"));
        assert_eq!(on("2026-02-30"), None, "not a real date");
        assert_eq!(on("some time in spring"), None);
    }
}
