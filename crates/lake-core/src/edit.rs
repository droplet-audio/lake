//! User edits: every one is a correction Lake records and learns from.
use std::path::Path;

use anyhow::{anyhow, bail, Result};

use crate::engines::{RouteInput, Router};
use crate::index::Index;
use crate::library::Library;
use crate::memory::Memory;
use crate::pipeline::refresh_outputs;

fn locate(lib: &Library, index: &Index, id: &str) -> Result<std::path::PathBuf> {
    if let Some(d) = index.dir_of(id)? {
        let p = Path::new(&d).to_path_buf();
        if p.join(crate::library::MEMORY_JSON).exists() {
            return Ok(p);
        }
    }
    lib.find_dir(id)
        .ok_or_else(|| anyhow!("memory {id} not found"))
}

fn after_edit(lib: &Library, index: &Index, dir: &Path, m: &mut Memory) -> Result<()> {
    let t = Library::read_transcript(dir)?;
    refresh_outputs(lib, index, dir, m, t.as_ref())
}

/// Turn a label on or off by hand (`Some`), or hand it back to Lake (`None`).
/// The router learns from it, so the next memory like this one comes sorted.
pub fn set_label(
    lib: &Library,
    index: &Index,
    router: Option<&dyn Router>,
    id: &str,
    label: &str,
    on: Option<bool>,
) -> Result<Memory> {
    if crate::labels::def(label).is_none() {
        bail!("unknown label {label}");
    }
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    // Asking for what is already so (a double click) changes nothing: no
    // second correction in the log, no second example for the router.
    if m.label_overrides.get(label).copied() == on {
        return Ok(m);
    }
    let was = m.labels.iter().any(|l| l == label);
    match on {
        Some(v) => {
            m.label_overrides.insert(label.to_string(), v);
        }
        None => {
            m.label_overrides.remove(label);
        }
    }
    m.settle_labels();
    let now = m.labels.iter().any(|l| l == label);
    index.record_correction(
        id,
        &format!("label:{label}"),
        Some(if was { "on" } else { "off" }),
        Some(match on {
            Some(true) => "on",
            Some(false) => "off",
            None => "lake",
        }),
    )?;
    if let (Some(router), Some(t)) = (router, Library::read_transcript(&dir)?) {
        let input = RouteInput {
            transcript: &t,
            duration_ms: m.duration_ms,
        };
        // Only a real disagreement is an example worth keeping: confirming
        // what Lake already said teaches nothing new.
        let lake_said = m.routing.iter().any(|s| s.label == label && s.on);
        let teach = on.filter(|v| *v != lake_said || m.routing.is_empty());
        router.teach(id, &input, label, teach)?;
        router.save()?;
    }
    if was != now {
        crate::pipeline::quiet_media(&mut m);
    }
    after_edit(lib, index, &dir, &mut m)?;
    Ok(m)
}

pub fn set_title(lib: &Library, index: &Index, id: &str, title: &str) -> Result<Memory> {
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    let title = title.trim();
    if m.title == title {
        return Ok(m); // saved twice, or left as it was: not a correction
    }
    index.record_correction(id, "title", Some(&m.title), Some(title))?;
    m.title = title.to_string();
    after_edit(lib, index, &dir, &mut m)?;
    Ok(m)
}

pub fn set_tags(lib: &Library, index: &Index, id: &str, tags: Vec<String>) -> Result<Memory> {
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    index.record_correction(id, "tags", Some(&m.tags.join(",")), Some(&tags.join(",")))?;
    m.tags = tags;
    after_edit(lib, index, &dir, &mut m)?;
    Ok(m)
}

/// Remove a memory from the library (its directory goes to `trash/`).
/// Deleting one that is already gone succeeds: the outcome asked for holds.
pub fn delete(lib: &Library, index: &Index, id: &str) -> Result<()> {
    let Ok(dir) = locate(lib, index, id) else {
        // gone from disk (a second click, or removed by hand): drop the index row too
        index.remove(id)?;
        return Ok(());
    };
    let trash = lib.root.join("trash");
    std::fs::create_dir_all(&trash)?;
    let name = dir
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    std::fs::rename(&dir, trash.join(name))?;
    index.remove(id)?;
    Ok(())
}
