//! Turning a library into a protected one, and back (docs/VAULT.md).
//!
//! Both ways go file by file, and a file is never changed where it lies. Its
//! other form is written beside it, read back from the disk and compared with
//! the original by SHA-256, and only then takes the original's place in one
//! rename. Stopped anywhere (a crash, the plug, a full disk), the library
//! holds some locked files and some plain ones, each of them whole, and
//! `vault.json` says which way it was going. The same call picks up where it
//! stopped, and the other call takes it back to where it started.
//!
//! No other program may be using the library meanwhile.
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use super::{open, Key, Lock, Vault, VaultError};
use crate::library::{self, Library};

/// `state` in `vault.json` while files are being locked: some are plain still.
pub const TURNING_ON: &str = "turning-on";
/// `state` in `vault.json` while files are being unlocked.
pub const TURNING_OFF: &str = "turning-off";

/// One more file looked at, for a line of progress.
#[derive(Debug, Clone, Copy)]
pub struct Step<'a> {
    pub done: usize,
    pub of: usize,
    pub path: &'a Path,
}

/// What a call did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Files given their other form by this call.
    pub changed: usize,
    /// Files that had it already: from a call that was stopped, or written
    /// by Lake since.
    pub already: usize,
    /// How much was read, in bytes of the plain files.
    pub bytes: u64,
    /// What was left as it is: links, and files locked by somebody else's
    /// key (age files that are not this library's).
    pub left: Vec<PathBuf>,
    /// Plain copies of this library's recordings that the app's player
    /// kept outside the library, removed by [`turn_on`].
    pub copies: usize,
}

/// Why a call ended early: `progress` said to stop. Everything done so far
/// stays done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "stopped; run it again to go on from here")
    }
}

impl std::error::Error for Stopped {}

/// Why [`turn_off`] did not finish: these locked files are the library's but
/// cannot be read to their end. They and `vault.json` are left as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damaged(pub Vec<PathBuf>);

impl std::fmt::Display for Damaged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} locked file(s) are damaged and were left as they are; the library stays \
             protected so that what can be read of them still can:",
            self.0.len()
        )?;
        for p in &self.0 {
            write!(f, "\n  {}", p.display())?;
        }
        Ok(())
    }
}

impl std::error::Error for Damaged {}

/// Makes `lib` a protected library locked with `key`, or goes on doing so.
/// `vault` describes the key and how it is got at (`Vault::new`, then a
/// passphrase); for a library that has a `vault.json` already, the one on
/// disk is kept. Asked of a library that is protected, it locks whatever
/// plain file it finds where locked files live.
///
/// `progress` is called after each file; `false` stops there with [`Stopped`].
///
/// Last, the plain copies the app's player made of this library's recordings
/// are removed from the app's cache folder: they would be the recordings in
/// the open, outside the library.
pub fn turn_on(
    lib: &Library,
    key: &Key,
    vault: Vault,
    progress: &mut dyn FnMut(&Step) -> bool,
) -> Result<Report> {
    let playback = crate::trash::playback_cache();
    turn_on_from(lib, key, vault, playback.as_deref(), progress)
}

