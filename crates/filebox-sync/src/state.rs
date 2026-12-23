//! SQLite baseline, pending operation and conflict records for one sync target.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{SyncError, SyncResult};

const SCHEMA_VERSION: &str = "1";

/// Baseline record for one relative path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseEntry {
    pub rel_path: String,
    pub is_dir: bool,
    pub local_hash: Option<String>,
    pub local_size: Option<u64>,
    pub local_mtime: Option<i64>,
    pub remote_etag: Option<String>,
    pub remote_size: Option<u64>,
    pub remote_mtime: Option<i64>,
    pub synced_at: i64,
}

/// Recorded conflict for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictRecord {
    pub id: i64,
    pub rel_path: String,
    pub conflict_path: String,
    pub detected_at: i64,
    pub resolved_at: Option<i64>,
    pub local_kept: bool,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Thread-safe wrapper around the target's SQLite database.
pub struct SyncStore {
    conn: Mutex<Connection>,
}

impl SyncStore {
    /// Open or create the state database at `path`.
    pub fn open(path: &Path) -> SyncResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.migrate()?;
        Ok(store)
    }

    /// Open an in-memory database (tests).
    pub fn open_in_memory() -> SyncResult<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> SyncResult<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS base (
                rel_path TEXT PRIMARY KEY,
                is_dir INTEGER NOT NULL,
                local_hash TEXT,
                local_size INTEGER,
                local_mtime INTEGER,
                remote_etag TEXT,
                remote_size INTEGER,
                remote_mtime INTEGER,
                synced_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS pending_ops (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                op TEXT NOT NULL,
                rel_path TEXT NOT NULL,
                aux TEXT,
                state TEXT NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS conflicts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                rel_path TEXT NOT NULL,
                conflict_path TEXT NOT NULL,
                detected_at INTEGER NOT NULL,
                resolved_at INTEGER,
                local_kept INTEGER NOT NULL DEFAULT 1
            );",
        )?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_none() {
            conn.execute(
                "INSERT INTO meta(key, value) VALUES ('schema_version', ?1)",
                params![SCHEMA_VERSION],
            )?;
        }
        Ok(())
    }

    /// Store target metadata (`vault_id`, `remote_id`, `remote_root`).
    pub fn init_meta(&self, vault_id: &str, remote_id: &str, remote_root: &str) -> SyncResult<()> {
        self.set_meta("vault_id", vault_id)?;
        self.set_meta("remote_id", remote_id)?;
        self.set_meta("remote_root", remote_root)?;
        Ok(())
    }

    /// Set one meta key.
    pub fn set_meta(&self, key: &str, value: &str) -> SyncResult<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Get one meta value.
    pub fn get_meta(&self, key: &str) -> SyncResult<Option<String>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let value = conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value)
    }

    /// Upload bytes already counted for `day` (UTC `YYYY-MM-DD`).
    pub fn quota_used(&self, day: &str) -> SyncResult<u64> {
        if self.get_meta("quota_day")?.as_deref() != Some(day) {
            return Ok(0);
        }
        Ok(self
            .get_meta("quota_used_bytes")?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0))
    }

    /// Add uploaded bytes for `day`, resetting the counter on a new day.
    pub fn add_upload_bytes(&self, day: &str, bytes: u64) -> SyncResult<u64> {
        let used = self.quota_used(day)?.saturating_add(bytes);
        // Persist both keys together so a crash cannot leave a stale day or
        // a counter from another day behind.
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('quota_day', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![day],
            )?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('quota_used_bytes', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![used.to_string()],
            )?;
            tx.commit()?;
        }
        Ok(used)
    }

    /// Load all baseline entries.
    pub fn load_base(&self) -> SyncResult<BTreeMap<String, BaseEntry>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT rel_path, is_dir, local_hash, local_size, local_mtime,
                    remote_etag, remote_size, remote_mtime, synced_at
             FROM base",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(BaseEntry {
                rel_path: row.get(0)?,
                is_dir: row.get::<_, i64>(1)? != 0,
                local_hash: row.get(2)?,
                local_size: row.get::<_, Option<i64>>(3)?.map(|v| v.max(0) as u64),
                local_mtime: row.get(4)?,
                remote_etag: row.get(5)?,
                remote_size: row.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u64),
                remote_mtime: row.get(7)?,
                synced_at: row.get(8)?,
            })
        })?;
        let mut map = BTreeMap::new();
        for row in rows {
            let entry = row?;
            map.insert(entry.rel_path.clone(), entry);
        }
        Ok(map)
    }

    /// Insert or replace one baseline entry.
    pub fn upsert_base(&self, entry: &BaseEntry) -> SyncResult<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO base(rel_path, is_dir, local_hash, local_size, local_mtime,
                              remote_etag, remote_size, remote_mtime, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(rel_path) DO UPDATE SET
                is_dir = excluded.is_dir,
                local_hash = excluded.local_hash,
                local_size = excluded.local_size,
                local_mtime = excluded.local_mtime,
                remote_etag = excluded.remote_etag,
                remote_size = excluded.remote_size,
                remote_mtime = excluded.remote_mtime,
                synced_at = excluded.synced_at",
            params![
                entry.rel_path,
                if entry.is_dir { 1 } else { 0 },
                entry.local_hash,
                entry.local_size.map(|v| v as i64),
                entry.local_mtime,
                entry.remote_etag,
                entry.remote_size.map(|v| v as i64),
                entry.remote_mtime,
                entry.synced_at,
            ],
        )?;
        Ok(())
    }

    /// Remove one baseline entry.
    pub fn remove_base(&self, rel_path: &str) -> SyncResult<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("DELETE FROM base WHERE rel_path = ?1", params![rel_path])?;
        Ok(())
    }

    /// Record a planned operation.
    pub fn insert_pending(&self, op: &str, rel_path: &str, aux: Option<&str>) -> SyncResult<i64> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO pending_ops(op, rel_path, aux, state, created_at)
             VALUES (?1, ?2, ?3, 'planned', ?4)",
            params![op, rel_path, aux, now_unix()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Update a pending operation state (`planned`/`running`/`done`/`failed`).
    pub fn mark_pending(&self, id: i64, state: &str, error: Option<&str>) -> SyncResult<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let increment = i64::from(state == "failed");
        conn.execute(
            "UPDATE pending_ops
             SET state = ?1, last_error = ?2, attempts = attempts + ?3
             WHERE id = ?4",
            params![state, error, increment, id],
        )?;
        Ok(())
    }

    /// Record a conflict copy.
    pub fn record_conflict(
        &self,
        rel_path: &str,
        conflict_path: &str,
        local_kept: bool,
    ) -> SyncResult<i64> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO conflicts(rel_path, conflict_path, detected_at, local_kept)
             VALUES (?1, ?2, ?3, ?4)",
            params![rel_path, conflict_path, now_unix(), i64::from(local_kept)],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// List conflicts for this target.
    pub fn list_conflicts(&self) -> SyncResult<Vec<ConflictRecord>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id, rel_path, conflict_path, detected_at, resolved_at, local_kept
             FROM conflicts ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ConflictRecord {
                id: row.get(0)?,
                rel_path: row.get(1)?,
                conflict_path: row.get(2)?,
                detected_at: row.get(3)?,
                resolved_at: row.get(4)?,
                local_kept: row.get::<_, i64>(5)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Set last successful sync timestamp.
    pub fn set_last_sync_at(&self, rfc3339: &str) -> SyncResult<()> {
        self.set_meta("last_sync_at", rfc3339)
    }
}

