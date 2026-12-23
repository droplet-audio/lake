//! SQLite index over the library: a cache that `reindex` can rebuild.
use std::path::{Path, PathBuf};

use age::secrecy::zeroize::Zeroizing;
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::engines::Embedder;
use crate::library::Library;
use crate::memory::Memory;
use crate::search::{self, Moment};
use crate::transcript::Transcript;
use crate::vault::Key;

pub struct Index {
    pub(crate) conn: Connection,
}

/// What a list needs, without opening files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySummary {
    pub id: String,
    pub dir: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub when: String,
    pub duration_ms: u64,
    pub title: String,
    /// Label ids, in `labels::LABELS` order.
    pub labels: Vec<String>,
    pub tags: Vec<String>,
    pub people: Vec<String>,
    pub summary: Option<String>,
    pub language: Option<String>,
    pub source_kind: String,
    pub source_name: Option<String>,
    pub status: String,
    /// The services that wrote something a rule added to it: "claude", "chatgpt".
    #[serde(default)]
    pub added_by: Vec<String>,
}

/// One memory a search found, with the moment in it that fits best.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub id: String,
    /// Lower is better (minus the moment's `score`).
    pub rank: f64,
    /// The best moment: its words (`snippet`), where it is in the recording
    /// and who said it.
    #[serde(flatten)]
    pub moment: Moment,
    /// Other moments of this memory that fit, best first.
    #[serde(default)]
    pub more: Vec<Moment>,
}

/// One change a person made to what Lake decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correction {
    pub field: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS memories (
    id TEXT PRIMARY KEY,
    dir TEXT NOT NULL,
    created_at TEXT NOT NULL,
    started_at TEXT,
    whenat TEXT NOT NULL,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    title TEXT NOT NULL DEFAULT '',
    category TEXT,
    labels TEXT NOT NULL DEFAULT '[]',
    tags TEXT NOT NULL DEFAULT '[]',
    people TEXT NOT NULL DEFAULT '[]',
    summary TEXT,
    language TEXT,
    source_kind TEXT NOT NULL DEFAULT 'file',
    source_name TEXT,
    status TEXT NOT NULL DEFAULT 'done'
);
CREATE INDEX IF NOT EXISTS memories_when ON memories(whenat);
CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(id UNINDEXED, title, body, tokenize='unicode61 remove_diacritics 2');
CREATE TABLE IF NOT EXISTS corrections (
    seq INTEGER PRIMARY KEY,
    memory_id TEXT NOT NULL,
    field TEXT NOT NULL,
    old TEXT,
    new TEXT,
    at TEXT NOT NULL
);
"#;

/// How many results the app lists for a search.
pub const LISTED: usize = 50;

/// How a plain SQLite file starts. A locked one starts with 16 random bytes.
const PLAIN_START: &[u8; 16] = b"SQLite format 3\0";
/// What the key of a locked index is made for (`Key::derived`). Another text
/// here is another key: an index locked under this one would not open.
const INDEX_KEY: &str = "lake index 1";
/// How much of a locked index one connection may keep unlocked in memory, in
/// KiB. A plain index is kept in memory by the system for free; a locked one
/// has to be unlocked page by page, and searching one with SQLite's usual
/// 2 MB took about twice as long as searching a plain index. Memory is taken
/// only as pages are read, so a small index stays small.
const LOCKED_CACHE_KIB: u32 = 256 * 1024;

/// `Some(true)` for a plain SQLite file, `Some(false)` for any other file
/// with something in it, `None` when there is nothing to tell from.
fn starts_plain(path: &Path) -> Result<Option<bool>> {
    use std::io::Read;
    let mut start = Vec::with_capacity(PLAIN_START.len());
    match std::fs::File::open(path) {
        Ok(f) => f.take(PLAIN_START.len() as u64).read_to_end(&mut start)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("open {}", path.display())),
    };
    Ok((!start.is_empty()).then(|| start == PLAIN_START))
}

/// Whether this build of Lake can keep an index locked: whether its SQLite
/// is SQLCipher. Plain SQLite takes a key without a word and goes on
/// writing a plain file, so everything that locks asks this first.
pub fn can_lock() -> bool {
    Connection::open_in_memory()
        .and_then(|conn| {
            conn.query_row("PRAGMA cipher_version", [], |r| r.get::<_, String>(0))
                .optional()
        })
        .is_ok_and(|version| version.is_some())
}

