//! Database backups. Owner: backup worker (see docs/superpowers/specs/2026-12-08-learning-loop-design.md).
//!
//! Backups are full SQLite copies made with `SqliteStore::backup_to` (VACUUM INTO) into a
//! `backups` folder next to the database file. Each file is named
//! `forge-YYYYMMDD-HHMMSS-<label>.db` in UTC; pruning keeps a bounded history per label kind
//! and never touches anything else in the folder.

use crate::state::AppCtx;
use crate::AppWindow;
use db_manager::SqliteStore;
use forge_core::tree;
use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Label shown while a backup is running.
const RUNNING_LABEL: &str = "Backing up…";
const NO_BACKUPS_LABEL: &str = "No backups yet";
/// How many snapshots of each kind survive pruning (newest first).
const KEEP_DAILY: usize = 7;
const KEEP_MANUAL: usize = 10;
const KEEP_RESET: usize = 10;
/// Labels written by this module; every other label is parsed but never pruned.
const LABEL_DAILY: &str = "daily";
const LABEL_MANUAL: &str = "manual";

/// Backups in flight; `last-backup-label` shows [`RUNNING_LABEL`] while this is non-zero.
static BACKUPS_RUNNING: AtomicUsize = AtomicUsize::new(0);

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
    write_backup(db, &backup_dir(db_path), label)
}

/// Startup daily backup, Settings "Back up now" / "Open folder", and `last-backup-label`.
pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let db_path = ctx.db_path.to_string();
    let dir = backup_dir(&db_path);
    let _ = std::fs::create_dir_all(&dir);
    // Show what is already on disk before any background work starts.
    app.set_last_backup_label(slint::SharedString::from(label_text(&dir)));

    {
        let app_weak = app.as_weak();
        let db_path = db_path.clone();
        app.on_backup_now(move || start_backup(app_weak.clone(), db_path.clone(), LABEL_MANUAL));
    }

    {
        let dir = dir.clone();
        app.on_open_backups_folder(move || {
            let _ = std::fs::create_dir_all(&dir);
            open_folder(&dir);
        });
    }

    // One `daily` snapshot per day. The thread opens its own connection, so the app state
    // mutex is never held while the database is copied.
    if !has_backup_for_today(&dir, LABEL_DAILY) {
        start_backup(app.as_weak(), db_path, LABEL_DAILY);
    }
}

/// Runs one backup on a background thread and refreshes `last-backup-label` when it settles.
fn start_backup(app_weak: slint::Weak<AppWindow>, db_path: String, label: &str) {
    BACKUPS_RUNNING.fetch_add(1, Ordering::SeqCst);
    if let Some(app) = app_weak.upgrade() {
        app.set_last_backup_label(slint::SharedString::from(RUNNING_LABEL));
    }
    let label = label.to_string();
    let _ = std::thread::Builder::new()
        .name("forge-backup".to_string())
        .spawn(move || {
            let dir = backup_dir(&db_path);
            let outcome =
                SqliteStore::new(&db_path).and_then(|db| write_backup(&db, &dir, &label));
            if let Err(e) = outcome {
                eprintln!("backup ({label}) failed: {e}");
            }
            BACKUPS_RUNNING.fetch_sub(1, Ordering::SeqCst);
            let dir = backup_dir(&db_path);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = app_weak.upgrade() {
                    app.set_last_backup_label(slint::SharedString::from(label_text(&dir)));
                }
            });
        });
}

