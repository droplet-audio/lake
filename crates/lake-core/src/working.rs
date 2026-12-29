//! A memory's folder as plain files, for a program Lake starts in a
//! protected library (docs/VAULT.md). A hook, a plugin's program or a script
//! is told the paths of a memory's files, and in a protected library those
//! are locked files: so Lake unlocks them into a folder of its own outside
//! the library, runs the program there, takes back what the program wrote,
//! and removes the folder. A plain library needs none of this: its programs
//! run in the memory's own folder.
//!
//! The copy is plain for as long as the programs run. It lives in a folder
//! only this account can enter, in memory where the system has such a place
//! (Linux), and one that a crash left is removed the next time the library
//! is opened.
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::library::{self, Library};

/// Files up to this size are compared by what they hold when Lake looks for
/// what a program changed; larger ones by their size and time of last change.
const COMPARED_BY_CONTENT: u64 = 1 << 20;

/// What a file of the copy was when Lake laid it out.
#[derive(PartialEq)]
struct Laid {
    len: u64,
    modified: Option<std::time::SystemTime>,
    sha256: Option<String>,
}

impl Laid {
    fn of(path: &Path) -> Result<Laid> {
        let meta = std::fs::metadata(path).with_context(|| format!("read {}", path.display()))?;
        Ok(Laid {
            len: meta.len(),
            modified: meta.modified().ok(),
            sha256: (meta.len() <= COMPARED_BY_CONTENT)
                .then(|| library::sha256_file(path))
                .transpose()?,
        })
    }
}

/// The plain copy of one memory's folder. Dropping it removes it.
pub struct WorkingCopy {
    /// The folder of this one copy, with its lock beside it.
    run: PathBuf,
    /// The memory's folder inside it, under the name it has in the library.
    dir: PathBuf,
    laid: BTreeMap<PathBuf, Laid>,
    /// What lets `lake`, run by the programs, open the library unasked
    /// (`vault::pass`): its file lies beside `dir` and goes with the copy.
    pass: String,
    /// Held for as long as the copy is in use, so that nobody sweeps it.
    held: Option<std::fs::File>,
}

impl WorkingCopy {
    /// Where the programs run: the memory's files, plain.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// What the programs' environment is given beside the usual.
    pub(crate) fn env(&self) -> [(&'static str, String); 1] {
        [(crate::vault::pass::ENV, self.pass.clone())]
    }

    /// Writes into the library, locked, every file the programs made in the
    /// copy and every file they changed, and returns them as paths inside
    /// the memory's folder. `never` names files that are not taken back
    /// whatever was done to them: the recording, which nothing may alter. A
    /// file that was removed from the copy stays in the library.
    pub fn take_back(&self, memory_dir: &Path, never: &[&OsStr]) -> Result<Vec<PathBuf>> {
        let mut taken = Vec::new();
        for entry in walkdir::WalkDir::new(&self.dir).sort_by_file_name() {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let inside = entry
                .path()
                .strip_prefix(&self.dir)
                .expect("found under the copy")
                .to_path_buf();
            if let Some(laid) = self.laid.get(&inside) {
                if Laid::of(entry.path())? == *laid {
                    continue;
                }
                if never.iter().any(|name| inside.as_os_str() == *name) {
                    tracing::warn!(
                        "{}: a program changed its copy of the recording; the recording is kept as it was",
                        inside.display()
                    );
                    continue;
                }
            }
            let to = memory_dir.join(&inside);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("create {}", parent.display()))?;
            }
            library::copy(entry.path(), &to)?;
            taken.push(inside);
        }
        Ok(taken)
    }
}

impl Drop for WorkingCopy {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            remove_run(&self.run, held);
        }
    }
}

