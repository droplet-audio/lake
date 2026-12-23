//! The library folder: `~/Lake` by default. Files are the truth.
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use walkdir::WalkDir;

use crate::config::Config;
use crate::memory::Memory;
use crate::transcript::Transcript;

pub const CONFIG_FILE: &str = "lake.toml";
pub const INDEX_FILE: &str = "lake.sqlite";
pub const MEMORY_JSON: &str = "memory.json";
pub const TRANSCRIPT_JSON: &str = "transcript.json";
pub const MEMORY_MD: &str = "memory.md";
pub const PEAKS_JSON: &str = "peaks.json";
pub const HOOK_EVENTS: &[&str] = &["on-import", "on-transcript", "on-memory", "on-export"];
/// The newest library format this Lake reads and writes (`[library] format`
/// in `lake.toml`).
pub const FORMAT: u32 = 1;

/// Why a library was not opened: a newer Lake wrote it in a format this one
/// does not read. Nothing in the library was touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewerLibrary {
    pub root: PathBuf,
    /// The format `lake.toml` names.
    pub format: i64,
}

impl std::fmt::Display for NewerLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The library at {} was made by a newer Lake (library format {}; this Lake reads up \
             to format {FORMAT}). Update Lake to open it. Nothing in the library was changed.",
            self.root.display(),
            self.format
        )
    }
}

impl std::error::Error for NewerLibrary {}

/// The format the library at `root` says it is in, if it says. Read on its
/// own, not as a whole `Config`: a `lake.toml` from a newer Lake may hold
/// settings this one cannot make sense of, and must still be told apart.
fn written_format(root: &Path) -> Option<i64> {
    let text = std::fs::read_to_string(root.join(CONFIG_FILE)).ok()?;
    let table: toml::Table = text.parse().ok()?;
    table.get("library")?.get("format")?.as_integer()
}

#[derive(Debug, Clone)]
pub struct Library {
    pub root: PathBuf,
}

impl Library {
    /// `~/Lake` (or `$LAKE_LIBRARY`).
    pub fn default_root() -> PathBuf {
        if let Ok(p) = std::env::var("LAKE_LIBRARY") {
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
        directories::UserDirs::new()
            .map(|u| u.home_dir().join("Lake"))
            .unwrap_or_else(|| PathBuf::from("Lake"))
    }

    pub fn open_or_create(root: impl Into<PathBuf>) -> Result<Library> {
        let root = absolute_path(&root.into())?;
        // before anything is made or written: a library this Lake cannot
        // read is left exactly as it is
        if let Some(format) = written_format(&root).filter(|f| *f > FORMAT as i64) {
            return Err(NewerLibrary { root, format }.into());
        }
        create_private(&root)?;
        for sub in ["memories", "learned", "models", "hooks"] {
            std::fs::create_dir_all(root.join(sub))
                .with_context(|| format!("create {}", root.join(sub).display()))?;
        }
        for ev in HOOK_EVENTS {
            std::fs::create_dir_all(root.join("hooks").join(ev))?;
        }
        let lib = Library { root };
        if !lib.config_path().exists() {
            Config::default().save(&lib.config_path())?;
        }
        Ok(lib)
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join(CONFIG_FILE)
    }

    pub fn index_path(&self) -> PathBuf {
        self.root.join(INDEX_FILE)
    }

    pub fn models_dir(&self) -> PathBuf {
        self.root.join("models")
    }

    pub fn learned_dir(&self) -> PathBuf {
        self.root.join("learned")
    }

    pub fn hooks_dir(&self) -> PathBuf {
        self.root.join("hooks")
    }

    pub fn config(&self) -> Result<Config> {
        Config::load(&self.config_path())
    }

    /// `memories/YYYY/MM/DD/YYYYMMDDTHHMMSS-<id>` for a memory created now
    /// (local time for the folder names, so a day's memories sit together).
    pub fn new_memory_dir(&self, id: &str) -> Result<PathBuf> {
        let now = jiff::Zoned::now();
        let stamp = now.strftime("%Y%m%dT%H%M%S").to_string();
        // one component per level so the path uses the platform's separators
        let dir = self
            .root
            .join("memories")
            .join(now.strftime("%Y").to_string())
            .join(now.strftime("%m").to_string())
            .join(now.strftime("%d").to_string())
            .join(format!("{stamp}-{id}"));
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        Ok(dir)
    }

    /// Every directory holding a `memory.json`, newest path last.
    pub fn memory_dirs(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = WalkDir::new(self.root.join("memories"))
            .min_depth(4)
            .max_depth(4)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_dir() && e.path().join(MEMORY_JSON).exists())
            .map(|e| e.into_path())
            .collect();
        v.sort();
        v
    }

    /// Find a memory directory by id (walks the library; the index is faster).
    pub fn find_dir(&self, id: &str) -> Option<PathBuf> {
        self.memory_dirs().into_iter().find(|d| {
            d.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(id))
                .unwrap_or(false)
        })
    }

    pub fn read_memory(dir: &Path) -> Result<Memory> {
        let p = dir.join(MEMORY_JSON);
        let text = std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parse {}", p.display()))
    }

    pub fn write_memory(dir: &Path, m: &Memory) -> Result<()> {
        write_atomic(
            &dir.join(MEMORY_JSON),
            serde_json::to_string_pretty(m)?.as_bytes(),
        )
    }

    pub fn read_transcript(dir: &Path) -> Result<Option<Transcript>> {
        let p = dir.join(TRANSCRIPT_JSON);
        if !p.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&p)?;
        Ok(Some(
            serde_json::from_str(&text).with_context(|| format!("parse {}", p.display()))?,
        ))
    }

    pub fn write_transcript(dir: &Path, t: &Transcript) -> Result<()> {
        write_atomic(
            &dir.join(TRANSCRIPT_JSON),
            serde_json::to_string(t)?.as_bytes(),
        )
    }

    /// The copied source audio of a memory, if present.
    pub fn source_file(dir: &Path, m: &Memory) -> Option<PathBuf> {
        m.source
            .file
            .as_ref()
            .map(|f| dir.join(f))
            .filter(|p| p.exists())
    }

    pub fn id_from_dir(dir: &Path) -> Result<String> {
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow!("bad memory dir"))?;
        Ok(name.rsplit('-').next().unwrap_or(name).to_string())
    }
}