fn must_lock() -> Result<()> {
    if !can_lock() {
        bail!(
            "this build of Lake cannot keep an index locked, so it cannot open or make a \
             protected library (not yet on Windows)"
        );
    }
    Ok(())
}

/// Gives `conn` the key its file is, or is to be, locked with. Must come
/// before anything else is asked of the connection.
fn give_key(conn: &Connection, key: &Key) -> Result<()> {
    must_lock()?;
    // a key that does not fit is told to the caller, as an error; SQLCipher
    // would also write its own lines about it to the terminal
    conn.execute_batch("PRAGMA cipher_log_level = NONE;")?;
    conn.execute_batch(&format!("PRAGMA key = {};", key_text(key).as_str()))?;
    Ok(())
}

/// The index key as SQL: 32 bytes used as they are, not a passphrase.
fn key_text(key: &Key) -> Zeroizing<String> {
    let bytes = key.derived(INDEX_KEY);
    Zeroizing::new(format!("\"x'{}'\"", hex::encode(&bytes[..])))
}

/// The files SQLite keeps beside `path` while it is open.
fn beside(path: &Path) -> [PathBuf; 2] {
    ["-wal", "-shm"].map(|end| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        PathBuf::from(name)
    })
}

/// Rewrites the plain index at `path` as one locked with the library's key,
/// with every row it had. Nothing to do when it is locked already or not
/// there. No other program may have the index open.
pub fn lock_file(path: &Path, key: &Key) -> Result<()> {
    rewrite(path, key, true)
}

/// The other way: the locked index at `path` as a plain one.
pub fn unlock_file(path: &Path, key: &Key) -> Result<()> {
    rewrite(path, key, false)
}

fn rewrite(path: &Path, key: &Key, lock: bool) -> Result<()> {
    must_lock()?;
    match starts_plain(path)? {
        None => return Ok(()),
        Some(plain) if plain != lock => {
            // already as asked; say so only if it opens
            let conn = Connection::open(path)?;
            if lock {
                give_key(&conn, key)?;
            }
            return readable(&conn, path);
        }
        Some(_) => {}
    }
    let new = {
        let mut name = path.as_os_str().to_owned();
        name.push(".new");
        PathBuf::from(name)
    };
    for old in std::iter::once(new.clone()).chain(beside(&new)) {
        match std::fs::remove_file(&old) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("remove {}", old.display()))
            }
            _ => {}
        }
    }
    let from = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
    if !lock {
        give_key(&from, key)?;
    }
    from.execute_batch("PRAGMA busy_timeout=5000;")?;
    readable(&from, path)?;
    // everything into the one file, and nobody else in it from here on
    from.execute_batch("PRAGMA locking_mode=EXCLUSIVE;")?;
    let busy: i64 = from
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .with_context(|| format!("{} is in use by another program", path.display()))?;
    if busy != 0 {
        bail!("{} is in use by another program", path.display());
    }
    let to_key = if lock {
        key_text(key)
    } else {
        Zeroizing::new("''".to_string())
    };
    from.execute(
        &format!("ATTACH DATABASE ?1 AS other KEY {}", to_key.as_str()),
        params![new.to_string_lossy()],
    )?;
    from.query_row("SELECT sqlcipher_export('other')", [], |_| Ok(()))
        .context("copy the index")?;
    let version: i64 = from.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    from.execute_batch(&format!("PRAGMA other.user_version = {version};"))?;
    from.execute_batch("DETACH DATABASE other;")?;

    // the copy is taken only if it opens on its own and holds as much
    {
        let to = Connection::open(&new)?;
        if lock {
            give_key(&to, key)?;
        }
        readable(&to, &new)?;
        let ok: String = to.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if ok != "ok" {
            bail!(
                "the copy of the index is damaged ({ok}); {} is kept",
                path.display()
            );
        }
        let tables: Vec<String> = from
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for table in tables {
            let count = format!("SELECT count(*) FROM \"{}\"", table.replace('"', "\"\""));
            let had: i64 = from.query_row(&count, [], |r| r.get(0))?;
            let has: i64 = to
                .query_row(&count, [], |r| r.get(0))
                .with_context(|| format!("the copy of the index lacks {table}"))?;
            if had != has {
                bail!(
                    "the copy of the index has {has} rows in {table}, not {had}; {} is kept",
                    path.display()
                );
            }
        }
    }
    std::fs::File::open(&new)?.sync_all()?;
    drop(from);
    // what SQLite kept beside the old file must not be read into the new one
    for old in beside(path) {
        match std::fs::remove_file(&old) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_file(&new);
                return Err(e).with_context(|| format!("remove {}", old.display()));
            }
            _ => {}
        }
    }
    std::fs::rename(&new, path).with_context(|| format!("replace {}", path.display()))?;
    Ok(())
}

