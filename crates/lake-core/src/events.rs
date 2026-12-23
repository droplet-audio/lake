//! The event log: what happened in the library, in order. One table in
//! `lake.sqlite` that rules, hooks and plugins read. The kinds and their
//! `data` are a public interface (docs/EVENTS.md): add, never rename.
use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::index::Index;

/// Events older than this are removed. Nothing reads that far back: what a
/// rule did is recorded in the memory itself.
pub const KEEP_DAYS: i64 = 90;
/// The longest chain of events caused by events. One more is refused.
pub const MAX_DEPTH: u32 = 8;

pub const DROPLET_CONNECTED: &str = "droplet.connected";
pub const CLIP_SYNCED: &str = "clip.synced";
pub const MEMORY_IMPORTED: &str = "memory.imported";
pub const MEMORY_TRANSCRIBED: &str = "memory.transcribed";
pub const MEMORY_READY: &str = "memory.ready";
pub const MEMORY_CHANGED: &str = "memory.changed";
pub const MEMORY_DELETED: &str = "memory.deleted";
pub const HOOK_RAN: &str = "hook.ran";
pub const ACTION_RAN: &str = "action.ran";
pub const ACTION_FAILED: &str = "action.failed";
pub const ACTION_WAITING: &str = "action.waiting";
pub const RULE_LOOP: &str = "rule.loop";
pub const CONNECTOR_CALLED: &str = "connector.called";

/// Who caused an event: Lake's own pipeline or the person. Rules and plugins
/// name themselves (`rule:<id>`, `plugin:<name>`).
pub const BY_LAKE: &str = "lake";
pub const BY_USER: &str = "user";

pub(crate) const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    kind TEXT NOT NULL,
    memory_id TEXT,
    by TEXT NOT NULL,
    cause INTEGER,
    depth INTEGER NOT NULL DEFAULT 0,
    data TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS event_cursors (
    consumer TEXT PRIMARY KEY,
    seq INTEGER NOT NULL
);
"#;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Its place in the log. Never reused, also after old events are removed.
    pub seq: i64,
    pub at: String,
    pub kind: String,
    pub memory_id: Option<String>,
    pub by: String,
    /// The event this one follows from, and how long that chain is.
    pub cause: Option<i64>,
    pub depth: u32,
    pub data: Value,
}

const COLS: &str = "seq, at, kind, memory_id, by, cause, depth, data";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Event> {
    Ok(Event {
        seq: r.get(0)?,
        at: r.get(1)?,
        kind: r.get(2)?,
        memory_id: r.get(3)?,
        by: r.get(4)?,
        cause: r.get(5)?,
        depth: r.get(6)?,
        data: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or(Value::Null),
    })
}

impl Index {
    /// Append an event nothing else caused.
    pub fn emit(
        &self,
        kind: &str,
        memory_id: Option<&str>,
        by: &str,
        data: Value,
    ) -> Result<Event> {
        self.append(kind, memory_id, by, None, 0, data)
    }

    /// Append an event that follows from `cause`. Refused past `MAX_DEPTH`,
    /// so a set of rules that feed each other stops.
    pub fn emit_from(
        &self,
        cause: &Event,
        kind: &str,
        memory_id: Option<&str>,
        by: &str,
        data: Value,
    ) -> Result<Event> {
        let depth = cause.depth + 1;
        if depth > MAX_DEPTH {
            anyhow::bail!(
                "{kind} would be step {depth} of a chain that began with event {}; the limit is {MAX_DEPTH}",
                cause.seq
            );
        }
        self.append(kind, memory_id, by, Some(cause.seq), depth, data)
    }

    /// Append a record of what handling `cause` did. It is the same step of
    /// the chain as `cause`, so it can be written however long the chain is.
    pub fn note_from(
        &self,
        cause: &Event,
        kind: &str,
        memory_id: Option<&str>,
        by: &str,
        data: Value,
    ) -> Result<Event> {
        self.append(kind, memory_id, by, Some(cause.seq), cause.depth, data)
    }