/// [`turn_on`], with the folder the player's copies are in given.
pub fn turn_on_from(
    lib: &Library,
    key: &Key,
    vault: Vault,
    playback: Option<&Path>,
    progress: &mut dyn FnMut(&Step) -> bool,
) -> Result<Report> {
    let mut vault = match Vault::load(&lib.root)? {
        None => vault,
        Some(on_disk) if on_disk.lock != vault.lock => {
            bail!("this library is protected already, with another key")
        }
        Some(on_disk) if on_disk.state.as_deref() == Some(TURNING_OFF) => bail!(
            "protection of this library is being turned off and that was not finished; \
             finish it first"
        ),
        Some(on_disk) => on_disk,
    };
    let lock = vault.lock()?;
    if key.lock() != lock {
        return Err(VaultError::AnotherLibrary.into());
    }
    // before anything is written: a build that cannot lock the index, or
    // settings that cannot be read, stop it here
    if !crate::index::can_lock() {
        bail!(
            "this build of Lake cannot keep an index locked, so it cannot protect a library \
             (not yet on Windows)"
        );
    }
    let mut config = lib.config()?;

    // `vault.json` first: from here on a Lake that finds the library finds
    // it protected, and reads a file by how it begins
    vault.state = Some(TURNING_ON.into());
    vault.save(&lib.root)?;
    if config.library.format != library::FORMAT {
        config.library.format = library::FORMAT;
        config.save(&lib.config_path())?;
    }
    open::protect(&lib.root, lock.clone());
    open::unlock(&lib.root, key.clone())?;

    let (files, left) = open::sealed_files(&lib.root)?;
    let mut report = Report {
        left,
        ..Report::default()
    };
    let copies = copies_beside(&files);
    for (i, path) in files.iter().enumerate() {
        if copies.contains(path) && !path.exists() {
            // a copy left beside a file: locking that file wrote over it
        } else {
            match lock_in_place(path, key, &lock)
                .with_context(|| format!("lock {}", path.display()))?
            {
                Done::Changed(bytes) => {
                    report.changed += 1;
                    report.bytes += bytes;
                }
                Done::Already => report.already += 1,
                Done::NotOurs => report.left.push(path.clone()),
                Done::Damaged => unreachable!("only unlocking finds damage"),
            }
        }
        let step = Step {
            done: i + 1,
            of: files.len(),
            path,
        };
        if !progress(&step) {
            return Err(Stopped.into());
        }
    }
    crate::index::lock_file(&lib.index_path(), key)?;

    // nothing plain is left where locked files live
    let (files, _) = open::sealed_files(&lib.root)?;
    for path in &files {
        if !starts_locked(path)? {
            bail!(
                "{} is not locked: it was written while the library was being locked. \
                 Close everything that uses the library and run this again",
                path.display()
            );
        }
    }
    report.copies = remove_players_copies(lib, playback)?;
    vault.state = None;
    vault.save(&lib.root)?;
    Ok(report)
}

/// Removes the player's copy of every memory of `lib`, deleted ones too, and
/// says how many there were. A copy that cannot be removed is an error: it
/// is a recording left in the open.
fn remove_players_copies(lib: &Library, playback: Option<&Path>) -> Result<usize> {
    let mut folders = lib.memory_dirs();
    if let Ok(trash) = std::fs::read_dir(lib.root.join("trash")) {
        folders.extend(trash.filter_map(|e| e.ok()).map(|e| e.path()));
    }
    let mut removed = 0;
    let mut failed = Vec::new();
    for folder in folders {
        let Ok(id) = Library::id_from_dir(&folder) else {
            continue;
        };
        crate::trash::remove_playback(
            &id,
            playback,
            &mut |copy| match std::fs::remove_file(copy) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => failed.push(format!("{}: {e}", copy.display())),
            },
        );
    }
    if !failed.is_empty() {
        bail!(
            "the library is locked, but these plain copies of its recordings could not be \
             removed. Remove them and run this again:\n  {}",
            failed.join("\n  ")
        );
    }
    Ok(removed)
}

/// Makes `lib` a plain library again: every locked file unlocked, the index
/// plain, `vault.json` gone. Also the way back from a [`turn_on`] that was
/// stopped. A locked file that cannot be read to its end stops it from
/// finishing ([`Damaged`]); everything else is unlocked first.
pub fn turn_off(
    lib: &Library,
    key: &Key,
    progress: &mut dyn FnMut(&Step) -> bool,
) -> Result<Report> {
    let mut vault = Vault::load(&lib.root)?.ok_or(VaultError::NotProtected)?;
    if key.lock() != vault.lock()? {
        return Err(VaultError::AnotherLibrary.into());
    }
    let mut config = lib.config()?;
    vault.state = Some(TURNING_OFF.into());
    vault.save(&lib.root)?;

    let (files, left) = open::sealed_files(&lib.root)?;
    let mut report = Report {
        left,
        ..Report::default()
    };
    let mut damaged = Vec::new();
    let copies = copies_beside(&files);
    for (i, path) in files.iter().enumerate() {
        if copies.contains(path) && !path.exists() {
            // a copy left beside a file: unlocking that file wrote over it
        } else {
            match unlock_in_place(path, key)
                .with_context(|| format!("unlock {}", path.display()))?
            {
                Done::Changed(bytes) => {
                    report.changed += 1;
                    report.bytes += bytes;
                }
                Done::Already => report.already += 1,
                Done::NotOurs => report.left.push(path.clone()),
                // the half-made locked copy of the file it is beside, which
                // is whole and comes before it: nothing is lost with it
                Done::Damaged if copies.contains(path) => std::fs::remove_file(path)
                    .with_context(|| format!("remove {}", path.display()))?,
                Done::Damaged => damaged.push(path.clone()),
            }
        }
        let step = Step {
            done: i + 1,
            of: files.len(),
            path,
        };
        if !progress(&step) {
            return Err(Stopped.into());
        }
    }
    if !damaged.is_empty() {
        return Err(Damaged(damaged).into());
    }
    crate::index::unlock_file(&lib.index_path(), key)?;

    // nothing of this library's is locked any more
    let (files, _) = open::sealed_files(&lib.root)?;
    for path in &files {
        if starts_locked(path)? && !report.left.contains(path) {
            bail!(
                "{} is locked: it was written while the library was being unlocked. \
                 Close everything that uses the library and run this again",
                path.display()
            );
        }
    }
    // the settings first: a library that says it is plain is plain by now,
    // and one that says it is protected always has its `vault.json`
    if config.library.format != library::FORMAT_PLAIN {
        config.library.format = library::FORMAT_PLAIN;
        config.save(&lib.config_path())?;
    }
    let vault_json = lib.root.join(super::VAULT_FILE);
    std::fs::remove_file(&vault_json)
        .with_context(|| format!("remove {}", vault_json.display()))?;
    open::forget(&lib.root);
    Ok(report)
}