/// Whether `conn` can read its file: a locked file without its key, or with
/// another, reads as "not a database".
fn readable(conn: &Connection, path: &Path) -> Result<()> {
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })
    .map(|_| ())
    .with_context(|| format!("{} cannot be read", path.display()))
}

impl Index {
    /// The index of `lib`: a plain SQLite file for a plain library, one
    /// locked with the library's key for a protected one (docs/VAULT.md),
    /// which has to be unlocked.
    pub fn open(lib: &Library) -> Result<Index> {
        let path = lib.index_path();
        match crate::vault::open::key_of(&lib.root) {
            Ok(None) => Self::open_path(&path),
            Ok(Some(key)) => Self::open_locked(&path, &key),
            Err(e) => Err(e).with_context(|| format!("open {}", path.display())),
        }
    }

    /// A plain index.
    pub fn open_path(path: &Path) -> Result<Index> {
        if starts_plain(path)? == Some(false) {
            bail!(
                "{} is locked or not an index: a plain library's index is a plain SQLite file",
                path.display()
            );
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        Self::set_up(conn)
    }

    /// An index locked with `key`, made if it is not there. A plain index is
    /// refused rather than read: in a protected library it would go on
    /// holding every transcript in the open (`lock_file` rewrites it).
    pub fn open_locked(path: &Path, key: &Key) -> Result<Index> {
        must_lock()?;
        if starts_plain(path)? == Some(true) {
            bail!(
                "{} is not locked, though its library is protected",
                path.display()
            );
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        give_key(&conn, key)?;
        readable(&conn, path).context("this library's key does not open its index")?;
        conn.execute_batch(&format!("PRAGMA cache_size = -{LOCKED_CACHE_KIB};"))?;
        Self::set_up(conn)
    }

    fn set_up(conn: Connection) -> Result<Index> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;",
        )?;
        conn.execute_batch(SCHEMA_SQL)
            .context("create index schema")?;
        // Indexes made before labels lack the column. The index is a cache, so
        // adding it empty is enough: routing fills it memory by memory.
        let has_labels: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('memories') WHERE name = 'labels'")?
            .exists([])?;
        if !has_labels {
            conn.execute_batch(
                "ALTER TABLE memories ADD COLUMN labels TEXT NOT NULL DEFAULT '[]'",
            )?;
        }
        // And who wrote what rules added: empty until a memory is written again.
        let has_added_by: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('memories') WHERE name = 'added_by'")?
            .exists([])?;
        if !has_added_by {
            conn.execute_batch(
                "ALTER TABLE memories ADD COLUMN added_by TEXT NOT NULL DEFAULT '[]'",
            )?;
        }
        // Likewise the source's hash, which `backfill_source_hashes` fills in.
        let has_hash: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('memories') WHERE name = 'source_sha256'")?
            .exists([])?;
        if !has_hash {
            conn.execute_batch("ALTER TABLE memories ADD COLUMN source_sha256 TEXT")?;
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS memories_source_sha256 ON memories(source_sha256)",
        )?;
        conn.execute_batch(search::SCHEMA_SQL)
            .context("create the passage index")?;
        conn.execute_batch(crate::events::SCHEMA_SQL)
            .context("create the event log")?;
        let index = Index { conn };
        index.prune_events()?;
        Ok(index)
    }