    /// Take `seq` for `consumer`, if no one has: true means it is this
    /// caller's to handle. An event is handed out once, also when the app
    /// and `lake` run side by side.
    pub fn claim(&self, consumer: &str, seq: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "INSERT INTO event_cursors (consumer, seq) VALUES (?1, ?2)
             ON CONFLICT(consumer) DO UPDATE SET seq = excluded.seq WHERE seq < excluded.seq",
            params![consumer, seq],
        )? == 1)
    }

    /// Whether an action of `rule` is on record for the chain that began
    /// with event `root`, for events that are about no memory.
    pub fn rule_acted(&self, rule: &str, root: i64) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM events WHERE seq > ?1 AND kind IN ('action.ran', 'action.failed')
                 AND json_extract(data, '$.rule') = ?2 AND json_extract(data, '$.root') = ?1 LIMIT 1",
                params![root, rule],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    fn append(
        &self,
        kind: &str,
        memory_id: Option<&str>,
        by: &str,
        cause: Option<i64>,
        depth: u32,
        data: Value,
    ) -> Result<Event> {
        let at = crate::now_rfc3339();
        self.conn.execute(
            "INSERT INTO events (at, kind, memory_id, by, cause, depth, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![at, kind, memory_id, by, cause, depth, data.to_string()],
        )?;
        Ok(Event {
            seq: self.conn.last_insert_rowid(),
            at,
            kind: kind.into(),
            memory_id: memory_id.map(str::to_string),
            by: by.into(),
            cause,
            depth,
            data,
        })
    }

    /// Up to `limit` events after `seq`, oldest first.
    pub fn events_after(&self, seq: i64, limit: usize) -> Result<Vec<Event>> {
        let sql = format!("SELECT {COLS} FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2");
        let mut st = self.conn.prepare_cached(&sql)?;
        let rows = st.query_map(params![seq, limit as i64], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn event(&self, seq: i64) -> Result<Option<Event>> {
        let sql = format!("SELECT {COLS} FROM events WHERE seq = ?1");
        Ok(self.conn.query_row(&sql, params![seq], row).optional()?)
    }

    /// Up to `limit` events of one kind, newest first.
    pub fn events_of(&self, kind: &str, limit: usize) -> Result<Vec<Event>> {
        let sql = format!("SELECT {COLS} FROM events WHERE kind = ?1 ORDER BY seq DESC LIMIT ?2");
        let mut st = self.conn.prepare_cached(&sql)?;
        let rows = st.query_map(params![kind, limit as i64], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What rules did, newest first: every `action.ran` and `action.failed`,
    /// about one memory or about anything.
    pub fn actions(&self, memory: Option<&str>, limit: usize) -> Result<Vec<Event>> {
        let sql = format!(
            "SELECT {COLS} FROM events WHERE kind IN ('action.ran', 'action.failed', 'action.waiting')
             AND (?1 IS NULL OR memory_id = ?1) ORDER BY seq DESC LIMIT ?2"
        );
        let mut st = self.conn.prepare_cached(&sql)?;
        let rows = st.query_map(params![memory, limit as i64], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many calls of a connection counted under one cap since `since`.
    pub fn connector_calls(&self, connection: &str, meter: &str, since: &str) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM events WHERE kind = 'connector.called' AND at >= ?3
             AND json_extract(data, '$.connection') = ?1 AND json_extract(data, '$.meter') = ?2
             AND json_extract(data, '$.counts') = 1",
            params![connection, meter, since],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    /// Per rule: how many memories (or events without one) it acted on since
    /// `since`, and when it last did.
    pub fn rule_counts(&self, since: &str) -> Result<Vec<(String, usize, String)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT json_extract(data, '$.rule'),
                    COUNT(DISTINCT COALESCE(memory_id, json_extract(data, '$.root'), cause)), MAX(at)
             FROM events WHERE kind = 'action.ran' AND at >= ?1 GROUP BY 1",
        )?;
        let rows = st.query_map(params![since], |r| {
            Ok((r.get(0)?, r.get::<_, i64>(1)? as usize, r.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest event's place in the log, 0 when the log is empty.
    pub fn last_event_seq(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| r.get(0))?)
    }

    /// The last event `consumer` has handled, 0 before its first.
    pub fn cursor(&self, consumer: &str) -> Result<i64> {
        Ok(self
            .conn
            .query_row(
                "SELECT seq FROM event_cursors WHERE consumer = ?1",
                params![consumer],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    pub fn set_cursor(&self, consumer: &str, seq: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO event_cursors (consumer, seq) VALUES (?1, ?2)
             ON CONFLICT(consumer) DO UPDATE SET seq = excluded.seq",
            params![consumer, seq],
        )?;
        Ok(())
    }

    /// Remove events older than `KEEP_DAYS`. Returns how many went.
    pub fn prune_events(&self) -> Result<usize> {
        let cutoff = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24 * KEEP_DAYS);
        self.prune_events_before(&cutoff.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
    }

    pub(crate) fn prune_events_before(&self, at: &str) -> Result<usize> {
        Ok(self
            .conn
            .execute("DELETE FROM events WHERE at < ?1", params![at])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn index() -> (tempfile::TempDir, Index) {
        let tmp = tempfile::tempdir().unwrap();
        let index = Index::open_path(&tmp.path().join("lake.sqlite")).unwrap();
        (tmp, index)
    }

    #[test]
    fn events_come_back_in_the_order_they_happened() {
        let (_tmp, index) = index();
        assert_eq!(index.last_event_seq().unwrap(), 0);
        let a = index
            .emit(
                MEMORY_IMPORTED,
                Some("m1"),
                BY_LAKE,
                json!({"source": "droplet"}),
            )
            .unwrap();
        let b = index
            .emit(MEMORY_READY, Some("m1"), BY_LAKE, json!({}))
            .unwrap();
        let c = index
            .emit(DROPLET_CONNECTED, None, BY_LAKE, json!({}))
            .unwrap();
        assert!(a.seq < b.seq && b.seq < c.seq);
        assert_eq!(
            index.events_after(0, 10).unwrap(),
            [a.clone(), b.clone(), c.clone()]
        );
        assert_eq!(
            index.events_after(a.seq, 1).unwrap(),
            std::slice::from_ref(&b)
        );
        assert_eq!(index.event(c.seq).unwrap(), Some(c.clone()));
        assert_eq!(index.event(c.seq + 1).unwrap(), None);
        assert_eq!(index.last_event_seq().unwrap(), c.seq);
        assert_eq!(a.data["source"], "droplet");
        assert_eq!((c.memory_id, c.cause, c.depth), (None, None, 0));
    }

    #[test]
    fn a_consumer_resumes_where_it_stopped() {
        let (tmp, index) = index();
        assert_eq!(index.cursor("rules").unwrap(), 0);
        let a = index
            .emit(MEMORY_READY, Some("m1"), BY_LAKE, json!({}))
            .unwrap();
        index.set_cursor("rules", a.seq).unwrap();
        index
            .emit(MEMORY_READY, Some("m2"), BY_LAKE, json!({}))
            .unwrap();
        drop(index);
        // another process, later
        let index = Index::open_path(&tmp.path().join("lake.sqlite")).unwrap();
        let seen = index.cursor("rules").unwrap();
        let todo = index.events_after(seen, 10).unwrap();
        assert_eq!(todo.len(), 1);
        assert_eq!(todo[0].memory_id.as_deref(), Some("m2"));
        assert_eq!(
            index.cursor("hooks").unwrap(),
            0,
            "cursors are per consumer"
        );
    }

    #[test]
    fn a_chain_of_events_stops_at_the_limit() {
        let (_tmp, index) = index();
        let mut ev = index
            .emit(MEMORY_READY, Some("m1"), BY_LAKE, json!({}))
            .unwrap();
        for step in 1..=MAX_DEPTH {
            ev = index
                .emit_from(&ev, "list.changed", Some("m1"), "rule:loop", json!({}))
                .unwrap();
            assert_eq!(ev.depth, step);
        }
        let root = index.events_after(0, 1).unwrap().remove(0);
        assert_eq!(
            index.events_after(root.seq, 1).unwrap()[0].cause,
            Some(root.seq)
        );
        let err = index
            .emit_from(&ev, "list.changed", Some("m1"), "rule:loop", json!({}))
            .unwrap_err();
        assert!(err.to_string().contains("limit is 8"), "{err}");
        assert_eq!(index.last_event_seq().unwrap(), ev.seq, "nothing was added");
    }

    #[test]
    fn old_events_go_and_numbers_are_not_reused() {
        let (_tmp, index) = index();
        let old = index
            .emit(MEMORY_READY, Some("m1"), BY_LAKE, json!({}))
            .unwrap();
        // nothing is 90 days old yet
        assert_eq!(index.prune_events().unwrap(), 0);
        assert_eq!(
            index.prune_events_before("9999-01-01T00:00:00Z").unwrap(),
            1
        );
        assert!(index.events_after(0, 10).unwrap().is_empty());
        let new = index
            .emit(MEMORY_READY, Some("m2"), BY_LAKE, json!({}))
            .unwrap();
        assert!(new.seq > old.seq, "a cursor never points at a newer event");
    }
}
