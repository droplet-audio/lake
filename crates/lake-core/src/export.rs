//! Export a memory as a note into the user's notes folder (an Obsidian vault
//! is a folder). Lake never overwrites a note the user has edited.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::config::ExportConfig;
use crate::library::{sha256_bytes, write_atomic, Library};
use crate::markdown::{render, Flavor};
use crate::memory::{ExportRecord, Memory};
use crate::transcript::Transcript;

fn slug(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut last_space = true;
    for c in s.chars() {
        let ok = c.is_alphanumeric() || c == '-' || c == '_' || c == ' ';
        let c = if ok { c } else { ' ' };
        if c == ' ' {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
        if out.len() >= max {
            break;
        }
    }
    out.trim().to_string()
}

/// Note file name: `2026-11-06 0912 Standup with Anna.md`.
pub fn note_name(m: &Memory) -> String {
    let when = m.when();
    let date = when.get(..10).unwrap_or("undated");
    let time = when
        .get(11..16)
        .map(|t| t.replace(':', ""))
        .unwrap_or_default();
    let title = slug(
        if m.title.is_empty() {
            "Memory"
        } else {
            &m.title
        },
        60,
    );
    format!("{date} {time} {title}.md")
}

/// Where the note and the audio go for a given config.
pub fn plan(cfg: &ExportConfig, m: &Memory) -> (PathBuf, PathBuf) {
    let base = Path::new(&cfg.path).join(&cfg.folder);
    let year = m.when().get(..4).unwrap_or("undated").to_string();
    let note = base.join(&year).join(note_name(m));
    let attachments = base.join("attachments");
    (note, attachments)
}

/// Write the note (and the audio copy), drop earlier notes of this memory that Lake
/// still owns (unchanged since it wrote them), and record the export in `m`.
pub fn export_memory(
    lib_dir: &Path,
    cfg: &ExportConfig,
    m: &mut Memory,
    t: Option<&Transcript>,
) -> Result<ExportRecord> {
    if cfg.path.trim().is_empty() {
        anyhow::bail!("export path is not set");
    }
    let (note_path, attachments) = plan(cfg, m);
    let flavor = if cfg.template == "markdown" {
        Flavor::Markdown
    } else {
        Flavor::Obsidian
    };
    let mut audio_ref: Option<String> = None;
    if cfg.attach_audio {
        if let Some(src) = Library::source_file(lib_dir, m) {
            std::fs::create_dir_all(&attachments)?;
            let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("bin");
            let name = format!("{} {}.{ext}", m.when().get(..10).unwrap_or("undated"), m.id);
            let dst = attachments.join(&name);
            if !dst.exists() {
                crate::library::copy(&src, &dst)
                    .with_context(|| format!("copy audio to {}", dst.display()))?;
            }
            audio_ref = Some(match flavor {
                Flavor::Obsidian => name,
                Flavor::Markdown => format!("../attachments/{name}"),
            });
        }
    }
    let text = render(m, t, audio_ref.as_deref(), flavor);
    let sha = sha256_bytes(text.as_bytes());
    std::fs::create_dir_all(note_path.parent().unwrap())?;
    // a different memory with the same name gets " (2)", " (3)", ...; a note of
    // this memory that the user edited is never overwritten: it gets a sibling
    let stem = note_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("note")
        .to_string();
    let mut candidate = note_path.clone();
    let mut n = 1;
    let target = loop {
        if !candidate.exists() {
            break candidate;
        }
        let existing = std::fs::read(&candidate).unwrap_or_default();
        let existing_id = String::from_utf8_lossy(&existing)
            .lines()
            .find_map(|l| l.strip_prefix("lake_id: ").map(|s| s.trim().to_string()));
        if existing_id.as_deref() == Some(m.id.as_str()) {
            let ours = m
                .exports
                .iter()
                .any(|r| Path::new(&r.path) == candidate && r.sha256 == sha256_bytes(&existing));
            if ours || existing == text.as_bytes() {
                break candidate;
            }
            break candidate.with_file_name(format!(
                "{} (lake update).md",
                candidate
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("note")
            ));
        }
        n += 1;
        candidate = note_path.with_file_name(format!("{stem} ({n}).md"));
    };
    write_atomic(&target, text.as_bytes())?;
    let rec = ExportRecord {
        target: cfg.template.clone(),
        path: target.to_string_lossy().into_owned(),
        at: crate::now_rfc3339(),
        sha256: sha,
    };
    // earlier notes of this memory at other paths: remove them if they are still
    // exactly what Lake wrote (a renamed title); keep anything the user touched
    let mut keep = Vec::new();
    for r in m.exports.drain(..) {
        if r.path == rec.path {
            continue;
        }
        let p = Path::new(&r.path);
        match std::fs::read(p) {
            Ok(bytes) if sha256_bytes(&bytes) == r.sha256 => {
                let _ = std::fs::remove_file(p);
            }
            Ok(_) => keep.push(r),
            Err(_) => {}
        }
    }
    keep.push(rec.clone());
    m.exports = keep;
    Ok(rec)
}
