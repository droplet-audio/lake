//! The protected libraries this program has open, and whether each is
//! unlocked. `library::read` and `library::write_atomic` ask here what to do
//! with a path, so the code that reads and writes a memory is the same for a
//! protected library and a plain one. A library that is not listed here is
//! plain: nothing in this file is reached for it.
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use super::{Key, Lock, VaultError};

struct Open {
    root: PathBuf,
    /// `root` as the system resolves it (links followed), where that differs.
    real: Option<PathBuf>,
    lock: Lock,
    key: Option<Arc<Key>>,
}

impl Open {
    /// `path` as a path inside this library, if it is in it. A path that
    /// reaches the library by another name (through a link, or kept in the
    /// index from when the folder was opened under one) is still in it: a
    /// file written there must be locked like any other.
    fn inside(&self, path: &Path) -> Option<PathBuf> {
        if let Ok(inside) = path.strip_prefix(&self.root) {
            return Some(inside.to_path_buf());
        }
        // the file itself may not exist yet, its folder does
        let folder = std::fs::canonicalize(path.parent()?).ok()?;
        let real = self.real.as_deref().unwrap_or(&self.root);
        let inside = folder.strip_prefix(real).ok()?;
        Some(inside.join(path.file_name()?))
    }
}

static OPEN: RwLock<Vec<Open>> = RwLock::new(Vec::new());

/// What is locked in a protected library: everything made from a recording
/// or typed about one. `lake.toml`, `vault.json`, models, rules, hooks,
/// plugins, prompts and scripts stay plain: they hold no recording, and Lake
/// and the person read them before a library is unlocked. The index
/// (`lake.sqlite`) is not a file Lake writes through this door.
const SEALED_FOLDERS: &[&str] = &["memories", "droplet", "inbox", "trash", "notes", "learned"];
const SEALED_FILES: &[&str] = &["voices.json", "searches.jsonl", "state.json", "about-me.md"];

fn sealed_place(inside: &Path) -> bool {
    let mut parts = inside.components();
    let Some(std::path::Component::Normal(first)) = parts.next() else {
        return false;
    };
    let Some(first) = first.to_str() else {
        return false;
    };
    if parts.next().is_some() {
        SEALED_FOLDERS.contains(&first)
    } else {
        SEALED_FILES.contains(&first)
    }
}

/// Every file under `root` in the places where a protected library keeps
/// locked files, in a fixed order, and beside them what is there but is not
/// a file (a link, say), which nobody locks or unlocks.
pub(crate) fn sealed_files(root: &Path) -> std::io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut files, mut other) = (Vec::new(), Vec::new());
    for name in SEALED_FILES {
        let path = root.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => files.push(path),
            Ok(_) => other.push(path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    for folder in SEALED_FOLDERS {
        let folder = root.join(folder);
        if !folder.exists() {
            continue;
        }
        for entry in walkdir::WalkDir::new(&folder).sort_by_file_name() {
            let entry = entry.map_err(std::io::Error::other)?;
            let kind = entry.file_type();
            if kind.is_file() {
                files.push(entry.into_path());
            } else if !kind.is_dir() {
                other.push(entry.into_path());
            }
        }
    }
    Ok((files, other))
}

/// Lists the library at `root` as a protected one, locked until [`unlock`].
/// Listing it again changes nothing, unless its lock is another one now.
pub fn protect(root: &Path, lock: Lock) {
    let mut open = OPEN.write().unwrap_or_else(|e| e.into_inner());
    match open.iter_mut().find(|o| o.root == root) {
        Some(o) if o.lock == lock => {}
        Some(o) => {
            o.lock = lock;
            o.key = None;
        }
        None => open.push(Open {
            root: root.to_path_buf(),
            real: std::fs::canonicalize(root).ok().filter(|real| real != root),
            lock,
            key: None,
        }),
    }
}

/// Unlocks the library at `root` for this program, until [`lock`] or its end.
pub fn unlock(root: &Path, key: Key) -> Result<(), VaultError> {
    let mut open = OPEN.write().unwrap_or_else(|e| e.into_inner());
    let o = open
        .iter_mut()
        .find(|o| o.root == root)
        .ok_or(VaultError::NotProtected)?;
    if key.lock() != o.lock {
        return Err(VaultError::AnotherLibrary);
    }
    o.key = Some(Arc::new(key));
    Ok(())
}

/// Forgets the key of the library at `root`. Until it is unlocked again its
/// locked files cannot be read, and nothing is written where they live.
pub fn lock(root: &Path) {
    let mut open = OPEN.write().unwrap_or_else(|e| e.into_inner());
    if let Some(o) = open.iter_mut().find(|o| o.root == root) {
        o.key = None;
    }
}

/// Takes the library at `root` off the list: it is a plain one from here on.
pub fn forget(root: &Path) {
    OPEN.write()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|o| o.root != root);
}

pub fn is_protected(root: &Path) -> bool {
    OPEN.read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|o| o.root == root)
}

pub fn is_unlocked(root: &Path) -> bool {
    OPEN.read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|o| o.root == root && o.key.is_some())
}

