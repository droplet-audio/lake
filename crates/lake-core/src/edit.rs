//! User edits: every one is a correction Lake records and learns from.
use std::path::Path;

use anyhow::{anyhow, Result};

use crate::engines::{Classifier, ClassifyInput};
use crate::export::export_memory;
use crate::index::Index;
use crate::library::Library;
use crate::memory::Memory;
use crate::pipeline::write_note;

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
    write_note(dir, m, t.as_ref())?;
    let cfg = lib.config()?;
    if cfg.export.enabled && m.stage_done("export") {
        if let Err(e) = export_memory(dir, &cfg.export, m, t.as_ref()) {
            tracing::warn!("re-export: {e:#}");
        }
    }
    Library::write_memory(dir, m)?;
    index.upsert(dir, m, t.as_ref())?;
    Ok(())
}

/// Set the category by hand; the classifier learns the example.
pub fn set_category(
    lib: &Library,
    index: &Index,
    classifier: &mut dyn Classifier,
    id: &str,
    category: &str,
) -> Result<Memory> {
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    let old = m.category.clone();
    let old_was_learned = m.category_source.as_deref() == Some("user");
    m.category = Some(category.to_string());
    m.category_confidence = Some(1.0);
    m.category_source = Some("user".into());
    index.record_correction(id, "category", old.as_deref(), Some(category))?;
    if let Some(t) = Library::read_transcript(&dir)? {
        let text = t.text();
        let input = ClassifyInput {
            text: &text,
            duration_ms: m.duration_ms,
            word_count: t.word_count(),
            speakers: t.speakers().len(),
        };
        if old_was_learned {
            if let Some(prev) = old.as_deref().filter(|p| *p != category) {
                classifier.unlearn(&input, prev)?;
            }
        }
        classifier.learn(&input, category)?;
        classifier.save()?;
    }
    after_edit(lib, index, &dir, &mut m)?;
    Ok(m)
}

pub fn set_title(lib: &Library, index: &Index, id: &str, title: &str) -> Result<Memory> {
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    index.record_correction(id, "title", Some(&m.title), Some(title))?;
    m.title = title.trim().to_string();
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
pub fn delete(lib: &Library, index: &Index, id: &str) -> Result<()> {
    let dir = locate(lib, index, id)?;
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
