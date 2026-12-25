//! Deleted memories. `edit::delete` moves a memory's folder to
//! `<library>/trash/` and notes when in it (`deleted.json`); thirty days
//! later Lake removes the folder for good. Until then it can be put back by
//! hand: move it under `memories/` and run `lake reindex`.
//!
//! The memory's folder in the trash is the one copy Lake keeps of a deleted
//! recording: the copies it made on the way in (a Droplet clip's files under
//! `droplet/`, the player's WAV) go when the memory is deleted.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::clip_note::ClipNote;
use crate::index::Index;
use crate::library::Library;
use crate::memory::Memory;

/// Days a deleted memory stays in `trash/`.
pub const KEEP_DAYS: i64 = 30;
/// When a memory was deleted, inside its folder in `trash/`.
pub const DELETED_JSON: &str = "deleted.json";

#[derive(Serialize, Deserialize)]
struct Deleted {
    /// RFC 3339, UTC.
    at: String,
}

/// A deleted memory that is still in the trash.
#[derive(Debug, Clone, Serialize)]
pub struct Trashed {
    pub id: String,
    pub title: String,
    /// RFC 3339, UTC.
    pub deleted_at: String,
    /// When Lake removes it for good.
    pub goes_at: String,
    #[serde(skip)]
    pub dir: PathBuf,
}

pub fn dir(lib: &Library) -> PathBuf {
    lib.root.join("trash")
}

fn rfc3339(t: jiff::Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn keep() -> jiff::SignedDuration {
    jiff::SignedDuration::from_hours(24 * KEEP_DAYS)
}

/// Notes in the folder `dir`, now in the trash, that it was deleted at `at`.
fn mark_at(dir: &Path, at: jiff::Timestamp) -> Result<()> {
    let note = Deleted { at: rfc3339(at) };
    crate::library::write_atomic(
        &dir.join(DELETED_JSON),
        serde_json::to_string(&note)?.as_bytes(),
    )
}

/// Notes in the folder `dir`, now in the trash, that it was deleted just now.
pub fn mark(dir: &Path) -> Result<()> {
    mark_at(dir, jiff::Timestamp::now())
}

fn deleted_at(dir: &Path) -> Option<jiff::Timestamp> {
    let text = crate::library::read_to_string(&dir.join(DELETED_JSON)).ok()?;
    serde_json::from_str::<Deleted>(&text).ok()?.at.parse().ok()
}

/// The folders in the trash with when each was deleted, oldest first. A
/// folder that does not say (deleted by a Lake that kept the trash for
/// ever, or put there by hand) is noted as deleted at `now`: its thirty
/// days start when Lake first sees it.
fn folders(lib: &Library, now: jiff::Timestamp) -> Result<Vec<(jiff::Timestamp, PathBuf)>> {
    let entries = match std::fs::read_dir(dir(lib)) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("read {}", dir(lib).display())),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        // a real folder only: a link is never followed
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        let at = match deleted_at(&path) {
            Some(at) => at,
            None => {
                mark_at(&path, now)?;
                now
            }
        };
        out.push((at, path));
    }
    out.sort();
    Ok(out)
}

/// What is in the trash, the longest deleted first.
pub fn list(lib: &Library) -> Result<Vec<Trashed>> {
    Ok(folders(lib, jiff::Timestamp::now())?
        .into_iter()
        .map(|(at, dir)| {
            let memory = Library::read_memory(&dir).ok();
            Trashed {
                id: memory
                    .as_ref()
                    .map(|m| m.id.clone())
                    .or_else(|| Library::id_from_dir(&dir).ok())
                    .unwrap_or_default(),
                title: memory.map(|m| m.title).unwrap_or_default(),
                deleted_at: rfc3339(at),
                goes_at: rfc3339(at + keep()),
                dir,
            }
        })
        .collect())
}