impl From<std::sync::PoisonError<std::sync::MutexGuard<'_, Connection>>> for SyncError {
    fn from(_: std::sync::PoisonError<std::sync::MutexGuard<'_, Connection>>) -> Self {
        SyncError::Database("sync state mutex poisoned".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_counter_tracks_day_and_resets() {
        let store = SyncStore::open_in_memory().unwrap();
        assert_eq!(store.quota_used("2026-12-23").unwrap(), 0);
        assert_eq!(store.add_upload_bytes("2026-12-23", 100).unwrap(), 100);
        assert_eq!(store.add_upload_bytes("2026-12-23", 50).unwrap(), 150);
        assert_eq!(store.quota_used("2026-12-23").unwrap(), 150);
        // New day starts from zero even before the next upload.
        assert_eq!(store.quota_used("2026-12-24").unwrap(), 0);
        assert_eq!(store.add_upload_bytes("2026-12-24", 7).unwrap(), 7);
        assert_eq!(store.quota_used("2026-12-24").unwrap(), 7);
    }

    #[test]
    fn base_pending_and_conflict_roundtrip() {
        let store = SyncStore::open_in_memory().unwrap();
        assert_eq!(
            store.get_meta("schema_version").unwrap().as_deref(),
            Some("1")
        );
        store.init_meta("v1", "t1", "/backup").unwrap();
        assert_eq!(store.get_meta("vault_id").unwrap().as_deref(), Some("v1"));
        let entry = BaseEntry {
            rel_path: "a.txt".into(),
            is_dir: false,
            local_hash: Some("abc".into()),
            local_size: Some(3),
            local_mtime: Some(10),
            remote_etag: Some("\"etag\"".into()),
            remote_size: Some(3),
            remote_mtime: Some(11),
            synced_at: 100,
        };
        store.upsert_base(&entry).unwrap();
        let loaded = store.load_base().unwrap();
        assert_eq!(loaded.get("a.txt"), Some(&entry));
        store.remove_base("a.txt").unwrap();
        assert!(store.load_base().unwrap().is_empty());

        let id = store.insert_pending("upload", "a.txt", None).unwrap();
        store.mark_pending(id, "failed", Some("boom")).unwrap();
        store.mark_pending(id, "done", None).unwrap();

        let conflict_id = store
            .record_conflict("a.txt", "a.conflict-x.txt", true)
            .unwrap();
        let conflicts = store.list_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].id, conflict_id);
        assert_eq!(conflicts[0].conflict_path, "a.conflict-x.txt");
        assert!(conflicts[0].local_kept);
        assert!(conflicts[0].resolved_at.is_none());
    }

    #[test]
    fn opens_file_database_with_wal() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nested").join("target.db");
        let store = SyncStore::open(&path).unwrap();
        store.set_meta("k", "v").unwrap();
        assert!(path.is_file());
    }
}
