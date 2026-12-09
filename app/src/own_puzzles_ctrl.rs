//! "Puzzles from my games": source filter and the batch generator button on the Puzzle page.
//!
//! The generator itself is `forge_core::game_puzzles`; this controller only runs it on a
//! background thread (own DB connection, never holding the AppState mutex), reports progress
//! and handles cancel.

use crate::puzzle_ctrl::refresh_puzzle_panel;
use crate::state::*;
use crate::util::open_thread_db;
use crate::*;
use forge_core::game_puzzles::MakeOptions;
use forge_core::service::ForgeService;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(crate) const SETTING_PUZZLE_SOURCE: &str = "puzzle_source";

/// Normalize a stored/picked source key ("all" | "lichess" | "own").
pub(crate) fn normalize_source(s: &str) -> &'static str {
    match s.trim() {
        "own" => "own",
        "lichess" => "lichess",
        _ => "all",
    }
}

/// Scheduler filter value for a source key (`all` means no restriction).
pub(crate) fn source_filter(s: &str) -> Option<String> {
    match normalize_source(s) {
        "all" => None,
        other => Some(other.to_string()),
    }
}

/// Meta-line suffix for an own-game puzzle: "From your game vs <opponent>, move N".
pub(crate) fn origin_text(white: &str, black: &str, ply: u32) -> String {
    let opponent = match forge_core::tree::user_side_for_game(white, black).as_deref() {
        Some("White") => black,
        Some("Black") => white,
        _ => "",
    };
    let move_no = ply.max(1).div_ceil(2);
    if opponent.trim().is_empty() {
        format!("From your game, move {move_no}")
    } else {
        format!("From your game vs {opponent}, move {move_no}")
    }
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let db_path = ctx.db_path.clone();
    let app_weak = app.as_weak();
    let bridge = app.global::<OwnPuzzlesBridge>();

    // Restore the saved source filter and the totals line.
    {
        if let Ok(Some(v)) = lock_state(&state).db.get_setting(SETTING_PUZZLE_SOURCE) {
            bridge.set_source(normalize_source(&v).into());
        }
        if let Ok(db) = open_thread_db(&db_path) {
            if let Ok(n) = db.count_own_puzzles() {
                if n > 0 {
                    let g = db.count_scanned_games().unwrap_or(0);
                    bridge.set_status(
                        format!("{n} puzzles from your games ({g} games scanned)").into(),
                    );
                }
            }
        }
    }

    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        bridge.on_set_source(move |value| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let key = normalize_source(&value);
            app.global::<OwnPuzzlesBridge>().set_source(key.into());
            if let Err(e) = lock_state(&state)
                .db
                .set_setting(SETTING_PUZZLE_SOURCE, key)
            {
                eprintln!("puzzle: could not save {SETTING_PUZZLE_SOURCE}: {e}");
            }
            refresh_puzzle_panel(&app, &db_path);
            app.invoke_load_puzzle();
        });
    }

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let cancel = cancel.clone();
        bridge.on_cancel(move || cancel.store(true, Ordering::SeqCst));
    }

    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let cancel = cancel.clone();
        let busy = Arc::new(AtomicBool::new(false));
        bridge.on_make_puzzles(move || {
            if busy.swap(true, Ordering::SeqCst) {
                return;
            }
            let guard = BusyGuard(busy.clone());
            cancel.store(false, Ordering::SeqCst);
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let b = app.global::<OwnPuzzlesBridge>();
            b.set_busy(true);
            b.set_progress(0.0);
            b.set_status("Starting…".into());
            let sf_path = lock_state(&state).stockfish_path.clone();
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                let post = |aw: &slint::Weak<AppWindow>,
                            msg: String,
                            progress: Option<f32>,
                            done: bool| {
                    let aw = aw.clone();
                    let db_path = db_path.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = aw.upgrade() {
                            let b = app.global::<OwnPuzzlesBridge>();
                            b.set_status(msg.into());
                            if let Some(p) = progress {
                                b.set_progress(p);
                            }
                            if done {
                                b.set_busy(false);
                                refresh_puzzle_panel(&app, &db_path);
                            }
                        }
                    });
                };
                let result =
                    ForgeService::open_existing(&db_path, Some(&sf_path)).and_then(|mut svc| {
                        svc.make_game_puzzles(&MakeOptions::default(), &cancel, |p| {
                            let frac = p.games_done as f32 / p.games_total.max(1) as f32;
                            post(
                                &app_weak,
                                format!(
                                    "{} ({} new puzzle{} so far)",
                                    p.message,
                                    p.new_puzzles,
                                    if p.new_puzzles == 1 { "" } else { "s" }
                                ),
                                Some(frac),
                                false,
                            );
                        })
                    });
                match result {
                    Ok(s) => post(&app_weak, s.status_line(), Some(1.0), true),
                    Err(e) => post(
                        &app_weak,
                        format!("Could not make puzzles: {e}"),
                        None,
                        true,
                    ),
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_keys_normalize() {
        assert_eq!(normalize_source("own"), "own");
        assert_eq!(normalize_source("lichess"), "lichess");
        assert_eq!(normalize_source(""), "all");
        assert_eq!(normalize_source("junk"), "all");
        assert_eq!(source_filter("all"), None);
        assert_eq!(source_filter("own").as_deref(), Some("own"));
    }

    #[test]
    fn origin_text_names_the_opponent() {
        assert_eq!(
            origin_text("You", "Forge Bot", 9),
            "From your game vs Forge Bot, move 5"
        );
        assert_eq!(
            origin_text("Forge Bot", "You", 10),
            "From your game vs Forge Bot, move 5"
        );
        assert_eq!(origin_text("a", "b", 3), "From your game, move 2");
    }
}
