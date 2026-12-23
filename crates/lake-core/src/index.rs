//! SQLite index over the library: a cache that `reindex` can rebuild.
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::engines::Embedder;
use crate::library::Library;
use crate::memory::Memory;
use crate::search::{self, Moment};
use crate::transcript::Transcript;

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

impl Index {
    pub fn open(lib: &Library) -> Result<Index> {
        Self::open_path(&lib.index_path())
    }

    pub fn open_path(path: &Path) -> Result<Index> {
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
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
