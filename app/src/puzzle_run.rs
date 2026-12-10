//! The puzzle on the board right now: tries, timer, the wrong-move flash, the result
//! card, and missed puzzles coming back for a second try later in the session.
//!
//! Lives on the UI thread (thread-local); `puzzle_ctrl` calls in at each step.

use crate::*;
use db_manager::{PuzzleSolve, SqliteStore};
use std::cell::RefCell;
use std::time::Instant;

/// A puzzle missed this session comes back after this many other puzzles.
const RETRY_AFTER: u32 = 3;
/// How long a wrong move stays on the board before the position resets.
const WRONG_FLASH_MS: u64 = 1_200;

#[derive(Default)]
struct Run {
    puzzle_id: String,
    /// Wrong moves on the current puzzle.
    wrong: u32,
    started: Option<Instant>,
    /// The result for this puzzle was already written.
    finished: bool,
    /// Puzzles loaded this session.
    loaded: u32,
    /// (puzzle id, `loaded` when it was missed) waiting for a second try.
    retry_later: Vec<(String, u32)>,
    flash_generation: u64,
}

thread_local! {
    static RUN: RefCell<Run> = RefCell::new(Run::default());
}

fn bridge(app: &AppWindow) -> PuzzleRunBridge<'_> {
    app.global::<PuzzleRunBridge>()
}

/// "1:05" for 65 seconds.
pub(crate) fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// "Solved on the first try in 0:23" / "Solved in 3 tries · 1:05" / "Solution shown after 2 tries".
pub(crate) fn result_texts(solved: bool, tries: u32, secs: u64) -> (&'static str, String, String) {
    let time = clock(secs);
    match (solved, tries <= 1) {
        (true, true) => (
            "solved",
            "Solved!".to_string(),
            format!("First try in {time}."),
        ),
        (true, false) => (
            "solved-late",
            "Solved".to_string(),
            format!(
                "{tries} tries in {time}. It goes on your missed list, so you get another shot at it on the first try."
            ),
        ),
        (false, _) => (
            "revealed",
            "Solution shown".to_string(),
            format!(
                "After {} wrong move{} in {time}. It comes back later so you can solve it yourself.",
                tries.saturating_sub(1),
                if tries == 2 { "" } else { "s" }
            ),
        ),
    }
}

/// "First try 62% · avg 0:41" from the stored results.
pub(crate) fn stats_text(st: &db_manager::PuzzleSolveStats) -> String {
    if st.finished == 0 {
        return String::new();
    }
    let rate = (st.first_try as f32 * 100.0 / st.finished as f32).round() as u32;
    match st.avg_solve_seconds {
        Some(avg) => format!("First try {rate}% · avg {}", clock(avg.round() as u64)),
        None => format!("First try {rate}%"),
    }
}

/// Refresh the stats line and the missed-puzzle count.
pub(crate) fn refresh_stats(app: &AppWindow, db: &SqliteStore) {
    if let Ok(st) = db.puzzle_solve_stats() {
        let b = bridge(app);
        b.set_stats(stats_text(&st).into());
        b.set_missed_count(st.missed_open as i32);
    }
}

/// A missed puzzle that is due for its second try, if any.
pub(crate) fn take_due_retry() -> Option<String> {
    RUN.with_borrow_mut(|r| {
        let loaded = r.loaded;
        let pos = r
            .retry_later
            .iter()
            .position(|(_, at)| loaded.saturating_sub(*at) >= RETRY_AFTER)?;
        Some(r.retry_later.remove(pos).0)
    })
}

/// A new puzzle is on the board.
pub(crate) fn on_loaded(app: &AppWindow, puzzle_id: &str) {
    RUN.with_borrow_mut(|r| {
        r.puzzle_id = puzzle_id.to_string();
        r.wrong = 0;
        r.started = Some(Instant::now());
        r.finished = false;
        r.loaded += 1;
        r.flash_generation += 1;
        r.retry_later.retain(|(id, _)| id != puzzle_id);
    });
    let b = bridge(app);
    b.set_tries(1);
    b.set_elapsed(0);
    b.set_running(true);
    b.set_flashing(false);
    b.set_badge_square(-1);
    b.set_badge_kind("".into());
    b.set_result("".into());
}

/// The solver's move was right: mark it on the board.
pub(crate) fn on_correct(app: &AppWindow, to_square: i32) {
    let b = bridge(app);
    b.set_badge_square(to_square);
    b.set_badge_kind("Correct".into());
}

