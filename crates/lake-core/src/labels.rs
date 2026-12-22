//! What a memory is: the labels Lake's router puts on it. Every memory has at
//! least one. Conversation, reminder and research are found by the router and
//! can come together (a chat that ends with "remind me to bring wine" is a
//! conversation and a reminder); memory is everything else: a thought, a note,
//! a mic test, a film in the room. The definitions here are the ones the
//! router was trained against; docs/ROUTER.md has the full guide.
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::Library;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct LabelDef {
    /// Stable id, written into memory.json, notes and hooks.
    pub id: &'static str,
    /// What the app shows.
    pub name: &'static str,
    /// One line for Settings and tooltips.
    pub description: &'static str,
}

/// The label of a memory that is none of the others (see `Memory::settle_labels`).
pub const MEMORY: &str = "memory";

pub const LABELS: &[LabelDef] = &[
    LabelDef {
        id: MEMORY,
        name: "Memory",
        description:
            "Something you said or heard that is none of the others: a thought, a note, a moment.",
    },
    LabelDef {
        id: "conversation",
        name: "Conversation",
        description: "You and other people talking, in person or on a call.",
    },
    LabelDef {
        id: "reminder",
        name: "Reminder",
        description: "Something you told yourself to do: a to-do, an appointment, a deadline, something for a list.",
    },
    LabelDef {
        id: "research",
        name: "Research",
        description: "Something you want looked up or found out later.",
    },
];

/// A label that is not the router's: rules and the person put it on a
/// memory, beside whatever the router found. Lake ships one, and the person
/// adds their own (kept in `lake.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnLabel {
    pub id: String,
    pub name: String,
    /// Which of the app's label colours it wears, from 1.
    pub color: u8,
}

/// How many colours the app has for these labels.
pub const COLORS: u8 = 6;

/// The label of what you told yourself to keep (`default.ideas`).
pub const NOTES_TO_SELF: &str = "notes-to-self";

/// A label as it is listed: where it comes from decides what may be done to it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Label {
    pub id: String,
    pub name: String,
    pub description: String,
    /// 0 for the router's labels, which have colours of their own.
    pub color: u8,
    /// Made by the person, so it can be removed.
    pub own: bool,
}

/// Every label there is, in the order they are shown: the router's, the one
/// Lake ships for rules, the person's own.
pub fn all(own: &[OwnLabel]) -> Vec<Label> {
    let routed = LABELS.iter().map(|l| Label {
        id: l.id.into(),
        name: l.name.into(),
        description: l.description.into(),
        color: 0,
        own: false,
    });
    let shipped = Label {
        id: NOTES_TO_SELF.into(),
        name: "Notes to self".into(),
        description: "What you said after \"note to self\". A rule puts it here.".into(),
        color: 1,
        own: false,
    };
    let own = own.iter().map(|l| Label {
        id: l.id.clone(),
        name: l.name.clone(),
        description: "A label of your own. Rules and you put it on memories.".into(),
        color: l.color,
        own: true,
    });
    routed.chain([shipped]).chain(own).collect()
}

/// The id of the label called this, by id or by name, whatever the case.
pub fn find(labels: &[Label], name: &str) -> Option<String> {
    let name = name.trim();
    labels
        .iter()
        .find(|l| l.id.eq_ignore_ascii_case(name) || l.name.eq_ignore_ascii_case(name))
        .map(|l| l.id.clone())
}

/// Make a label of the person's own. Its id is its name in lower case with
/// hyphens; without a colour it takes the one used least.
pub fn add(lib: &Library, name: &str, color: Option<u8>) -> Result<Label> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let id = crate::rules::fold(&name)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-");
    if id.is_empty() {
        bail!("a label needs a name");
    }
    let mut cfg = lib.config()?;
    let known = all(&cfg.labels);
    if find(&known, &name).is_some() || find(&known, &id).is_some() {
        bail!("there is a label {name} already");
    }
    let color = match color {
        Some(c) if (1..=COLORS).contains(&c) => c,
        Some(c) => bail!("there is no colour {c}; they go from 1 to {COLORS}"),
        None => (1..=COLORS)
            .min_by_key(|c| known.iter().filter(|l| l.color == *c).count())
            .unwrap_or(1),
    };
    cfg.labels.push(OwnLabel {
        id: id.clone(),
        name,
        color,
    });
    cfg.save(&lib.config_path())?;
    Ok(all(&cfg.labels)
        .into_iter()
        .find(|l| l.id == id)
        .expect("just added"))
}

/// Take a label of the person's own off the list. Memories that carry it are
/// not rewritten: it stops being shown, and comes back with them if it is
/// made again.
pub fn remove(lib: &Library, id: &str) -> Result<()> {
    let mut cfg = lib.config()?;
    let before = cfg.labels.len();
    cfg.labels.retain(|l| l.id != id);
    if cfg.labels.len() == before {
        bail!("{id} is not a label of your own");
    }
    cfg.save(&lib.config_path())
}

pub fn def(id: &str) -> Option<&'static LabelDef> {
    LABELS.iter().find(|l| l.id == id)
}

/// Labels in the canonical order (the order of `LABELS`), unknown ids dropped,
/// duplicates removed.
pub fn normalize(ids: &[String]) -> Vec<String> {
    LABELS
        .iter()
        .filter(|l| ids.iter().any(|i| i == l.id))
        .map(|l| l.id.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_orders_and_filters() {
        // "idea" was a label once: memories that still name it lose it
        let v = normalize(&[
            "research".into(),
            "idea".into(),
            "conversation".into(),
            "research".into(),
        ]);
        assert_eq!(v, ["conversation", "research"]);
    }
}