/// Writes one snapshot into `dir` and prunes the folder afterwards.
fn write_backup(db: &SqliteStore, dir: &Path, label: &str) -> Result<PathBuf, String> {
    if !valid_label(label) {
        return Err(format!("invalid backup label: {label:?}"));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;

    // `VACUUM INTO` refuses an existing file, so a second backup of the same kind inside one
    // second takes the next free timestamp second.
    let mut secs = now_secs();
    let mut dest = dir.join(backup_file_name(label, secs));
    for _ in 0..300 {
        if !dest.exists() {
            break;
        }
        secs += 1;
        dest = dir.join(backup_file_name(label, secs));
    }
    if dest.exists() {
        return Err(format!(
            "no free backup name for {label:?} in {}",
            dir.display()
        ));
    }

    db.backup_to(&dest)?;
    prune_backups(dir);
    Ok(dest)
}

/// `forge-YYYYMMDD-HHMMSS-<label>.db` for a UTC timestamp given in epoch seconds.
fn backup_file_name(label: &str, secs: u64) -> String {
    format!("forge-{}-{label}.db", stamp_for(secs))
}

/// `YYYYMMDD-HHMMSS` in UTC.
fn stamp_for(secs: u64) -> String {
    let rem = secs % 86_400;
    let (y, m, d) = tree::days_to_ymd(secs / 86_400);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// `YYYY-MM-DD` of a `YYYYMMDD-HHMMSS` stamp.
fn date_part(stamp: &str) -> &str {
    stamp.split_once('-').map_or("", |(date, _)| date)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Labels end up in a file name, so they stay inside `[A-Za-z0-9-]`.
fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Snapshot kind, derived from the label. `None` means "parsed but never pruned".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BackupKind {
    Daily,
    Manual,
    Reset,
}

fn kind_of(label: &str) -> Option<BackupKind> {
    if label == LABEL_DAILY {
        Some(BackupKind::Daily)
    } else if label == LABEL_MANUAL {
        Some(BackupKind::Manual)
    } else if label.starts_with("reset-") {
        Some(BackupKind::Reset)
    } else {
        None
    }
}

/// One `forge-YYYYMMDD-HHMMSS-<label>.db` file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BackupFile {
    date: String, // YYYYMMDD
    time: String, // HHMMSS
    label: String,
    path: PathBuf,
}

impl BackupFile {
    /// `YYYY-MM-DD HH:MM` — the timestamp shown in `last-backup-label`.
    fn stamp_text(&self) -> String {
        format!(
            "{}-{}-{} {}:{}",
            &self.date[0..4],
            &self.date[4..6],
            &self.date[6..8],
            &self.time[0..2],
            &self.time[2..4]
        )
    }
}

/// Parses `forge-YYYYMMDD-HHMMSS-<label>.db`. Anything else (including a missing `.db`, a
/// malformed stamp or a label with punctuation) is `None` and stays untouched by pruning.
fn parse_backup_name(name: &str) -> Option<BackupFile> {
    let stem = name.strip_prefix("forge-")?.strip_suffix(".db")?;
    let date = stem.get(0..8)?;
    if !date.bytes().all(|b| b.is_ascii_digit()) || stem.as_bytes().get(8) != Some(&b'-') {
        return None;
    }
    let time = stem.get(9..15)?;
    if !time.bytes().all(|b| b.is_ascii_digit()) || stem.as_bytes().get(15) != Some(&b'-') {
        return None;
    }
    let label = stem.get(16..)?;
    if !valid_label(label) {
        return None;
    }
    Some(BackupFile {
        date: date.to_string(),
        time: time.to_string(),
        label: label.to_string(),
        path: PathBuf::new(),
    })
}

/// Every backup file in `dir`, newest first. Unreadable entries are skipped.
fn list_backups(dir: &Path) -> Vec<BackupFile> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(mut file) = parse_backup_name(name) {
            file.path = path;
            out.push(file);
        }
    }
    out.sort_by(|a, b| {
        b.date
            .cmp(&a.date)
            .then_with(|| b.time.cmp(&a.time))
            .then_with(|| b.label.cmp(&a.label))
    });
    out
}

