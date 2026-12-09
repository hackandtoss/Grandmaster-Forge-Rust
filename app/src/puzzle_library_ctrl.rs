//! Puzzle library actions on the Puzzle page: import the Lichess puzzle
//! database (background thread, progress line) and sync the user's own Lichess
//! puzzle history (puzzle:read scope). Both threads open their own DB connection.

use crate::state::*;
use crate::util::*;
use crate::*;
use db_manager::SqliteStore;
use forge_core::puzzle_import::{
    apply_activity, default_puzzle_db_path, import_puzzle_db, ActivityEntry, ImportOptions,
    SETTING_ACTIVITY_SYNCED,
};
use lichess_client::puzzles::{ActivityError, PuzzleActivityEntry};
use std::time::Duration;

const PAGE: u32 = 500;
const SETTING_IMPORT_PATH: &str = "puzzle_db_path";

fn thousands(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "Library: 60,005 puzzles - lichess 60,000, starter 5".
pub(crate) fn library_text(counts: &[(String, u32)]) -> String {
    let total: u32 = counts.iter().map(|c| c.1).sum();
    if total == 0 {
        return "Library: empty".to_string();
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|(s, n)| format!("{s} {}", thousands(*n)))
        .collect();
    format!(
        "Library: {} puzzles ({})",
        thousands(total),
        parts.join(", ")
    )
}

pub(crate) fn refresh_library_text(app: &AppWindow, db: &SqliteStore) {
    if let Ok(counts) = db.puzzle_source_counts() {
        app.global::<PuzzleLibraryBridge>()
            .set_library_text(library_text(&counts).into());
    }
}

/// Run `f` on the UI thread against the window, if it still exists.
fn on_ui(app_weak: &slint::Weak<AppWindow>, f: impl FnOnce(&AppWindow) + Send + 'static) {
    let aw = app_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = aw.upgrade() {
            f(&app);
        }
    });
}

fn to_activity(e: &PuzzleActivityEntry) -> ActivityEntry {
    ActivityEntry {
        date: e.date,
        win: e.win,
        puzzle_id: e.puzzle.id.clone(),
        fen: e.puzzle.fen.clone(),
        solution: e.puzzle.solution.clone(),
        themes: e.puzzle.themes.clone(),
        rating: e.puzzle.rating,
    }
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let db_path = ctx.db_path.clone();
    let app_weak = app.as_weak();
    if let Ok(db) = SqliteStore::new(&db_path) {
        refresh_library_text(app, &db);
        // Remember when history was last synced, for the status line.
        if let Ok(Some(ms)) = db.get_setting(SETTING_ACTIVITY_SYNCED) {
            if let Ok(ms) = ms.parse::<i64>() {
                app.global::<PuzzleLibraryBridge>().set_sync_status(
                    format!(
                        "Last sync reached {}.",
                        &forge_core::puzzle_import::ms_to_timestamp(ms)[..10]
                    )
                    .into(),
                );
            }
        }
    }

    // ---- Import the Lichess puzzle database.
    {
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        app.global::<PuzzleLibraryBridge>().on_import_library(move || {
            let Some(app) = app_weak.upgrade() else { return };
            let bridge = app.global::<PuzzleLibraryBridge>();
            if bridge.get_import_busy() {
                return;
            }
            bridge.set_import_busy(true);
            bridge.set_import_status("Starting import…".into());
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            std::thread::spawn(move || {
                let set = |msg: String, busy: bool| {
                    on_ui(&app_weak, move |app| {
                        let b = app.global::<PuzzleLibraryBridge>();
                        b.set_import_status(msg.into());
                        b.set_import_busy(busy);
                    });
                };
                let mut db = match open_thread_db(&db_path) {
                    Ok(db) => db,
                    Err(e) => return set(format!("Import failed: {e}"), false),
                };
                let path = db
                    .get_setting(SETTING_IMPORT_PATH)
                    .ok()
                    .flatten()
                    .filter(|p| !p.trim().is_empty())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(default_puzzle_db_path);
                if !path.exists() {
                    return set(
                        format!(
                            "Puzzle database not found at {}. Download lichess_db_puzzle.csv.zst from database.lichess.org (free, CC0) and put it there, or set app setting '{SETTING_IMPORT_PATH}' to its path.",
                            path.display()
                        ),
                        false,
                    );
                }
                let mut last_line = String::new();
                let res = import_puzzle_db(&mut db, &path, &ImportOptions::default(), &mut |p| {
                    let line = p.status_line();
                    if line != last_line {
                        last_line = line.clone();
                        let aw = app_weak.clone();
                        on_ui(&aw, move |app| {
                            app.global::<PuzzleLibraryBridge>()
                                .set_import_status(line.into());
                        });
                    }
                });
                match res {
                    Ok(s) => {
                        let msg = if s.inserted == 0 {
                            format!(
                                "Nothing new to import ({} matching puzzles are already stored).",
                                s.already_stored
                            )
                        } else {
                            s.describe()
                        };
                        let dbp = db_path.to_string();
                        on_ui(&app_weak, move |app| {
                            puzzle_ctrl::refresh_puzzle_panel(app, &dbp);
                        });
                        set(msg, false);
                    }
                    Err(e) => set(format!("Import failed: {e}"), false),
                }
            });
        });
    }

    // ---- Sync the user's Lichess puzzle history.
    {
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        app.global::<PuzzleLibraryBridge>()
            .on_sync_history(move || {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let bridge = app.global::<PuzzleLibraryBridge>();
                if bridge.get_sync_busy() {
                    return;
                }
                bridge.set_sync_busy(true);
                bridge.set_sync_status("Contacting Lichess…".into());
                let db_path = db_path.clone();
                let app_weak = app_weak.clone();
                std::thread::spawn(move || {
                    let set = |msg: String, busy: bool| {
                        on_ui(&app_weak, move |app| {
                            let b = app.global::<PuzzleLibraryBridge>();
                            b.set_sync_status(msg.into());
                            b.set_sync_busy(busy);
                        });
                    };
                    set(sync_history(&db_path, &app_weak), false);
                    let dbp = db_path.to_string();
                    on_ui(&app_weak, move |app| {
                        puzzle_ctrl::refresh_puzzle_panel(app, &dbp);
                    });
                });
            });
    }
}

