//! What a memory is: the labels Lake's router puts on it. A memory can carry
//! several at once (a chat that ends with "remind me to bring wine" is both a
//! conversation and a reminder) or none (a mic test). The definitions here are
//! the ones the router was trained against; docs/ROUTER.md has the full guide.
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct LabelDef {
    /// Stable id, written into memory.json, notes and hooks.
    pub id: &'static str,
    /// What the app shows.
    pub name: &'static str,
    /// One line for Settings and tooltips.
    pub description: &'static str,
}

pub const LABELS: &[LabelDef] = &[
    LabelDef {
        id: "conversation",
        name: "Conversation",
        description: "You and other people talking, in person or on a call.",
    },
    LabelDef {
        id: "reminder",
        name: "Reminder",
        description: "Something you told yourself to do: a to-do, an appointment, a deadline.",
    },
    LabelDef {
        id: "idea",
        name: "Idea",
        description: "A thought, plan or idea you worked out aloud.",
    },
    LabelDef {
        id: "research",
        name: "Research",
        description: "Something you want looked up or found out later.",
    },
    LabelDef {
        id: "list",
        name: "List",
        description: "Things to add to a list: shopping, books, films, gifts, packing.",
    },
    LabelDef {
        id: "media",
        name: "Media",
        description: "TV, radio, a podcast or an announcement, not the people around you.",
    },
];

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
        let v = normalize(&[
            "list".into(),
            "bogus".into(),
            "conversation".into(),
            "list".into(),
        ]);
        assert_eq!(v, ["conversation", "list"]);
    }
}