/// Unlocks the files of the memory in `memory_dir` into a folder of their
/// own and returns it. For a protected library that is unlocked.
pub fn lay_out(lib: &Library, memory_dir: &Path) -> Result<WorkingCopy> {
    let vault = lib
        .vault()?
        .context("this library is not a protected one")?;
    let key = crate::vault::open::key_of(&lib.root)?.context("this library has no key")?;
    sweep(&vault.id);
    let mut last = None;
    for base in bases() {
        match lay_out_in(&base, &vault.id, &key, memory_dir) {
            Ok(copy) => return Ok(copy),
            // no room in memory for a long recording, say: the next place
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("there is always a temporary folder"))
        .context("could not make a readable copy of the memory for the program")
}

fn lay_out_in(
    base: &Path,
    library_id: &str,
    key: &crate::vault::Key,
    memory_dir: &Path,
) -> Result<WorkingCopy> {
    let copies = private_folder(base)?.join(library_id);
    let mut tries = 0;
    let (run, held) = loop {
        library::create_private(&copies)?;
        let run = copies.join(ulid::Ulid::generate().to_string());
        match hold(&lock_of(&run)) {
            Ok(held) => break (run, held),
            // another Lake removed the folder with its last copy: once more
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && tries < 3 => tries += 1,
            Err(e) => return Err(e).with_context(|| format!("lock {}", run.display())),
        }
    };
    let name = memory_dir
        .file_name()
        .context("a memory's folder has a name")?;
    let mut copy = WorkingCopy {
        dir: run.join(name),
        run,
        laid: BTreeMap::new(),
        pass: String::new(),
        held: Some(held),
    };
    // from here on a failure removes what was laid out (the copy is dropped)
    library::create_private(&copy.dir)?;
    copy.pass = crate::vault::pass::issue(key, &copy.run)?;
    for entry in walkdir::WalkDir::new(memory_dir).sort_by_file_name() {
        let entry = entry?;
        let inside = entry
            .path()
            .strip_prefix(memory_dir)
            .expect("found under the memory's folder")
            .to_path_buf();
        let to = copy.dir.join(&inside);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&to).with_context(|| format!("create {}", to.display()))?;
        } else if entry.file_type().is_file() {
            // a file that does not open (half written when something stopped)
            // is not the program's to read either
            if let Err(e) = library::copy(entry.path(), &to) {
                use std::io::ErrorKind::{QuotaExceeded, StorageFull};
                if e.root_cause()
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| matches!(e.kind(), StorageFull | QuotaExceeded))
                {
                    return Err(e);
                }
                tracing::warn!("not given to the program: {e:#}");
                continue;
            }
            copy.laid.insert(inside, Laid::of(&to)?);
        }
    }
    Ok(copy)
}

/// The folder the programs of a memory run in: the memory's own in a plain
/// library, a plain copy of it in a protected one (`Some`, to be handed to
/// [`finish`] when they have run).
pub(crate) fn for_programs(lib: &Library, memory_dir: &Path) -> Result<Option<WorkingCopy>> {
    if !lib.is_protected() {
        return Ok(None);
    }
    if !lib.is_unlocked() {
        bail!("the library is locked");
    }
    lay_out(lib, memory_dir).map(Some)
}

/// The programs have run: what they wrote into the copy goes into the
/// library and the copy goes. `source` is the memory's recording, by its
/// file name. Never fails: a file that could not be taken back is a warning.
pub(crate) fn finish(copy: Option<WorkingCopy>, memory_dir: &Path, source: Option<&str>) {
    let Some(copy) = copy else {
        return;
    };
    // nor is a Droplet clip's original a program's to alter
    let never: Vec<&OsStr> = source
        .iter()
        .copied()
        .chain([crate::clip_note::ORIGINAL_FILE])
        .map(OsStr::new)
        .collect();
    if let Err(e) = copy.take_back(memory_dir, &never) {
        tracing::warn!("what a program wrote was not all kept: {e:#}");
    }
}

/// Removes the copies of the library with this id that no running Lake
/// holds: what a crash or a power cut left behind. Never fails: what cannot
/// be removed now is tried again the next time.
pub fn sweep(library_id: &str) {
    for base in bases() {
        let Ok(folder) = private_folder(&base) else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(folder.join(library_id)) else {
            continue;
        };
        for path in entries.filter_map(|e| e.ok()).map(|e| e.path()) {
            if path.extension() != Some(OsStr::new(LOCK)) {
                continue;
            }
            // whoever made it holds it for as long as it lives
            if let Ok(held) = hold(&path) {
                remove_run(&path.with_extension(""), held);
            }
        }
    }
}

const LOCK: &str = "lock";

fn lock_of(run: &Path) -> PathBuf {
    run.with_extension(LOCK)
}

