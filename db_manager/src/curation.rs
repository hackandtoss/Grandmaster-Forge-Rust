//! Undo log for curated course additions (`forge_cli curate-apply`).
//!
//! Every row the curation step adds (new course, new chapter, copied line) or
//! every tag it changes is recorded here, so `--undo` removes exactly those.

use crate::SqliteStore;

pub const CURATION_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS curation_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL CHECK (kind IN ('course','chapter','line','tag')),
    ref_id TEXT NOT NULL,
    extra TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (kind, ref_id)
);";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurationLogEntry {
    pub kind: String,
    pub ref_id: String,
    pub extra: String,
}

impl SqliteStore {
    pub fn ensure_curation_schema(&self) -> Result<(), String> {
        self.conn
            .execute_batch(CURATION_SCHEMA)
            .map_err(|e| e.to_string())
    }

    /// Record an addition; a second record of the same (kind, ref) is ignored.
    pub fn curation_log_add(&self, kind: &str, ref_id: &str, extra: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO curation_log (kind, ref_id, extra) VALUES (?1, ?2, ?3)",
                rusqlite::params![kind, ref_id, extra],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn curation_log_entries(&self, kind: &str) -> Result<Vec<CurationLogEntry>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT kind, ref_id, extra FROM curation_log WHERE kind = ?1 ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([kind], |r| {
                Ok(CurationLogEntry {
                    kind: r.get(0)?,
                    ref_id: r.get(1)?,
                    extra: r.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn curation_log_remove(&self, kind: &str, ref_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM curation_log WHERE kind = ?1 AND ref_id = ?2",
                rusqlite::params![kind, ref_id],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}