/// Page through `/api/puzzle/activity` (newest first) until the previously
/// synced date, store everything, and return the status message.
fn sync_history(db_path: &str, app_weak: &slint::Weak<AppWindow>) -> String {
    let token = std::env::var("LICHESS_API_KEY").unwrap_or_default();
    if token.trim().is_empty() {
        return "LICHESS_API_KEY is not set - add a token with the puzzle:read scope to .env."
            .into();
    }
    let mut db = match open_thread_db(db_path) {
        Ok(db) => db,
        Err(e) => return format!("Sync failed: {e}"),
    };
    let since: Option<i64> = db
        .get_setting(SETTING_ACTIVITY_SYNCED)
        .ok()
        .flatten()
        .and_then(|s| s.parse::<i64>().ok())
        .map(|d| d + 1);
    let client = lichess_client::LichessClient::new(&token);
    let Ok(rt) = build_http_runtime() else {
        return "Failed to start async runtime.".into();
    };
    let mut all: Vec<PuzzleActivityEntry> = Vec::new();
    let mut before: Option<i64> = None;
    let mut rate_limited = false;
    let mut partial: Option<String> = None;
    loop {
        let page = loop {
            match rt.block_on(client.fetch_puzzle_activity(PAGE, before, since)) {
                Ok(p) => break Ok(p),
                Err(ActivityError::RateLimited) if !rate_limited => {
                    rate_limited = true;
                    let aw = app_weak.clone();
                    on_ui(&aw, |app| {
                        app.global::<PuzzleLibraryBridge>()
                            .set_sync_status("Lichess rate limit - waiting 60 s…".into());
                    });
                    std::thread::sleep(Duration::from_secs(60));
                }
                Err(e) => break Err(e),
            }
        };
        let page = match page {
            Ok(p) => p,
            Err(e) => {
                // Keep what was fetched before the error, but do not advance the
                // synced date: older pages are still missing (re-sync is idempotent).
                if all.is_empty() {
                    return e.to_string();
                }
                partial = Some(e.to_string());
                break;
            }
        };
        let n = page.len();
        before = page.iter().map(|e| e.date).min();
        all.extend(page);
        let count = all.len();
        let aw = app_weak.clone();
        on_ui(&aw, move |app| {
            app.global::<PuzzleLibraryBridge>()
                .set_sync_status(format!("Fetched {count} puzzle attempts…").into());
        });
        if n < PAGE as usize || before.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1100));
    }
    if all.is_empty() {
        return "Already up to date - no new Lichess puzzle attempts.".into();
    }
    let entries: Vec<ActivityEntry> = all.iter().map(to_activity).collect();
    match apply_activity(&mut db, &entries) {
        Ok(s) => {
            if s.newest_date > 0 && partial.is_none() {
                let _ = db.set_setting(SETTING_ACTIVITY_SYNCED, &s.newest_date.to_string());
            }
            let mut m = format!(
                "Synced {} attempts: {} new puzzles, {} reviews recorded",
                s.attempts_seen, s.puzzles_added, s.events_added
            );
            if s.already_synced > 0 {
                m.push_str(&format!(", {} already synced", s.already_synced));
            }
            if s.unreadable > 0 {
                m.push_str(&format!(", {} unreadable", s.unreadable));
            }
            m.push('.');
            if let Some(e) = partial {
                m.push_str(&format!(
                    " Stopped early: {e} Run the sync again to finish."
                ));
            }
            m
        }
        Err(e) => format!("Sync failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_text_formats_counts() {
        assert_eq!(library_text(&[]), "Library: empty");
        assert_eq!(
            library_text(&[("lichess".into(), 60_000), ("starter".into(), 5)]),
            "Library: 60,005 puzzles (lichess 60,000, starter 5)"
        );
    }
}