/// Write through a temporary file and rename, so a crash never leaves a
/// half-written file.
/// The path made absolute and without `.` components, so every path derived
/// from the library root (and stored in the index) is meaningful from any
/// working directory. Nothing is resolved on disk; symlinks stay symlinks.
pub fn absolute_path(p: &Path) -> Result<PathBuf> {
    let abs =
        std::path::absolute(p).with_context(|| format!("absolute path of {}", p.display()))?;
    Ok(abs
        .components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .collect())
}

/// Makes the folder `dir` (and the folders above it that are missing) so
/// that only the account it belongs to can enter it: everything inside is
/// then out of reach of the computer's other accounts, whatever its own
/// rights say. A folder that is already there is corrected. On Windows this
/// only creates the folder: it keeps the rights of the place it is in, and a
/// home folder is its account's alone there.
pub fn create_private(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        if let Some(above) = dir.parent() {
            std::fs::create_dir_all(above)
                .with_context(|| format!("create {}", above.display()))?;
        }
        #[cfg(unix)]
        let made = {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(dir)
        };
        #[cfg(not(unix))]
        let made = std::fs::create_dir(dir);
        match made {
            Ok(()) => {}
            // made by someone else in the meantime
            Err(_) if dir.is_dir() => {}
            Err(e) => return Err(e).with_context(|| format!("create {}", dir.display())),
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir)
            .with_context(|| format!("read {}", dir.display()))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            // A folder Lake may use but not change (another account's, a disk
            // that keeps no rights) still opens: the person is told, once per start.
            if let Err(e) =
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode & !0o077))
            {
                tracing::warn!(
                    "{} can be read by other accounts on this computer: {e}",
                    dir.display()
                );
            }
        }
    }
    Ok(())
}

pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("new")
    ));
    std::fs::write(&tmp, data).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}

/// SHA-256 of a file, read in pieces (a recording can be gigabytes).
pub fn sha256_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f
            .read(&mut buf)
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

pub fn sha256_bytes(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_root_is_absolute_whatever_was_given() {
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_current_dir(tmp.path()).unwrap();
        let lib = Library::open_or_create("./scratch/Lake").unwrap();
        assert!(lib.root.is_absolute(), "{}", lib.root.display());
        assert!(!lib
            .root
            .components()
            .any(|c| matches!(c, std::path::Component::CurDir)));
        assert!(lib.root.ends_with("scratch/Lake"));
        assert!(lib.root.join("memories").is_dir());
    }

    /// Every file under `root` with its content, to see that nothing moved.
    fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut v: Vec<_> = WalkDir::new(root)
            .into_iter()
            .filter_map(|e| e.ok())
            .map(|e| {
                let data = std::fs::read(e.path()).unwrap_or_default();
                (e.into_path(), data)
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_library_from_a_newer_lake_is_refused_and_left_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Lake");
        std::fs::create_dir_all(&root).unwrap();
        // a format this Lake does not know, with settings it cannot read
        std::fs::write(
            root.join(CONFIG_FILE),
            "[library]\nformat = 2\nvault = \"on\"\n\n[models]\nthreads = \"all\"\n",
        )
        .unwrap();
        let before = snapshot(&root);
        let e = Library::open_or_create(&root).unwrap_err();
        let newer = e.downcast_ref::<NewerLibrary>().expect("the reason");
        assert_eq!(newer.format, 2);
        let said = e.to_string();
        assert!(said.contains("newer Lake"), "{said}");
        assert!(
            said.contains("format 2") && said.contains("format 1"),
            "{said}"
        );
        assert!(said.contains("Update Lake"), "{said}");
        assert_eq!(snapshot(&root), before, "nothing made, nothing rewritten");
    }

    #[test]
    fn a_library_in_this_format_or_naming_none_opens() {
        let tmp = tempfile::tempdir().unwrap();
        // made by this Lake
        let made = Library::open_or_create(tmp.path().join("made")).unwrap();
        assert_eq!(made.config().unwrap().library.format, FORMAT);
        Library::open_or_create(&made.root).unwrap();
        // a lake.toml from before the format was written down
        let old = tmp.path().join("old");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(CONFIG_FILE), "[export]\nenabled = false\n").unwrap();
        Library::open_or_create(&old).unwrap();
        // no lake.toml at all: a new library
        Library::open_or_create(tmp.path().join("new")).unwrap();
    }

    #[cfg(unix)]
    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
    }

    #[cfg(unix)]
    #[test]
    fn a_new_library_is_its_owners_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("shelf").join("Lake")).unwrap();
        assert_eq!(mode(&lib.root), 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn an_open_library_is_closed_to_other_accounts_and_its_files_stay_as_they_are() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Lake");
        let hook = root.join("hooks").join("on-memory").join("10-note.sh");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        Library::open_or_create(&root).unwrap();
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&hook), 0o755, "a hook must stay runnable");
        // a folder its owner narrowed further is left alone
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        Library::open_or_create(&root).unwrap();
        assert_eq!(mode(&root), 0o700);
    }
}
