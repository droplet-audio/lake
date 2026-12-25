//! The library folder: `~/Lake` by default. Files are the truth.
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use walkdir::WalkDir;

use crate::config::Config;
use crate::memory::Memory;
use crate::transcript::Transcript;
use crate::vault::{Key, Vault, VaultError};

pub const CONFIG_FILE: &str = "lake.toml";
pub const INDEX_FILE: &str = "lake.sqlite";
pub const MEMORY_JSON: &str = "memory.json";
pub const TRANSCRIPT_JSON: &str = "transcript.json";
pub const MEMORY_MD: &str = "memory.md";
pub const PEAKS_JSON: &str = "peaks.json";
pub const HOOK_EVENTS: &[&str] = &["on-import", "on-transcript", "on-memory", "on-export"];
/// The newest library format this Lake reads and writes (`[library] format`
/// in `lake.toml`): that of a protected library (docs/VAULT.md), which a
/// Lake that knows only format 1 must not open.
pub const FORMAT: u32 = 2;
/// The format of a library that is not protected. A new library is one, and
/// stays readable by every Lake that read it before.
pub const FORMAT_PLAIN: u32 = 1;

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

/// Why a library was not opened: its settings say it is a protected one, and
/// the file that says how it is locked is not there. Nothing was touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingVault {
    pub root: PathBuf,
}

impl std::fmt::Display for MissingVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The library at {} is a protected one, but its {} is missing. Put the file back \
             (from a backup of the library folder) to open it. Nothing in the library was \
             changed.",
            self.root.display(),
            crate::vault::VAULT_FILE
        )
    }
}

impl std::error::Error for MissingVault {}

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
        let format = written_format(&root);
        if let Some(format) = format.filter(|f| *f > FORMAT as i64) {
            return Err(NewerLibrary { root, format }.into());
        }
        // a protected library without the file that says how it is locked:
        // opened as a plain one, its locked files would read as rubbish and
        // new ones would be written plain among them
        if format.is_some_and(|f| f > FORMAT_PLAIN as i64)
            && !root.join(crate::vault::VAULT_FILE).exists()
        {
            return Err(MissingVault { root }.into());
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
        // a protected library (docs/VAULT.md) is locked until `unlock`
        if let Some(vault) = lib.vault()? {
            crate::vault::open::protect(&lib.root, vault.lock()?);
            // readable copies of its memories that a crash left behind
            crate::working::sweep(&vault.id);
        }
        Ok(lib)
    }

    /// `vault.json` of a protected library, `None` for a plain one.
    pub fn vault(&self) -> Result<Option<Vault>> {
        Vault::load(&self.root).with_context(|| format!("open {}", self.root.display()))
    }

    /// Whether this library's files are locked with a key (docs/VAULT.md).
    pub fn is_protected(&self) -> bool {
        crate::vault::open::is_protected(&self.root)
    }

    /// Whether this program can read this library now: always for a plain
    /// one, after `unlock` for a protected one.
    pub fn is_unlocked(&self) -> bool {
        !self.is_protected() || crate::vault::open::is_unlocked(&self.root)
    }

    /// Lets this program read a protected library, until `lock` or its end.
    pub fn unlock(&self, key: Key) -> Result<()> {
        Ok(crate::vault::open::unlock(&self.root, key)?)
    }

    /// Forgets the key given to `unlock`.
    pub fn lock(&self) {
        crate::vault::open::lock(&self.root)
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
        let text = read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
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
        let text = read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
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

/// Where a file is written before it takes the place of `path`.
pub(crate) fn beside(path: &Path) -> PathBuf {
    path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("new")
    ))
}

/// Writes a file whole or not at all. In a protected library, what is made
/// from a recording is locked on the way (`vault::open`), and refused while
/// the library is locked; everywhere else the bytes are written as given.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let locked;
    let data = match crate::vault::open::lock_for(path)
        .with_context(|| format!("write {}", path.display()))?
    {
        Some(lock) => {
            locked = lock
                .seal(data)
                .with_context(|| format!("lock {}", path.display()))?;
            &locked[..]
        }
        None => data,
    };
    let tmp = beside(path);
    std::fs::write(&tmp, data).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}

