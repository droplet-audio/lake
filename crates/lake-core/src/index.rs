//! SQLite index over the library: a cache that `reindex` can rebuild.
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::library::Library;
use crate::memory::Memory;
use crate::transcript::Transcript;

pub struct Index {
    conn: Connection,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub id: String,
    pub snippet: String,
    pub rank: f64,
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

impl Index {
    pub fn open(lib: &Library) -> Result<Index> {
        Self::open_path(&lib.index_path())
    }

    pub fn open_path(path: &Path) -> Result<Index> {
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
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
        Ok(Index { conn })
    }

    pub fn upsert(&self, dir: &Path, m: &Memory, t: Option<&Transcript>) -> Result<()> {
        let tags = serde_json::to_string(&m.tags)?;
        let labels = serde_json::to_string(&m.labels)?;
        let people = serde_json::to_string(&m.people)?;
        self.conn.execute(
            "INSERT INTO memories (id, dir, created_at, started_at, whenat, duration_ms, title, labels, tags, people, summary, language, source_kind, source_name, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(id) DO UPDATE SET dir=excluded.dir, created_at=excluded.created_at, started_at=excluded.started_at, whenat=excluded.whenat,
             duration_ms=excluded.duration_ms, title=excluded.title, labels=excluded.labels, tags=excluded.tags, people=excluded.people,
             summary=excluded.summary, language=excluded.language, source_kind=excluded.source_kind, source_name=excluded.source_name, status=excluded.status",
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
            ],
        )?;
        let body = t.map(|t| t.text()).unwrap_or_default();
        self.conn
            .execute("DELETE FROM memory_fts WHERE id = ?1", params![m.id])?;
        self.conn.execute(
            "INSERT INTO memory_fts (id, title, body) VALUES (?1, ?2, ?3)",
            params![m.id, m.title, body],
        )?;
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM memories WHERE id = ?1", params![id])?;
        self.conn
            .execute("DELETE FROM memory_fts WHERE id = ?1", params![id])?;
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
        })
    }

    const COLS: &'static str = "id, dir, created_at, started_at, whenat, duration_ms, title, labels, tags, people, summary, language, source_kind, source_name, status";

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

    /// Full-text search; every term is a prefix match.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|t| t.replace('"', ""))
            .filter(|t| !t.is_empty())
            .map(|t| format!("\"{t}\"*"))
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let q = terms.join(" ");
        let mut st = self.conn.prepare(
            "SELECT id, snippet(memory_fts, 2, '[', ']', '…', 14), rank FROM memory_fts WHERE memory_fts MATCH ?1 ORDER BY rank LIMIT ?2",
        )?;
        let rows = st.query_map(params![q, limit as i64], |r| {
            Ok(SearchHit {
                id: r.get(0)?,
                snippet: r.get(1)?,
                rank: r.get(2)?,
            })
        })?;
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

    /// Whether the user ever changed `field` of this memory by hand.
    pub fn was_corrected(&self, memory_id: &str, field: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM corrections WHERE memory_id = ?1 AND field = ?2",
            params![memory_id, field],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    pub fn count(&self) -> Result<usize> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM memories", [], |r| r.get::<_, i64>(0))?
            as usize)
    }

    /// How many memories carry each label, for the sidebar (every known
    /// label, zero included, in `LABELS` order).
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
                if let Some(c) = counts.iter_mut().find(|(id, _)| *id == l) {
                    c.1 += 1;
                }
            }
        }
        Ok(counts)
    }

    /// Drop everything and rebuild from the files in the library.
    pub fn rebuild(&self, lib: &Library) -> Result<usize> {
        self.conn
            .execute_batch("DELETE FROM memories; DELETE FROM memory_fts;")?;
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
