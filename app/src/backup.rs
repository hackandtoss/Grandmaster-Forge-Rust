//! Database backups. Owner: backup worker (see docs/superpowers/specs/2026-12-08-learning-loop-design.md).
//!
//! Backups are full SQLite copies made with `SqliteStore::backup_to` (VACUUM INTO) into a
//! `backups` folder next to the database file.

use crate::state::AppCtx;
use crate::AppWindow;
use db_manager::SqliteStore;
use std::path::PathBuf;

/// Folder holding backups for the database at `db_path` (`<db dir>/backups`).
pub fn backup_dir(db_path: &str) -> PathBuf {
    let p = std::path::Path::new(db_path);
    p.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.join("backups"))
        .unwrap_or_else(|| PathBuf::from("backups"))
}

/// Takes a labelled snapshot right before a destructive reset (`label` = "reset-all",
/// "reset-course" or "reset-line"). Returns the new file. Callers log and continue on Err.
pub fn snapshot_before_reset(
    db: &SqliteStore,
    db_path: &str,
    label: &str,
) -> Result<PathBuf, String> {
    let _ = (db, db_path, label);
    Err("backups not implemented yet".to_string())
}

/// Startup daily backup, Settings "Back up now" / "Open folder", and `last-backup-label`.
pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let _ = (app, ctx);
}