/// [`write_atomic`] for what must not be lost, such as the copy of a clip
/// that is then removed from a Droplet: the file is flushed to the disk
/// before it gets its name, the folder after, and then it is read back from
/// the disk and compared with `data`. A locked file is read back through its
/// key, so what is proven is that the content can be had again.
pub fn write_durable(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let lock =
        crate::vault::open::lock_for(path).with_context(|| format!("write {}", path.display()))?;
    let locked;
    let bytes = match &lock {
        Some(lock) => {
            locked = lock
                .seal(data)
                .with_context(|| format!("lock {}", path.display()))?;
            &locked[..]
        }
        None => data,
    };
    let tmp = beside(path);
    {
        let mut f =
            std::fs::File::create(&tmp).with_context(|| format!("write {}", tmp.display()))?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .with_context(|| format!("write {}", tmp.display()))?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    if let Some(dir) = path.parent() {
        lake_audio::droplet::sync_dir(dir).with_context(|| format!("flush {}", dir.display()))?;
    }
    let back = read(path).with_context(|| format!("read back {}", path.display()))?;
    if back != data {
        anyhow::bail!(
            "{}: what the disk holds differs from what was written",
            path.display()
        );
    }
    Ok(())
}

/// A take on its way into a protected library: locked 64 KiB at a time as
/// the recorder hands it over, so that what is on the disk at any moment,
/// and what a crash leaves there, is a locked file.
struct LockedTake(crate::vault::Sealing<std::fs::File>);

impl std::io::Write for LockedTake {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl lake_audio::capture::TakeSink for LockedTake {
    fn finish(self: Box<Self>) -> std::io::Result<()> {
        self.0.finish()?.sync_all()
    }
}

/// Where a recording being made into `path` is written, when that is not
/// the file itself: in a protected library, a writer that locks it on the
/// way (the file is made here, and the library must be unlocked). `None`
/// everywhere else: the recorder writes the file as it always did. A take
/// that went through the writer is ended with [`finish_take`].
pub fn take_sink(path: &Path) -> Result<Option<Box<dyn lake_audio::capture::TakeSink>>> {
    let Some(lock) =
        crate::vault::open::lock_for(path).with_context(|| format!("write {}", path.display()))?
    else {
        return Ok(None);
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let file = std::fs::File::create(path).with_context(|| format!("create {}", path.display()))?;
    let sealing = lock
        .sealing(file)
        .with_context(|| format!("lock {}", path.display()))?;
    Ok(Some(Box::new(LockedTake(sealing))))
}

/// Starts recording into `path`: into the file itself, or in a protected
/// library through [`take_sink`]. A locked take that does not start leaves
/// no file. Stop the recorder, then end the take with [`finish_take`].
pub fn start_take(
    input: lake_audio::capture::PreparedInput,
    path: &Path,
) -> Result<lake_audio::capture::Recorder> {
    use lake_audio::capture::Recorder;
    match take_sink(path)? {
        None => Recorder::start_with(input, path),
        Some(sink) => Recorder::start_into(input, path, sink).inspect_err(|_| {
            let _ = std::fs::remove_file(path);
        }),
    }
}

/// Ends a take recorded through [`take_sink`], whose WAV header could not
/// be given its sizes while it was written. Everything the file holds is
/// read back (after a crash or a power cut, every locked piece that is
/// whole: at most the last 64 KiB of sound are gone), the sizes are set and
/// the take is written again, locked, with [`write_durable`]. Returns the
/// frames it holds: 0 when nothing was recorded, and then the file is left
/// as it is. A plain file is not a take of that kind: `None`, untouched.
/// A take that cannot be read at a place before its last piece (a damaged
/// disk, a changed file) is an error and is left as it is too: what comes
/// after that place is not thrown away.
pub fn finish_take(path: &Path) -> Result<Option<u64>> {
    use std::io::Read;
    // a locked file's pieces: 64 KiB of content, 16 bytes of seal each
    const PIECE: u64 = 64 * 1024;
    const SEALED_PIECE: u64 = PIECE + 16;
    // more than the text at the head of a locked file (about 1.7 KB)
    const HEAD: u64 = 8 * 1024;
    let named = || format!("finish {}", path.display());
    let on_disk = std::fs::metadata(path).with_context(named)?.len();
    let (mut source, locked) = open_either(path).with_context(named)?;
    if !locked {
        return Ok(None);
    }
    let mut wav = Vec::new();
    // a take cut short ends in an error: what was read before it is the take
    let cut_short = match source.read_to_end(&mut wav) {
        Ok(_) => false,
        Err(e) => {
            let whole = wav.len() as u64 / PIECE * SEALED_PIECE;
            if on_disk > whole + SEALED_PIECE + HEAD {
                return Err(e)
                    .context("it cannot be read before its end, and is left as it is")
                    .with_context(named);
            }
            true
        }
    };
    drop(source);
    if wav.is_empty() {
        return Ok(Some(0));
    }
    let (frames, changed) = lake_audio::capture::close_streamed(&mut wav).with_context(named)?;
    if frames > 0 && (changed || cut_short) {
        write_durable(path, &wav).with_context(named)?;
    }
    Ok(Some(frames))
}

/// [`append`], flushed to the disk before it returns. A locked file is
/// written again whole with [`write_durable`].
pub fn append_durable(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let lock =
        crate::vault::open::lock_for(path).with_context(|| format!("write {}", path.display()))?;
    if lock.is_none() {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("open {}", path.display()))?;
        f.write_all(data)
            .and_then(|_| f.sync_all())
            .with_context(|| format!("write {}", path.display()))?;
        if let Some(dir) = path.parent() {
            lake_audio::droplet::sync_dir(dir)
                .with_context(|| format!("flush {}", dir.display()))?;
        }
        return Ok(());
    }
    let mut all = match read(path) {
        Ok(all) => all,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    all.extend_from_slice(data);
    write_durable(path, &all)
}

fn refused(path: &Path, e: VaultError) -> std::io::Error {
    let kind = match e {
        VaultError::Locked => std::io::ErrorKind::PermissionDenied,
        VaultError::Io(e) => return e,
        _ => std::io::ErrorKind::InvalidData,
    };
    std::io::Error::new(kind, format!("{}: {e}", path.display()))
}

/// The content of a file, as `std::fs::read` gives it for a plain one. A
/// locked file (docs/VAULT.md) is opened with its library's key, and refused
/// with `PermissionDenied` while that library is locked.
pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let bytes = std::fs::read(path)?;
    if !crate::vault::is_sealed(&bytes) {
        return Ok(bytes);
    }
    crate::vault::open::key_for(path)
        .and_then(|key| key.open(&bytes))
        .map_err(|e| refused(path, e))
}

/// [`read`], for a file that holds text.
pub fn read_to_string(path: &Path) -> std::io::Result<String> {
    String::from_utf8(read(path)?).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} is not text", path.display()),
        )
    })
}

