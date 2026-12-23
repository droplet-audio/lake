//! Needs you: what is waiting for the person across the library. The to-dos
//! Lake heard in a memory and what rules put there (`needs-you.add`), each
//! until it is ticked off (`edit::set_done`).
use anyhow::Result;
use serde::Serialize;

use crate::library::Library;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Open {
    pub memory_id: String,
    pub title: String,
    pub text: String,
    /// Who put it there: `lake` for a to-do heard in the memory, `rule:<id>`.
    pub by: String,
    /// Set when a step of a rule stopped and asks for the person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<crate::memory::Ask>,
}

/// Everything not ticked off, oldest memory first.
pub fn open(lib: &Library) -> Result<Vec<Open>> {
    let mut out = Vec::new();
    for dir in lib.memory_dirs() {
        let Ok(m) = Library::read_memory(&dir) else {
            continue;
        };
        for text in m.todos() {
            if m.is_done(text) {
                continue;
            }
            let need = m.needs.iter().find(|n| n.text == text);
            let by = need.map(|n| n.by.as_str());
            out.push(Open {
                memory_id: m.id.clone(),
                title: m.title.clone(),
                text: text.to_string(),
                by: by.unwrap_or(crate::events::BY_LAKE).to_string(),
                ask: need.and_then(|n| n.ask.clone()),
            });
        }
    }
    Ok(out)
}