/// Removes for good every memory deleted `KEEP_DAYS` or more before `now`.
/// Returns how many went.
pub fn sweep_at(lib: &Library, now: jiff::Timestamp) -> Result<usize> {
    let mut gone = 0;
    for (at, path) in folders(lib, now)? {
        if now.duration_since(at) >= keep() {
            std::fs::remove_dir_all(&path).with_context(|| format!("remove {}", path.display()))?;
            gone += 1;
        }
    }
    Ok(gone)
}

/// Removes for good every memory deleted `KEEP_DAYS` or more ago. Lake does
/// this when it starts and whenever a memory is deleted.
pub fn sweep(lib: &Library) -> Result<usize> {
    sweep_at(lib, jiff::Timestamp::now())
}

/// Removes for good everything in the trash, now. Returns how many
/// memories went.
pub fn empty(lib: &Library) -> Result<usize> {
    let entries = match std::fs::read_dir(dir(lib)) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e).with_context(|| format!("read {}", dir(lib).display())),
    };
    let mut gone = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            std::fs::remove_dir_all(&path).with_context(|| format!("remove {}", path.display()))?;
            gone += 1;
        } else {
            std::fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
    }
    Ok(gone)
}

/// Where the app keeps the player's WAV copies (`lake_audio::playback`):
/// `playback/` in the app's cache folder, which is the system's cache
/// folder plus the app's identifier.
pub fn playback_cache() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.cache_dir().join("audio.droplet.lake").join("playback"))
}

/// Removes the copies Lake made of the recording of the memory `m`, which
/// was just deleted and whose folder is now `kept` in the trash: the
/// player's WAV in `playback`, and for a clip synced from a Droplet its
/// files under `<library>/droplet/` (the FLAC, its note, the device's own
/// bytes in `raw/`). `synced.txt` there still lists the clip, so a Droplet
/// that holds it does not hand it over again. Returns what could not be
/// removed, in words; the delete itself stands.
pub(crate) fn remove_copies(
    lib: &Library,
    index: &Index,
    m: &Memory,
    kept: &Path,
    playback: Option<&Path>,
) -> Vec<String> {
    let mut problems = Vec::new();
    let mut remove = |p: &Path| match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            problems.push(format!("{}: {e}", p.display()))
        }
        _ => {}
    };
    remove_playback(&m.id, playback, &mut remove);
    // The clip's files go only while the trash holds the recording, and
    // only if no other memory was made from them.
    let Some(flac) = synced_clip(lib, m) else {
        return problems;
    };
    let other = m
        .source
        .sha256
        .as_deref()
        .and_then(|sha| index.find_by_source_sha256(sha).ok().flatten());
    if Library::source_file(kept, m).is_none() || other.is_some() {
        return problems;
    }
    match ClipNote::read(&flac) {
        Some(note) => {
            let same = m.source.clip_id.is_none_or(|id| id == note.clip_id)
                && m.source
                    .clip_start_unix
                    .is_none_or(|s| s == note.start_unix);
            if !same {
                return problems;
            }
            // `raw/<file>` beside the clip, never a path that leads elsewhere
            let raw = Path::new(&note.raw);
            let plain = raw.components().count() == 2
                && raw.starts_with("raw")
                && raw
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)));
            if let (true, Some(folder)) = (plain, flac.parent()) {
                remove(&folder.join(raw));
            }
            remove(&ClipNote::path_for(&flac));
            remove(&flac);
        }
        // a clip from before notes were written: the file itself must be
        // this recording
        None => {
            let this = m.source.sha256.as_deref().is_some_and(|sha| {
                crate::library::sha256_file(&flac).is_ok_and(|have| have == sha)
            });
            if this {
                remove(&flac);
            }
        }
    }
    problems
}