/// A file opened for reading its content from any place in it: the file
/// itself, or for a locked one a reader that unlocks the piece asked for.
pub fn open(path: &Path) -> std::io::Result<Box<dyn lake_audio::Source>> {
    Ok(open_either(path)?.0)
}

/// [`open`], and whether the file is a locked one.
fn open_either(path: &Path) -> std::io::Result<(Box<dyn lake_audio::Source>, bool)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let mut start = [0u8; crate::vault::SEALED_START.len()];
    let mut n = 0;
    while n < start.len() {
        match file.read(&mut start[n..])? {
            0 => break,
            got => n += got,
        }
    }
    file.seek(SeekFrom::Start(0))?;
    if !crate::vault::is_sealed(&start[..n]) {
        return Ok((Box::new(file), false));
    }
    let opened = crate::vault::open::key_for(path)
        .and_then(|key| key.opened(std::io::BufReader::new(file)))
        .map_err(|e| refused(path, e))?;
    Ok((Box::new(opened), true))
}

/// Adds `data` to the end of a file, making it if it is not there. A locked
/// file is written again whole, since nothing can be added to one.
pub fn append(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let lock =
        crate::vault::open::lock_for(path).with_context(|| format!("write {}", path.display()))?;
    if lock.is_none() {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("open {}", path.display()))?;
        return f
            .write_all(data)
            .with_context(|| format!("write {}", path.display()));
    }
    let mut all = match read(path) {
        Ok(all) => all,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    all.extend_from_slice(data);
    write_atomic(path, &all)
}

/// Copies a file. Between plain places this is `std::fs::copy`. A locked
/// file is read through its key, and a copy into a protected library is
/// locked as it is written, so a recording is never plain where it was not
/// before. Returns the number of bytes of content copied.
pub fn copy(from: &Path, to: &Path) -> Result<u64> {
    use std::io::Write;
    let named = || format!("copy {} to {}", from.display(), to.display());
    let lock = crate::vault::open::lock_for(to).with_context(named)?;
    let (mut source, locked) = open_either(from).with_context(named)?;
    if lock.is_none() && !locked {
        drop(source);
        return std::fs::copy(from, to).with_context(named);
    }
    let tmp = beside(to);
    let written = (|| -> Result<u64> {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        let n = match &lock {
            Some(lock) => {
                let mut sealing = lock.sealing(&mut out)?;
                let n = std::io::copy(&mut source, &mut sealing)?;
                sealing.finish()?;
                n
            }
            None => std::io::copy(&mut source, &mut out)?,
        };
        out.flush()?;
        Ok(n)
    })();
    match written {
        Ok(n) => {
            std::fs::rename(&tmp, to).with_context(|| format!("rename to {}", to.display()))?;
            Ok(n)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e).with_context(named)
        }
    }
}