/// The lock a file written at `path` is to be locked with: `None` outside a
/// protected library and for the places in one that stay plain. While the
/// library is locked the answer is [`VaultError::Locked`], though the public
/// half of the key could lock a new file without the secret one: most writes
/// follow a read ("add a line to this note"), and a read that failed must
/// never end in a file written over.
pub(crate) fn lock_for(path: &Path) -> Result<Option<Lock>, VaultError> {
    let open = OPEN.read().unwrap_or_else(|e| e.into_inner());
    for o in open.iter() {
        let Some(inside) = o.inside(path) else {
            continue;
        };
        if !sealed_place(&inside) {
            return Ok(None);
        }
        return match o.key {
            Some(_) => Ok(Some(o.lock.clone())),
            None => Err(VaultError::Locked),
        };
    }
    Ok(None)
}

/// The key of the library at `root`: `None` for a plain library, and
/// [`VaultError::Locked`] for a protected one that is locked.
pub(crate) fn key_of(root: &Path) -> Result<Option<Arc<Key>>, VaultError> {
    let open = OPEN.read().unwrap_or_else(|e| e.into_inner());
    match open.iter().find(|o| o.root == root) {
        None => Ok(None),
        Some(o) => o.key.clone().map(Some).ok_or(VaultError::Locked),
    }
}

/// The key that opens a locked file found at `path`.
pub(crate) fn key_for(path: &Path) -> Result<Arc<Key>, VaultError> {
    let open = OPEN.read().unwrap_or_else(|e| e.into_inner());
    open.iter()
        .find(|o| o.inside(path).is_some())
        .ok_or(VaultError::Locked)?
        .key
        .clone()
        .ok_or(VaultError::Locked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_from_a_recording_is_locked_and_what_steers_lake_stays_plain() {
        for p in [
            "memories/2026/12/23/20261223T101500-01ABC/memory.json",
            "memories/2026/12/23/20261223T101500-01ABC/runs/ask/report.md",
            "droplet/D1/Droplet 2026-12-20 11.44.34.flac",
            "inbox/recording.wav",
            "trash/20261223T101500-01ABC/transcript.json",
            "notes/Ideas.md",
            "learned/router.json",
            "voices.json",
            "searches.jsonl",
            "state.json",
            "about-me.md",
        ] {
            assert!(sealed_place(Path::new(p)), "{p}");
        }
        for p in [
            "lake.toml",
            "vault.json",
            "lake.sqlite",
            "models/silero-vad/model.onnx",
            "rules/app.toml",
            "hooks/on-memory/10-note.sh",
            "plugins/mine/plugin.toml",
            "prompts/Summary.md",
            "scripts/run.sh",
            "memories",
            "",
        ] {
            assert!(!sealed_place(Path::new(p)), "{p}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_library_reached_by_another_name_is_the_same_library() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Lake");
        let folder = root.join("memories").join("a");
        std::fs::create_dir_all(&folder).unwrap();
        let link = tmp.path().join("Shortcut");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let key = Key::generate();

        // opened by its own name, written to through the link
        protect(&root, key.lock());
        unlock(&root, key.clone()).unwrap();
        let by_link = link.join("memories").join("a").join("memory.json");
        assert!(lock_for(&by_link).unwrap().is_some());
        assert!(key_for(&by_link).is_ok());
        assert!(lock_for(&link.join("lake.toml")).unwrap().is_none());
        forget(&root);

        // opened through the link, written to by its own name
        protect(&link, key.lock());
        unlock(&link, key).unwrap();
        assert!(lock_for(&folder.join("memory.json")).unwrap().is_some());
        assert!(key_for(&folder.join("memory.json")).is_ok());
        // a folder that is not there yet is nobody's
        let nowhere = tmp.path().join("Gone").join("memories").join("a").join("x");
        assert!(lock_for(&nowhere).unwrap().is_none());
        forget(&link);
    }

    #[test]
    fn a_library_is_plain_until_listed_and_locked_until_its_own_key_is_given() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Lake");
        let file = root.join("memories").join("a").join("memory.json");
        let settings = root.join("lake.toml");
        let elsewhere = tmp.path().join("Elsewhere").join("memories").join("x");
        assert!(!is_protected(&root));
        assert!(lock_for(&file).unwrap().is_none());

        let key = Key::generate();
        protect(&root, key.lock());
        assert!(is_protected(&root) && !is_unlocked(&root));
        // locked: nothing is read, and nothing is written where files are locked
        assert!(matches!(lock_for(&file), Err(VaultError::Locked)));
        assert!(matches!(key_for(&file), Err(VaultError::Locked)));
        assert!(lock_for(&settings).unwrap().is_none());
        assert!(lock_for(&elsewhere).unwrap().is_none());

        assert!(matches!(
            unlock(&root, Key::generate()),
            Err(VaultError::AnotherLibrary)
        ));
        assert!(!is_unlocked(&root));
        unlock(&root, key.clone()).unwrap();
        assert!(is_unlocked(&root));
        assert!(key_for(&file).is_ok_and(|k| k.lock() == key.lock()));
        assert!(lock_for(&file).unwrap().is_some_and(|l| l == key.lock()));
        assert!(lock_for(&settings).unwrap().is_none());
        assert!(lock_for(&elsewhere).unwrap().is_none());

        lock(&root);
        assert!(is_protected(&root) && !is_unlocked(&root));
        assert!(matches!(lock_for(&file), Err(VaultError::Locked)));

        forget(&root);
        assert!(!is_protected(&root));
        assert!(lock_for(&file).unwrap().is_none());
        assert!(matches!(unlock(&root, key), Err(VaultError::NotProtected)));
    }
}