    pub fn upsert(&self, dir: &Path, m: &Memory, t: Option<&Transcript>) -> Result<()> {
        let tags = serde_json::to_string(&m.tags)?;
        let labels = serde_json::to_string(&m.labels)?;
        let people = serde_json::to_string(&m.people)?;
        let added_by = serde_json::to_string(&m.added_by())?;
        self.conn.execute(
            "INSERT INTO memories (id, dir, created_at, started_at, whenat, duration_ms, title, labels, tags, people, summary, language, source_kind, source_name, status, source_sha256, added_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET dir=excluded.dir, created_at=excluded.created_at, started_at=excluded.started_at, whenat=excluded.whenat,
             duration_ms=excluded.duration_ms, title=excluded.title, labels=excluded.labels, tags=excluded.tags, people=excluded.people,
             summary=excluded.summary, language=excluded.language, source_kind=excluded.source_kind, source_name=excluded.source_name, status=excluded.status,
             source_sha256=excluded.source_sha256, added_by=excluded.added_by",
            params![
                m.id,
                dir.to_string_lossy(),
                m.created_at,
                m.started_at,
                m.when(),
                m.duration_ms as i64,
                m.title,
                labels,
                tags,
                people,
                m.summary,
                m.language,
                m.source.kind,
                m.source.original_name,
                m.status(),
                m.source.sha256,
                added_by,
            ],
        )?;
        let body = t.map(|t| t.text()).unwrap_or_default();
        self.conn
            .execute("DELETE FROM memory_fts WHERE id = ?1", params![m.id])?;
        self.conn.execute(
            "INSERT INTO memory_fts (id, title, body) VALUES (?1, ?2, ?3)",
            params![m.id, m.title, body],
        )?;
        search::index_memory(&self.conn, m, t)?;
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM memories WHERE id = ?1", params![id])?;
        self.conn
            .execute("DELETE FROM memory_fts WHERE id = ?1", params![id])?;
        search::forget_memory(&self.conn, id)?;
        Ok(())
    }

    fn row_to_summary(row: &rusqlite::Row) -> rusqlite::Result<MemorySummary> {
        let tags: String = row.get(8)?;
        let people: String = row.get(9)?;
        Ok(MemorySummary {
            id: row.get(0)?,
            dir: row.get(1)?,
            created_at: row.get(2)?,
            started_at: row.get(3)?,
            when: row.get(4)?,
            duration_ms: row.get::<_, i64>(5)? as u64,
            title: row.get(6)?,
            labels: serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or_default(),
            tags: serde_json::from_str(&tags).unwrap_or_default(),
            people: serde_json::from_str(&people).unwrap_or_default(),
            summary: row.get(10)?,
            language: row.get(11)?,
            source_kind: row.get(12)?,
            source_name: row.get(13)?,
            status: row.get(14)?,
            added_by: serde_json::from_str(&row.get::<_, String>(15)?).unwrap_or_default(),
        })
    }

    const COLS: &'static str = "id, dir, created_at, started_at, whenat, duration_ms, title, labels, tags, people, summary, language, source_kind, source_name, status, added_by";

