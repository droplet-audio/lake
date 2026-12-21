//! What a memory is: the labels Lake's router puts on it. Every memory has at
//! least one. Conversation, reminder and research are found by the router and
//! can come together (a chat that ends with "remind me to bring wine" is a
//! conversation and a reminder); memory is everything else: a thought, a note,
//! a mic test, a film in the room. The definitions here are the ones the
//! router was trained against; docs/ROUTER.md has the full guide.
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