/// Reads every locked file of an unlocked protected library to its end,
/// which only a whole file locked with this library's key lets itself be.
/// Nothing is changed. The answer counts them in `already`; a plain file
/// where locked ones live, a damaged one or one that is not the library's is
/// an error that names it.
pub fn check(lib: &Library, key: &Key, progress: &mut dyn FnMut(&Step) -> bool) -> Result<Report> {
    let (files, left) = open::sealed_files(&lib.root)?;
    let mut report = Report {
        left,
        ..Report::default()
    };
    let mut buf = vec![0u8; 1 << 16];
    for (i, path) in files.iter().enumerate() {
        if !starts_locked(path)? {
            bail!("{} is not locked", path.display());
        }
        let mut plain = key
            .opened(BufReader::new(File::open(path)?))
            .with_context(|| format!("open {}", path.display()))?;
        loop {
            let n = plain
                .read(&mut buf)
                .with_context(|| format!("{} is damaged", path.display()))?;
            if n == 0 {
                break;
            }
            report.bytes += n as u64;
        }
        report.already += 1;
        let step = Step {
            done: i + 1,
            of: files.len(),
            path,
        };
        if !progress(&step) {
            return Err(Stopped.into());
        }
    }
    Ok(report)
}

enum Done {
    /// With the plain size of the file.
    Changed(u64),
    Already,
    NotOurs,
    Damaged,
}

/// Where the new copy of each of `files` is written before it takes the
/// file's place (`library::beside`). A Lake that was stopped while it wrote
/// one leaves it there, half made, and the walk finds it as a file of its
/// own after the file it belongs to.
fn copies_beside(files: &[PathBuf]) -> std::collections::HashSet<PathBuf> {
    files.iter().map(|f| library::beside(f)).collect()
}

/// Whether the file at `path` begins as a locked file does.
fn starts_locked(path: &Path) -> Result<bool> {
    let mut start = Vec::with_capacity(super::SEALED_START.len());
    File::open(path)
        .with_context(|| format!("open {}", path.display()))?
        .take(super::SEALED_START.len() as u64)
        .read_to_end(&mut start)?;
    Ok(super::is_sealed(&start))
}

/// What tells a file that was written to since it was looked at.
fn seen(path: &Path) -> std::io::Result<(u64, Option<std::time::SystemTime>)> {
    let meta = std::fs::metadata(path)?;
    Ok((meta.len(), meta.modified().ok()))
}

/// Puts `new` in the place of `path`, with the rights and the time of last
/// change `path` has, unless `path` was written to since `before`.
fn replace(path: &Path, new: &Path, before: (u64, Option<std::time::SystemTime>)) -> Result<()> {
    let meta = std::fs::metadata(path)?;
    if (meta.len(), meta.modified().ok()) != before {
        let _ = std::fs::remove_file(new);
        bail!("it was written to meanwhile: close everything that uses the library");
    }
    std::fs::set_permissions(new, meta.permissions())?;
    if let Some(at) = before.1 {
        File::options().write(true).open(new)?.set_modified(at)?;
    }
    std::fs::rename(new, path)?;
    Ok(())
}

/// Copies all of `from` into `to` and gives the SHA-256 and the length of
/// what went through.
fn pour(from: &mut dyn Read, to: &mut dyn Write) -> std::io::Result<([u8; 32], u64)> {
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut len = 0u64;
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        to.write_all(&buf[..n])?;
        len += n as u64;
    }
    Ok((hash.finalize().into(), len))
}