/// Removes one copy, then its lock, which `held` holds until the copy is
/// gone, and the library's folder of copies when this was its last.
fn remove_run(run: &Path, held: std::fs::File) {
    if let Err(e) = std::fs::remove_dir_all(run) {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("a readable copy stays at {}: {e}", run.display());
            return;
        }
    }
    // closed first: Windows does not remove a file that is open
    drop(held);
    let _ = std::fs::remove_file(lock_of(run));
    if let Some(copies) = run.parent() {
        // refused while another copy is in it
        let _ = std::fs::remove_dir(copies);
    }
}

/// Where copies may live, best first: a place in memory that is this
/// account's alone where the system has one, then its temporary folder.
fn bases() -> Vec<PathBuf> {
    in_memory()
        .into_iter()
        .chain([std::env::temp_dir()])
        .collect()
}

/// The folder Linux keeps in memory for this account, where there is one.
#[cfg(all(unix, not(target_os = "macos")))]
fn in_memory() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|runtime| runtime.is_absolute() && runtime.is_dir())
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn in_memory() -> Option<PathBuf> {
    None
}

/// Lake's folder for copies under `base`: made if it is missing, and used
/// only if it is this account's and nobody else can enter it. A temporary
/// folder can be shared by every account of the computer, and a folder
/// somebody else made there under this name is not a place for recordings.
fn private_folder(base: &Path) -> Result<PathBuf> {
    #[cfg(unix)]
    // SAFETY: asks the system who this process runs as; no memory is touched.
    let folder = base.join(format!("lake-working-{}", unsafe { libc::geteuid() }));
    #[cfg(not(unix))]
    let folder = base.join("lake-working");
    // a link under that name leads somewhere Lake did not choose
    if std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.file_type().is_symlink()) {
        bail!("{} is a link", folder.display());
    }
    library::create_private(&folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = std::fs::symlink_metadata(&folder)
            .with_context(|| format!("read {}", folder.display()))?;
        // SAFETY: as above.
        let mine = meta.uid() == unsafe { libc::geteuid() };
        if !meta.is_dir() || !mine || meta.permissions().mode() & 0o077 != 0 {
            bail!("{} is not a folder of this account alone", folder.display());
        }
    }
    Ok(folder)
}

/// Makes the lock file at `path` and holds it. Fails while another program
/// (or another part of this one) holds it. The system lets go of it when the
/// file is closed, also when the program that held it is gone.
#[cfg(unix)]
fn hold(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    // SAFETY: a lock on a file this function just opened; no memory is touched.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(file)
}

/// As above: on Windows a file opened for nobody else to share cannot be
/// opened a second time.
#[cfg(windows)]
fn hold(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .share_mode(0)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
fn hold(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_is_held_once_and_let_go_when_it_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("run.lock");
        let held = hold(&path).unwrap();
        assert!(hold(&path).is_err());
        drop(held);
        assert!(hold(&path).is_ok());
    }

    /// What a crash leaves: a copy with a lock that nobody holds.
    #[test]
    fn a_copy_nobody_holds_is_swept_and_one_in_use_is_not() {
        let id = format!("test-{}", ulid::Ulid::generate());
        let copies = private_folder(&std::env::temp_dir()).unwrap().join(&id);
        let copy = |name: &str| {
            let run = copies.join(name);
            std::fs::create_dir_all(run.join("memory")).unwrap();
            std::fs::write(run.join("memory").join("transcript.json"), "said").unwrap();
            run
        };
        let (left, live) = (copy("left"), copy("live"));
        std::fs::write(lock_of(&left), "").unwrap();
        let held = hold(&lock_of(&live)).unwrap();
        sweep(&id);
        assert!(!left.exists() && !lock_of(&left).exists());
        assert!(live.join("memory").join("transcript.json").exists());
        // and once it is let go, the next sweep takes it
        drop(held);
        sweep(&id);
        assert!(!live.exists());
        assert!(!copies.exists(), "the last copy takes the folder with it");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_other_accounts_can_enter_is_closed_before_it_is_used() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let folder = private_folder(tmp.path()).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&folder), 0o700);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(private_folder(tmp.path()).unwrap(), folder);
        assert_eq!(mode(&folder), 0o700);
        // a link under that name is never followed
        std::fs::remove_dir(&folder).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
        assert!(private_folder(tmp.path()).is_err());
    }
}