    /// Newest first.
    pub fn list(&self, limit: usize) -> Result<Vec<MemorySummary>> {
        let sql = format!(
            "SELECT {} FROM memories ORDER BY whenat DESC LIMIT ?1",
            Self::COLS
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params![limit as i64], Self::row_to_summary)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// The memories that carry this tag, whatever its case, newest first.
    pub fn with_tag(&self, tag: &str, limit: usize) -> Result<Vec<MemorySummary>> {
        let sql = format!(
            "SELECT {} FROM memories
             WHERE EXISTS (SELECT 1 FROM json_each(memories.tags) WHERE lower(value) = lower(?1))
             ORDER BY whenat DESC LIMIT ?2",
            Self::COLS
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params![tag.trim(), limit as i64], Self::row_to_summary)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn get(&self, id: &str) -> Result<Option<MemorySummary>> {
        let sql = format!("SELECT {} FROM memories WHERE id = ?1", Self::COLS);
        Ok(self
            .conn
            .query_row(&sql, params![id], Self::row_to_summary)
            .optional()?)
    }

    pub fn dir_of(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT dir FROM memories WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// The memory made from a source with this SHA-256, if there is one:
    /// `(id, dir)`, the oldest first when there are several.
    pub fn find_by_source_sha256(&self, sha256: &str) -> Result<Option<(String, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, dir FROM memories WHERE source_sha256 = ?1 ORDER BY created_at, id LIMIT 1",
                params![sha256],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// `(id, dir)` of memories whose source has no hash recorded yet.
    pub fn without_source_sha256(&self) -> Result<Vec<(String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT id, dir FROM memories WHERE source_sha256 IS NULL ORDER BY id")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn set_source_sha256(&self, id: &str, sha256: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE memories SET source_sha256 = ?2 WHERE id = ?1",
            params![id, sha256],
        )?;
        Ok(())
    }

    /// The memories that fit the words best, each with the moment in it
    /// that fits best (`search.rs`). A word need not be spelled as it was
    /// said ("promised" finds "promise"), and not every word has to be there:
    /// what holds more of them, and the rarer ones, comes first.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_with(query, limit, None)
    }

    /// The same, and with an embedder also by meaning: a passage that says
    /// what the query describes is found though it shares none of its words.
    /// Only passages that have a vector (`embed_passages`) can be.
    pub fn search_with(
        &self,
        query: &str,
        limit: usize,
        embedder: Option<&dyn Embedder>,
    ) -> Result<Vec<SearchHit>> {
        self.search_in(query, limit, embedder, &search::Period::default())
    }

    /// A search kept to the memories recorded in a period.
    pub fn search_in(
        &self,
        query: &str,
        limit: usize,
        embedder: Option<&dyn Embedder>,
        period: &search::Period,
    ) -> Result<Vec<SearchHit>> {
        // Ordered as the app lists them: by why a result fits, then by score.
        // The kinds are sorted among as many results as the app asks for, so
        // a shorter list is the top of the same order.
        let mut found = search::search(&self.conn, query, limit.max(LISTED), embedder, period)?;
        found.sort_by_key(|f| f.best.fit);
        found.truncate(limit);
        Ok(found
            .into_iter()
            .map(|f| SearchHit {
                id: f.memory_id,
                rank: -f.best.score,
                moment: f.best,
                more: f.more,
            })
            .collect())
    }

    /// Make the vectors search by meaning compares: for the passages of one
    /// memory, or of every memory (`None`), that have none from this
    /// embedder. Returns how many were made; `tick` hears (done, of).
    pub fn embed_passages(
        &self,
        embedder: &dyn Embedder,
        memory_id: Option<&str>,
        tick: &mut dyn FnMut(usize, usize),
    ) -> Result<usize> {
        search::embed_passages(&self.conn, embedder, memory_id, tick)
    }

    /// How many passages have no vector from this embedder yet.
    pub fn passages_without_vectors(&self, embedder: &str) -> Result<usize> {
        search::without_vectors(&self.conn, embedder)
    }

    /// `(id, dir)` of memories the passage index has not read yet: those an
    /// older Lake indexed. `pipeline::backfill_passages` reads them.
    pub fn without_passages(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare(
            "SELECT id, dir FROM memories m
             WHERE NOT EXISTS (SELECT 1 FROM passages p WHERE p.memory_id = m.id) ORDER BY id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn record_correction(
        &self,
        memory_id: &str,
        field: &str,
        old: Option<&str>,
        new: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO corrections (memory_id, field, old, new, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![memory_id, field, old, new, crate::now_rfc3339()],
        )?;
        Ok(())
    }

    /// Whether the user ever corrected `field` of this memory.
    pub fn has_correction(&self, memory_id: &str, field: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM corrections WHERE memory_id = ?1 AND field = ?2)",
            params![memory_id, field],
            |r| r.get::<_, bool>(0),
        )?)
    }

    /// The corrections recorded for a memory, oldest first.
    pub fn corrections_for(&self, memory_id: &str) -> Result<Vec<Correction>> {
        let mut st = self
            .conn
            .prepare("SELECT field, old, new FROM corrections WHERE memory_id = ?1 ORDER BY seq")?;
        let rows = st.query_map(params![memory_id], |r| {
            Ok(Correction {
                field: r.get(0)?,
                old: r.get(1)?,
                new: r.get(2)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn count(&self) -> Result<usize> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM memories", [], |r| r.get::<_, i64>(0))?
            as usize)
    }

    /// How many memories carry each label, for the sidebar: the router's
    /// labels in `LABELS` order, zero included, then any other label in use.
    pub fn label_counts(&self) -> Result<Vec<(String, usize)>> {
        let mut counts: Vec<(String, usize)> = crate::labels::LABELS
            .iter()
            .map(|l| (l.id.to_string(), 0))
            .collect();
        let mut st = self.conn.prepare("SELECT labels FROM memories")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows.flatten() {
            let labels: Vec<String> = serde_json::from_str(&row).unwrap_or_default();
            for l in labels {
                match counts.iter_mut().find(|(id, _)| *id == l) {
                    Some(c) => c.1 += 1,
                    // a label that is not the router's: listed once it is used
                    None => counts.push((l, 1)),
                }
            }
        }
        Ok(counts)
    }

    /// Drop what is derived from the files in the library and rebuild it.
    /// The event log is not derived from them and stays. So do the passages'
    /// vectors, which only the meaning model can make again: `embed_passages`
    /// keeps those whose passage still says the same and replaces the rest.
    pub fn rebuild(&self, lib: &Library) -> Result<usize> {
        self.conn
            .execute_batch("DELETE FROM memories; DELETE FROM memory_fts; DELETE FROM passages; DELETE FROM passage_fts; DELETE FROM passage_tri; DELETE FROM passage_words;")?;
        let mut n = 0;
        for dir in lib.memory_dirs() {
            match Library::read_memory(&dir) {
                Ok(m) => {
                    let t = Library::read_transcript(&dir).ok().flatten();
                    self.upsert(&dir, &m, t.as_ref())?;
                    n += 1;
                }
                Err(e) => tracing::warn!("skipping {}: {e}", dir.display()),
            }
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not a secret: the key the files in `vault/testdata` are locked with.
    #[cfg(not(windows))]
    const TEST_WORDS: &str = "hamster diagram private dutch cause delay private meat slide \
        toddler razor book happy fancy gospel tennis maple dilemma loan word shrug inflict \
        delay length";

    /// Where this build cannot lock an index it says so, before anything is
    /// read or written, and never leaves a plain file where a locked one
    /// was asked for.
    #[test]
    fn a_build_that_cannot_lock_says_so_and_writes_nothing() {
        assert_eq!(can_lock(), !cfg!(windows));
        if can_lock() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lake.sqlite");
        let key = Key::generate();
        let refused = Index::open_locked(&path, &key).err().unwrap();
        assert!(format!("{refused:#}").contains("cannot keep an index locked"));
        assert!(!path.exists());
        drop(Index::open_path(&path).unwrap());
        let plain = std::fs::read(&path).unwrap();
        assert!(lock_file(&path, &key).is_err());
        assert!(unlock_file(&path, &key).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), plain);
    }

    #[cfg(not(windows))]
    #[test]
    fn an_index_locked_long_ago_still_opens() {
        // written by SQLCipher 4.19 with the settings it comes with; the
        // `sqlcipher` tool (4.5.6) reads it with the same key
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lake.sqlite");
        std::fs::write(
            &path,
            include_bytes!("vault/testdata/locked-index-sqlcipher-4.19.sqlite"),
        )
        .unwrap();
        assert_eq!(starts_plain(&path).unwrap(), Some(false));
        let key = Key::from_recovery_words(TEST_WORDS).unwrap();
        let said = |index: &Index| -> rusqlite::Result<String> {
            index
                .conn
                .query_row("SELECT text FROM said", [], |r| r.get(0))
        };
        let index = Index::open_locked(&path, &key).unwrap();
        assert_eq!(said(&index).unwrap(), "Locked long ago, opened today.");
        drop(index);
        let refused = Index::open_locked(&path, &Key::generate()).err().unwrap();
        assert!(
            format!("{refused:#}").contains("key does not open its index"),
            "{refused:#}"
        );
        // and plain again it is an index like any other
        unlock_file(&path, &key).unwrap();
        assert_eq!(starts_plain(&path).unwrap(), Some(true));
        let index = Index::open_path(&path).unwrap();
        assert_eq!(said(&index).unwrap(), "Locked long ago, opened today.");
    }

    #[cfg(not(windows))]
    #[test]
    fn there_is_nothing_to_lock_where_there_is_no_index() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lake.sqlite");
        let key = Key::generate();
        lock_file(&path, &key).unwrap();
        unlock_file(&path, &key).unwrap();
        assert!(!path.exists());
        assert_eq!(starts_plain(&path).unwrap(), None);
        // a new locked index is made where there is none
        drop(Index::open_locked(&path, &key).unwrap());
        assert_eq!(starts_plain(&path).unwrap(), Some(false));
    }
}