fn lock_in_place(path: &Path, key: &Key, lock: &Lock) -> Result<Done> {
    if starts_locked(path)? {
        // locked, but is it ours to open?
        return Ok(match key.opened(BufReader::new(File::open(path)?)) {
            Ok(_) => Done::Already,
            Err(VaultError::CannotOpen) => Done::NotOurs,
            Err(e) => return Err(e.into()),
        });
    }
    let before = seen(path)?;
    let new = library::beside(path);
    let made = (|| -> Result<([u8; 32], u64)> {
        let mut plain = File::open(path)?;
        let mut locked = lock.sealing(BufWriter::new(File::create(&new)?))?;
        let poured = pour(&mut plain, &mut locked)?;
        let file = locked.finish()?.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        Ok(poured)
    })();
    let (hash, len) = match made {
        Ok(poured) => poured,
        Err(e) => {
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
    };
    // the copy as the disk gives it back, opened with the key
    let read_back = (|| -> Result<([u8; 32], u64)> {
        let mut plain = key.opened(BufReader::new(File::open(&new)?))?;
        Ok(pour(&mut plain, &mut std::io::sink())?)
    })();
    match read_back {
        Ok(back) if back == (hash, len) => {}
        Ok(_) => {
            let _ = std::fs::remove_file(&new);
            bail!("its locked copy does not read back the same; the file was left as it is");
        }
        Err(e) => {
            let _ = std::fs::remove_file(&new);
            return Err(e.context("its locked copy does not open; the file was left as it is"));
        }
    }
    replace(path, &new, before)?;
    Ok(Done::Changed(len))
}

fn unlock_in_place(path: &Path, key: &Key) -> Result<Done> {
    if !starts_locked(path)? {
        return Ok(Done::Already);
    }
    let before = seen(path)?;
    let mut plain = match key.opened(BufReader::new(File::open(path)?)) {
        Ok(plain) => plain,
        Err(VaultError::CannotOpen) => return Ok(Done::NotOurs),
        Err(e) => return Err(e.into()),
    };
    let new = library::beside(path);
    let mut out = BufWriter::new(File::create(&new)?);
    // a locked file gives its content only as far as it is whole
    let (hash, len) = match pour(&mut plain, &mut out) {
        Ok(poured) => poured,
        Err(e) => {
            drop(out);
            let _ = std::fs::remove_file(&new);
            return if e.kind() == std::io::ErrorKind::InvalidData
                || e.kind() == std::io::ErrorKind::UnexpectedEof
            {
                Ok(Done::Damaged)
            } else {
                Err(e.into())
            };
        }
    };
    // the original is let go of before it is replaced
    drop(plain);
    let synced = out
        .into_inner()
        .map_err(|e| e.into_error())
        .and_then(|file| file.sync_all());
    if let Err(e) = synced {
        let _ = std::fs::remove_file(&new);
        return Err(e.into());
    }
    // the copy as the disk gives it back
    let read_back = File::open(&new).and_then(|mut f| pour(&mut f, &mut std::io::sink()));
    match read_back {
        Ok(back) if back == (hash, len) => {}
        Ok(_) => {
            let _ = std::fs::remove_file(&new);
            bail!("its plain copy does not read back the same; the file was left as it is");
        }
        Err(e) => {
            let _ = std::fs::remove_file(&new);
            return Err(e.into());
        }
    }
    replace(path, &new, before)?;
    Ok(Done::Changed(len))
}

#[cfg(test)]
mod tests {
    /// The rest is tested in `tests/protected.rs`, on builds that can lock.
    #[cfg(windows)]
    #[test]
    fn a_build_that_cannot_lock_an_index_does_not_start() {
        use super::*;
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let note = lib.root.join("notes").join("Ideas.md");
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        std::fs::write(&note, "call Anna").unwrap();
        let settings = std::fs::read(lib.config_path()).unwrap();
        let key = Key::generate();
        let refused = turn_on(&lib, &key, Vault::new(&key), &mut |_| true).unwrap_err();
        assert!(
            format!("{refused:#}").contains("not yet on Windows"),
            "{refused:#}"
        );
        assert!(!lib.root.join(crate::vault::VAULT_FILE).exists());
        assert_eq!(std::fs::read(&note).unwrap(), b"call Anna");
        assert_eq!(std::fs::read(lib.config_path()).unwrap(), settings);
        assert!(!open::is_protected(&lib.root));
    }
}