/// The player's copy of the memory `id`, if `playback` holds one.
pub(crate) fn remove_playback(id: &str, playback: Option<&Path>, remove: &mut dyn FnMut(&Path)) {
    // an id is letters and digits; anything else is not a file name of ours
    if let Some(cache) = playback.filter(|_| id.chars().all(|c| c.is_ascii_alphanumeric())) {
        if !id.is_empty() {
            remove(&cache.join(format!("{id}.wav")));
        }
    }
}

/// The FLAC under `<library>/droplet/` that the memory `m` was imported
/// from, if it was and the file is there.
fn synced_clip(lib: &Library, m: &Memory) -> Option<PathBuf> {
    let from = crate::library::absolute_path(Path::new(m.source.original_path.as_deref()?)).ok()?;
    let inside = from.starts_with(lib.root.join("droplet"))
        && !from
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir));
    let flac = from
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("flac"));
    (inside && flac && from.is_file()).then_some(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trashed(lib: &Library, name: &str) -> PathBuf {
        let d = dir(lib).join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("source.wav"), b"RIFF").unwrap();
        d
    }

    #[test]
    fn a_deleted_memory_goes_for_good_after_thirty_days_and_not_before() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let day = jiff::SignedDuration::from_hours(24);
        let t0: jiff::Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
        let old = trashed(&lib, "20261201T100000-01A");
        mark_at(&old, t0).unwrap();
        let new = trashed(&lib, "20261215T100000-01B");
        mark_at(&new, t0 + day * 14).unwrap();

        assert_eq!(sweep_at(&lib, t0 + day * 29).unwrap(), 0);
        assert!(old.is_dir() && new.is_dir());
        assert_eq!(sweep_at(&lib, t0 + day * 30).unwrap(), 1);
        assert!(!old.exists() && new.is_dir());
        assert_eq!(sweep_at(&lib, t0 + day * 44).unwrap(), 1);
        assert!(!new.exists());
        // an empty trash, and a library that never had one
        assert_eq!(sweep_at(&lib, t0 + day * 99).unwrap(), 0);
        std::fs::remove_dir_all(dir(&lib)).unwrap();
        assert_eq!(sweep(&lib).unwrap(), 0);
        assert!(list(&lib).unwrap().is_empty());
    }

    #[test]
    fn a_folder_that_does_not_say_when_it_was_deleted_gets_thirty_days_from_now() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let day = jiff::SignedDuration::from_hours(24);
        let seen: jiff::Timestamp = "2026-12-23T19:00:00Z".parse().unwrap();
        // deleted by a Lake that kept the trash for ever
        let old = trashed(&lib, "20260101T100000-01A");
        // and one whose note cannot be read
        let odd = trashed(&lib, "20260101T100000-01B");
        std::fs::write(odd.join(DELETED_JSON), "not json").unwrap();
        assert_eq!(sweep_at(&lib, seen).unwrap(), 0);
        assert_eq!(deleted_at(&old), Some(seen));
        assert_eq!(deleted_at(&odd), Some(seen));
        assert_eq!(sweep_at(&lib, seen + day * 29).unwrap(), 0);
        assert_eq!(sweep_at(&lib, seen + day * 30).unwrap(), 2);
    }

    #[test]
    fn emptying_the_trash_removes_everything_in_it_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let a = trashed(&lib, "20261201T100000-01A");
        mark(&a).unwrap();
        trashed(&lib, "20261202T100000-01B");
        std::fs::write(dir(&lib).join("stray.txt"), "x").unwrap();
        let kept = lib.root.join("memories").join("keep.txt");
        std::fs::write(&kept, "x").unwrap();
        // a link in the trash goes; what it points at stays
        #[cfg(unix)]
        std::os::unix::fs::symlink(lib.root.join("memories"), dir(&lib).join("link")).unwrap();

        let listed = list(&lib).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "01A");
        assert_eq!(empty(&lib).unwrap(), 2);
        assert_eq!(std::fs::read_dir(dir(&lib)).unwrap().count(), 0);
        assert!(kept.is_file());
        assert_eq!(empty(&lib).unwrap(), 0);
    }
}