/// Decodes a recording kept in a library, or anywhere else.
pub fn decode(path: &Path) -> Result<lake_audio::Audio> {
    let source = open(path).with_context(|| format!("open {}", path.display()))?;
    lake_audio::decode_source(source, path)
}

/// SHA-256 of a file's content, read in pieces (a recording can be
/// gigabytes). For a locked file it is the hash of what is locked in it, so
/// a recording has one hash whether its library is protected or not.
pub fn sha256_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = open(path).with_context(|| format!("open {}", path.display()))?;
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
    fn a_durable_write_is_the_bytes_given_and_a_durable_append_adds_to_them() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("1_1.drp");
        write_durable(&path, b"a clip").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"a clip");
        write_durable(&path, b"another").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"another");
        let ledger = tmp.path().join("synced.txt");
        append_durable(&ledger, b"1 1\n").unwrap();
        append_durable(&ledger, b"2 2\n").unwrap();
        assert_eq!(std::fs::read(&ledger).unwrap(), b"1 1\n2 2\n");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 2);
        // a folder that is not there is an error, not a file somewhere else
        assert!(write_durable(&tmp.path().join("none").join("x.drp"), b"x").is_err());
    }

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

    /// A protected, unlocked library in `tmp`, as a later step's "protect"
    /// will leave one.
    fn protected(tmp: &Path) -> (Library, Key) {
        let root = tmp.join("Lake");
        Library::open_or_create(&root).unwrap();
        let key = Key::generate();
        Vault::new(&key).save(&root).unwrap();
        let lib = Library::open_or_create(&root).unwrap();
        lib.unlock(key.clone()).unwrap();
        (lib, key)
    }

    fn sealed_on_disk(p: &Path) -> bool {
        crate::vault::is_sealed(&std::fs::read(p).unwrap())
    }

    #[test]
    fn a_file_is_locked_where_recordings_live_and_plain_everywhere_else() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, key) = protected(tmp.path());
        let note = lib.root.join("notes").join("Ideas.md");
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        write_atomic(&note, b"call Anna").unwrap();
        assert!(sealed_on_disk(&note));
        assert_eq!(
            key.open(&std::fs::read(&note).unwrap()).unwrap(),
            b"call Anna"
        );
        assert_eq!(read(&note).unwrap(), b"call Anna");
        assert_eq!(read_to_string(&note).unwrap(), "call Anna");
        assert!(!beside(&note).exists(), "no half-written file is left");

        // settings stay readable without the key, and so does everything
        // outside the library
        let rule = lib.root.join("rules").join("mine.toml");
        std::fs::create_dir_all(rule.parent().unwrap()).unwrap();
        write_atomic(&rule, b"[rule]").unwrap();
        assert_eq!(std::fs::read(&rule).unwrap(), b"[rule]");
        assert!(!sealed_on_disk(&lib.config_path()));
        let outside = tmp.path().join("notes").join("Ideas.md");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        write_atomic(&outside, b"call Anna").unwrap();
        assert_eq!(std::fs::read(&outside).unwrap(), b"call Anna");

        // a plain file found where locked ones live (put there by hand, or
        // from before the library was protected) is still read
        let old = lib.root.join("notes").join("Old.md");
        std::fs::write(&old, "from before").unwrap();
        assert_eq!(read_to_string(&old).unwrap(), "from before");
        let none = lib.root.join("notes").join("None.md");
        assert_eq!(
            read(&none).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn lines_are_added_to_a_locked_file_as_to_a_plain_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _key) = protected(tmp.path());
        let locked = lib.root.join("searches.jsonl");
        let plain = tmp.path().join("plain.jsonl");
        for path in [&locked, &plain] {
            append(path, b"one\n").unwrap();
            append(path, b"two\n").unwrap();
            assert_eq!(read_to_string(path).unwrap(), "one\ntwo\n");
        }
        assert!(sealed_on_disk(&locked));
        assert_eq!(std::fs::read(&plain).unwrap(), b"one\ntwo\n");
    }

    #[test]
    fn a_copy_is_locked_on_the_way_in_and_plain_on_the_way_out() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, key) = protected(tmp.path());
        // 200 KB that never repeats: several of the pieces a file is locked in
        let sound: Vec<u8> = (0..200_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let outside = tmp.path().join("walk.flac");
        std::fs::write(&outside, &sound).unwrap();
        let dir = lib.root.join("memories").join("a");
        std::fs::create_dir_all(&dir).unwrap();

        let inside = dir.join("source.flac");
        assert_eq!(copy(&outside, &inside).unwrap(), sound.len() as u64);
        assert!(sealed_on_disk(&inside));
        assert!(key.open(&std::fs::read(&inside).unwrap()).unwrap() == sound);
        assert_eq!(sha256_file(&inside).unwrap(), sha256_bytes(&sound));
        assert_eq!(sha256_file(&outside).unwrap(), sha256_bytes(&sound));

        // any place in it, without the rest
        use std::io::{Read, Seek, SeekFrom};
        let mut f = open(&inside).unwrap();
        f.seek(SeekFrom::Start(150_000)).unwrap();
        let mut got = [0u8; 64];
        f.read_exact(&mut got).unwrap();
        assert_eq!(got, sound[150_000..150_064]);

        let out = tmp.path().join("export").join("walk.flac");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        copy(&inside, &out).unwrap();
        assert!(std::fs::read(&out).unwrap() == sound);

        // within the library it stays locked, as a file of its own
        let second = dir.join("copy.flac");
        copy(&inside, &second).unwrap();
        assert!(sealed_on_disk(&second));
        assert!(read(&second).unwrap() == sound);

        // a copy that cannot be made leaves nothing behind
        let nowhere = lib
            .root
            .join("memories")
            .join("missing")
            .join("source.flac");
        assert!(copy(&outside, &nowhere).is_err());
        let x = dir.join("x.flac");
        assert!(copy(&tmp.path().join("no-such.flac"), &x).is_err());
        assert!(!x.exists() && !beside(&x).exists());
    }

    #[test]
    fn a_locked_library_is_neither_read_nor_written() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, key) = protected(tmp.path());
        let note = lib.root.join("notes").join("Ideas.md");
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        write_atomic(&note, b"call Anna").unwrap();
        let on_disk = std::fs::read(&note).unwrap();

        lib.lock();
        assert_eq!(
            read(&note).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert!(open(&note).is_err());
        assert!(sha256_file(&note).is_err());
        // a write follows a read more often than not: one that could not
        // read must not write over what it could not see
        let refused = write_atomic(&note, b"written blind").unwrap_err();
        assert!(
            format!("{refused:#}").contains("this library is locked"),
            "{refused:#}"
        );
        assert!(append(&note, b"more").is_err());
        let new = lib.root.join("notes").join("New.md");
        assert!(copy(&lib.config_path(), &new).is_err());
        assert!(!new.exists());
        assert_eq!(std::fs::read(&note).unwrap(), on_disk);
        // settings are not locked
        lib.config().unwrap().save(&lib.config_path()).unwrap();

        lib.unlock(key).unwrap();
        assert_eq!(read(&note).unwrap(), b"call Anna");
    }

    #[test]
    fn a_library_whose_vault_json_cannot_be_trusted_does_not_open() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Lake");
        Library::open_or_create(&root).unwrap();
        std::fs::write(root.join(crate::vault::VAULT_FILE), r#"{"vault": 99}"#).unwrap();
        let e = Library::open_or_create(&root).unwrap_err();
        assert!(format!("{e:#}").contains("newer Lake"), "{e:#}");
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
            "[library]\nformat = 3\nvault = \"on\"\n\n[models]\nthreads = \"all\"\n",
        )
        .unwrap();
        let before = snapshot(&root);
        let e = Library::open_or_create(&root).unwrap_err();
        let newer = e.downcast_ref::<NewerLibrary>().expect("the reason");
        assert_eq!(newer.format, 3);
        let said = e.to_string();
        assert!(said.contains("newer Lake"), "{said}");
        assert!(
            said.contains("format 3") && said.contains("format 2"),
            "{said}"
        );
        assert!(said.contains("Update Lake"), "{said}");
        assert_eq!(snapshot(&root), before, "nothing made, nothing rewritten");
    }

    #[test]
    fn a_protected_library_without_its_vault_json_is_refused_and_left_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Lake");
        std::fs::create_dir_all(root.join("memories")).unwrap();
        std::fs::write(root.join(CONFIG_FILE), "[library]\nformat = 2\n").unwrap();
        let before = snapshot(&root);
        let e = Library::open_or_create(&root).unwrap_err();
        assert!(e.is::<MissingVault>(), "{e:#}");
        assert!(e.to_string().contains("vault.json is missing"), "{e}");
        assert_eq!(snapshot(&root), before, "nothing made, nothing rewritten");
    }

    #[test]
    fn a_library_in_this_format_or_naming_none_opens() {
        let tmp = tempfile::tempdir().unwrap();
        // made by this Lake
        let made = Library::open_or_create(tmp.path().join("made")).unwrap();
        assert_eq!(made.config().unwrap().library.format, FORMAT_PLAIN);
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