/// Keeps the newest [`KEEP_DAILY`] `daily`, [`KEEP_MANUAL`] `manual` and [`KEEP_RESET`]
/// `reset-*` snapshots. Only files matching the backup pattern are ever removed; returns how
/// many were deleted.
fn prune_backups(dir: &Path) -> usize {
    let files = list_backups(dir);
    let (mut daily, mut manual, mut reset, mut removed) = (0usize, 0usize, 0usize, 0usize);
    for file in &files {
        let keep = match kind_of(&file.label) {
            Some(BackupKind::Daily) => {
                daily += 1;
                daily <= KEEP_DAILY
            }
            Some(BackupKind::Manual) => {
                manual += 1;
                manual <= KEEP_MANUAL
            }
            Some(BackupKind::Reset) => {
                reset += 1;
                reset <= KEEP_RESET
            }
            None => true,
        };
        if !keep && std::fs::remove_file(&file.path).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn has_backup_for_today(dir: &Path, label: &str) -> bool {
    let today = stamp_for(now_secs());
    let today = date_part(&today).to_string();
    list_backups(dir)
        .iter()
        .any(|f| f.label == label && f.date == today)
}

/// `"Last backup: YYYY-MM-DD HH:MM · N kept"`, or `"No backups yet"`.
fn label_text(dir: &Path) -> String {
    let files = list_backups(dir);
    match files.first() {
        None => NO_BACKUPS_LABEL.to_string(),
        Some(newest) => format!(
            "Last backup: {} · {} kept",
            newest.stamp_text(),
            files.len()
        ),
    }
}

/// Opens `dir` in the platform file manager. Failures are silent: the folder is created by
/// the caller and a missing file manager is not an error worth interrupting the user for.
fn open_folder(dir: &Path) {
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";

    let _ = Command::new(program).arg(dir).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Temporary folder under the system temp dir; removed when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos();
            let dir = std::env::temp_dir().join(format!(
                "forge-backup-{tag}-{}-{nanos}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        /// Writes an empty stand-in backup file and returns its name.
        fn seed(&self, label: &str, secs: u64) -> String {
            let name = backup_file_name(label, secs);
            std::fs::write(self.0.join(&name), b"x").unwrap();
            name
        }

        fn seed_many(&self, label: &str, count: u64, base: u64) -> Vec<String> {
            (0..count)
                .map(|i| self.seed(label, base + i * 3600))
                .collect()
        }

        fn has(&self, name: &str) -> bool {
            self.0.join(name).exists()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn names_and_stamps_round_trip() {
        // 1_700_000_000 = 2023-11-14T22:13:20Z
        assert_eq!(stamp_for(1_700_000_000), "20231114-221320");
        let name = backup_file_name("reset-all", 1_700_000_000);
        assert_eq!(name, "forge-20231114-221320-reset-all.db");

        let file = parse_backup_name(&name).unwrap();
        assert_eq!(file.date, "20231114");
        assert_eq!(file.time, "221320");
        assert_eq!(file.label, "reset-all");
        assert_eq!(file.stamp_text(), "2023-11-14 22:13");
        assert_eq!(kind_of(&file.label), Some(BackupKind::Reset));
        assert_eq!(kind_of("daily"), Some(BackupKind::Daily));
        assert_eq!(kind_of("manual"), Some(BackupKind::Manual));
        assert_eq!(kind_of("weekly"), None);
    }

    #[test]
    fn parse_ignores_everything_off_pattern() {
        for name in [
            "notes.txt",
            "copy.db",
            "forge.db",
            "forge-20231114-221320-daily.txt",
            "forge-20231114-221320-daily.db.bak",
            "forge-2023111-221320-daily.db",
            "forge-20231114-22132-daily.db",
            "forge-2023111x-221320-daily.db",
            "forge-20231114-2213x0-daily.db",
            "forge-20231114-221320-.db",
            "forge-20231114-221320-daily-2.db.db",
            "forge-20231114-221320-dai ly.db",
            "forge-20231114-221320-daily",
        ] {
            assert!(parse_backup_name(name).is_none(), "{name} parsed");
        }
        assert!(valid_label("reset-course"));
        assert!(!valid_label(""));
        assert!(!valid_label("daily."));
        assert!(!valid_label("a/b"));
    }

    #[test]
    fn prune_keeps_newest_per_kind_and_nothing_else() {
        let tmp = TempDir::new("prune");
        let base = 1_700_000_000;
        // Each kind gets its own timestamp range so the expected survivors do not depend on
        // tie-breaking between labels.
        let daily = tmp.seed_many("daily", 9, base);
        let manual = tmp.seed_many("manual", 11, base + 1_000_000);
        let reset_all = tmp.seed_many("reset-all", 5, base + 2_000_000);
        let reset_course = tmp.seed_many("reset-course", 4, base + 3_000_000);
        let reset_line = tmp.seed_many("reset-line", 3, base + 4_000_000);
        let unknown = tmp.seed("weekly", base + 5_000_000);
        for foreign in ["notes.txt", "copy.db", "forge-notatimestamp-daily.db"] {
            std::fs::write(tmp.path().join(foreign), b"x").unwrap();
        }

        let removed = prune_backups(tmp.path());
        assert_eq!(removed, 2 + 1 + 2);

        // Newest 7 daily, newest 10 manual, newest 10 reset-* survive.
        assert!(!tmp.has(&daily[0]) && !tmp.has(&daily[1]));
        assert!(daily[2..].iter().all(|n| tmp.has(n)));
        assert!(!tmp.has(&manual[0]));
        assert!(manual[1..].iter().all(|n| tmp.has(n)));
        // 5 + 4 + 3 reset snapshots; the two oldest (both reset-all) go.
        assert!(!tmp.has(&reset_all[0]) && !tmp.has(&reset_all[1]));
        assert!(reset_all[2..].iter().all(|n| tmp.has(n)));
        assert!(reset_course.iter().all(|n| tmp.has(n)));
        assert!(reset_line.iter().all(|n| tmp.has(n)));

        // Off-pattern files and unknown labels are never touched.
        for foreign in [
            "notes.txt",
            "copy.db",
            "forge-notatimestamp-daily.db",
            unknown.as_str(),
        ] {
            assert!(tmp.has(foreign), "{foreign} was deleted");
        }

        // Pruning is idempotent once the folder is inside its limits.
        assert_eq!(prune_backups(tmp.path()), 0);
    }

    #[test]
    fn write_backup_names_creates_and_prunes() {
        let tmp = TempDir::new("write");
        let db = SqliteStore::new_in_memory().unwrap();
        // Eight older daily snapshots so the new one is clearly the newest.
        let old = tmp.seed_many("daily", 8, now_secs() - 10 * 3600);

        let dest = write_backup(&db, tmp.path(), "daily").unwrap();
        assert!(dest.exists());
        let name = dest.file_name().unwrap().to_str().unwrap().to_string();
        let parsed = parse_backup_name(&name).unwrap();
        assert_eq!(parsed.label, "daily");
        assert!(SqliteStore::new(dest.to_str().unwrap()).is_ok());

        // 9 dailies were on disk; the newest 7 survive.
        assert!(!tmp.has(&old[0]) && !tmp.has(&old[1]));
        assert!(tmp.has(&name));
        assert_eq!(list_backups(tmp.path()).len(), KEEP_DAILY);
        assert_eq!(
            label_text(tmp.path()),
            format!("Last backup: {} · {} kept", parsed.stamp_text(), KEEP_DAILY)
        );

        assert!(write_backup(&db, tmp.path(), "not a label").is_err());
        assert!(has_backup_for_today(tmp.path(), "daily"));
        assert!(!has_backup_for_today(tmp.path(), "manual"));
    }

    #[test]
    fn empty_folder_says_no_backups() {
        let tmp = TempDir::new("empty");
        assert_eq!(label_text(tmp.path()), "No backups yet");
        assert!(!has_backup_for_today(tmp.path(), "daily"));
        assert_eq!(prune_backups(tmp.path()), 0);
    }

    #[test]
    fn snapshot_before_reset_writes_beside_the_db() {
        let tmp = TempDir::new("reset");
        let db_path = tmp.path().join("forge.db");
        let db_path = db_path.to_str().unwrap();
        assert_eq!(backup_dir(db_path), tmp.path().join("backups"));

        let db = SqliteStore::new_in_memory().unwrap();
        // The backups folder does not exist yet: the snapshot creates it.
        let dest = snapshot_before_reset(&db, db_path, "reset-course").unwrap();
        assert!(dest.exists());
        assert_eq!(dest.parent().unwrap(), tmp.path().join("backups"));
        let parsed = parse_backup_name(dest.file_name().unwrap().to_str().unwrap()).unwrap();
        assert_eq!(parsed.label, "reset-course");
        assert_eq!(kind_of(&parsed.label), Some(BackupKind::Reset));
    }
}