/// Show the wrong move on the board for a moment, then put the position back.
/// `wrong_pieces` is the board after the wrong move, `restore` the puzzle position.
pub(crate) fn on_wrong(
    app: &AppWindow,
    from: i32,
    to: i32,
    wrong_pieces: Vec<slint::SharedString>,
    restore: Vec<slint::SharedString>,
    restore_last: (i32, i32),
) {
    let generation = RUN.with_borrow_mut(|r| {
        r.wrong += 1;
        r.flash_generation += 1;
        r.flash_generation
    });
    let b = bridge(app);
    b.set_tries(RUN.with_borrow(|r| r.wrong + 1) as i32);
    b.set_flashing(true);
    b.set_badge_square(to);
    b.set_badge_kind("Wrong".into());
    app.set_puzzle_last_move_from(from);
    app.set_puzzle_last_move_to(to);
    app.set_puzzle_board_pieces(slint::ModelRc::from(std::rc::Rc::new(
        slint::VecModel::from(wrong_pieces),
    )));
    let app_weak = app.as_weak();
    slint::Timer::single_shot(
        std::time::Duration::from_millis(WRONG_FLASH_MS),
        move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if RUN.with_borrow(|r| r.flash_generation) != generation {
                return;
            }
            let b = bridge(&app);
            b.set_flashing(false);
            b.set_badge_square(-1);
            b.set_badge_kind("".into());
            app.set_puzzle_last_move_from(restore_last.0);
            app.set_puzzle_last_move_to(restore_last.1);
            app.set_puzzle_board_pieces(slint::ModelRc::from(std::rc::Rc::new(
                slint::VecModel::from(restore),
            )));
        },
    );
}

/// Wrong moves so far on the current puzzle.
pub(crate) fn wrong_moves() -> u32 {
    RUN.with_borrow(|r| r.wrong)
}

/// The puzzle ended (solved or solution shown): stop the clock, show the result,
/// store it, and queue a second try if it was not solved first time.
pub(crate) fn on_finished(app: &AppWindow, db_path: &str, solved: bool) {
    let Some((id, tries, secs)) = RUN.with_borrow_mut(|r| {
        if r.finished || r.puzzle_id.is_empty() {
            return None;
        }
        r.finished = true;
        r.flash_generation += 1;
        let secs = r.started.map_or(0, |t| t.elapsed().as_secs());
        let tries = r.wrong + u32::from(solved);
        if !(solved && r.wrong == 0) {
            let loaded = r.loaded;
            r.retry_later.push((r.puzzle_id.clone(), loaded));
        }
        Some((r.puzzle_id.clone(), tries.max(1), secs))
    }) else {
        return;
    };
    let b = bridge(app);
    b.set_running(false);
    b.set_flashing(false);
    b.set_elapsed(secs as i32);
    b.set_tries(tries as i32);
    let (kind, title, detail) = result_texts(solved, tries, secs);
    b.set_result(kind.into());
    b.set_result_title(title.into());
    b.set_result_detail(detail.into());
    if let Ok(db) = SqliteStore::new(db_path) {
        let solve = PuzzleSolve {
            puzzle_id: id,
            solved,
            tries,
            seconds: secs.min(u64::from(u32::MAX)) as u32,
            created_at: forge_core::tree::utc_timestamp_str(),
        };
        if let Err(e) = db.record_puzzle_solve(&solve) {
            eprintln!("puzzle: could not store the result: {e}");
        }
        refresh_stats(app, &db);
    }
}

/// Leaving a puzzle mid-way (New Puzzle / Skip) after a wrong move counts as unsolved.
pub(crate) fn on_abandoned(app: &AppWindow, db_path: &str) {
    let missed = RUN.with_borrow(|r| !r.finished && r.wrong > 0 && !r.puzzle_id.is_empty());
    if missed {
        on_finished(app, db_path, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_and_result_texts() {
        assert_eq!(clock(5), "0:05");
        assert_eq!(clock(65), "1:05");
        assert_eq!(result_texts(true, 1, 23).0, "solved");
        assert_eq!(result_texts(true, 1, 23).2, "First try in 0:23.");
        assert_eq!(result_texts(true, 3, 65).0, "solved-late");
        assert!(result_texts(true, 3, 65).2.starts_with("3 tries in 1:05."));
        assert!(result_texts(false, 2, 40)
            .2
            .starts_with("After 1 wrong move in 0:40."));
        assert!(result_texts(false, 3, 40)
            .2
            .starts_with("After 2 wrong moves"));
    }

    #[test]
    fn stats_text_shows_first_try_rate() {
        let st = db_manager::PuzzleSolveStats {
            finished: 8,
            first_try: 5,
            avg_solve_seconds: Some(41.4),
            missed_open: 3,
        };
        assert_eq!(stats_text(&st), "First try 63% · avg 0:41");
        assert_eq!(stats_text(&Default::default()), "");
    }

    #[test]
    fn missed_puzzle_returns_after_three_others() {
        RUN.with_borrow_mut(|r| {
            *r = Run::default();
            r.loaded = 1;
            r.retry_later.push(("p1".into(), 1));
        });
        assert_eq!(take_due_retry(), None);
        RUN.with_borrow_mut(|r| r.loaded = 4);
        assert_eq!(take_due_retry().as_deref(), Some("p1"));
        assert_eq!(take_due_retry(), None);
    }
}
