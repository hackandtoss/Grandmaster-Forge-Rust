//! The puzzle on the board right now: tries, timer, a wrong move held on the board
//! until you press Try again, the result card, and missed puzzles coming back for a
//! second try later in the session.
//!
//! Lives on the UI thread (thread-local); `puzzle_ctrl` calls in at each step.

use crate::*;
use db_manager::{PuzzleSolve, SqliteStore};
use std::cell::RefCell;
use std::time::Instant;

/// A puzzle missed this session comes back after this many other puzzles.
const RETRY_AFTER: u32 = 3;

#[derive(Default)]
struct Run {
    puzzle_id: String,
    /// Wrong moves on the current puzzle.
    wrong: u32,
    /// Right solver moves on the current puzzle (a retry replays none of them).
    correct: u32,
    started: Option<Instant>,
    /// The result for this puzzle was already written.
    finished: bool,
    /// Puzzles loaded this session.
    loaded: u32,
    /// (puzzle id, `loaded` when it was missed) waiting for a second try.
    retry_later: Vec<(String, u32)>,
    /// Board and last-move squares to put back when the user presses Try again.
    pending_restore: Option<(Vec<slint::SharedString>, (i32, i32))>,
    /// Bumped on each new puzzle so a late reply never lands on the wrong board.
    generation: u64,
    /// The opponent's reply waiting to be played, and the square the check is on.
    pending_reply: Option<(ReplyStep, i32)>,
}

/// How long after your move the opponent's reply is played.
const REPLY_DELAY_MS: u64 = 520;

/// The opponent's reply, played a moment after the solver's move.
pub(crate) struct ReplyStep {
    pub pieces: Vec<slint::SharedString>,
    pub last: (i32, i32),
    pub anim: Option<crate::util::MoveAnimSpec>,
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

/// "2 of 3 moves right (67%)", or "" before any move.
pub(crate) fn moves_text(correct: u32, wrong: u32) -> String {
    let total = correct + wrong;
    if total == 0 {
        return String::new();
    }
    let pct = (correct as f32 * 100.0 / total as f32).round() as u32;
    format!(
        "{correct} of {total} move{} right ({pct}%)",
        if total == 1 { "" } else { "s" }
    )
}

/// Result card: (kind, title, detail) for a finished puzzle.
pub(crate) fn result_texts(
    solved: bool,
    correct: u32,
    wrong: u32,
    secs: u64,
) -> (&'static str, String, String) {
    let time = clock(secs);
    let moves = moves_text(correct, wrong);
    match (solved, wrong == 0) {
        (true, true) => (
            "solved",
            "Solved on the first try!".to_string(),
            format!("Every move right ({moves}) in {time}."),
        ),
        (true, false) => (
            "solved-late",
            "Solved".to_string(),
            format!(
                "{moves} in {time}. It goes on your missed list, so you get another shot at solving it with no mistakes."
            ),
        ),
        (false, _) => (
            "revealed",
            "Solution shown".to_string(),
            if moves.is_empty() {
                format!("After {time}. It comes back later so you can solve it yourself.")
            } else {
                format!("{moves} in {time}. It comes back later so you can solve it yourself.")
            },
        ),
    }
}

/// "Clean solves 1 of 2 · moves 83% · avg 0:41" from the stored results.
/// A clean solve has no wrong move; move accuracy counts every move played.
pub(crate) fn stats_text(st: &db_manager::PuzzleSolveStats) -> String {
    if st.finished == 0 {
        return String::new();
    }
    let mut parts = vec![format!("Clean solves {} of {}", st.first_try, st.finished)];
    if let Some(acc) = st.move_accuracy {
        parts.push(format!("moves {acc:.0}%"));
    }
    if let Some(avg) = st.avg_solve_seconds {
        parts.push(format!("avg {}", clock(avg.round() as u64)));
    }
    parts.join(" · ")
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
        r.correct = 0;
        r.started = Some(Instant::now());
        r.finished = false;
        r.loaded += 1;
        r.pending_restore = None;
        r.pending_reply = None;
        r.generation += 1;
        r.retry_later.retain(|(id, _)| id != puzzle_id);
    });
    let b = bridge(app);
    b.set_tries(1);
    b.set_elapsed(0);
    b.set_replying(false);
    crate::util::cancel_puzzle_anim(app);
    b.set_running(true);
    b.set_flashing(false);
    b.set_badge_square(-1);
    b.set_badge_kind("".into());
    b.set_result("".into());
}

/// A new-puzzle load is starting: drop any waiting opponent reply (and its timer) and
/// stop the clock without recording a result, so a failed load leaves nothing stale.
pub(crate) fn cancel_pending(app: &AppWindow) {
    cancel_state();
    let b = bridge(app);
    b.set_replying(false);
    b.set_running(false);
}

fn cancel_state() {
    RUN.with_borrow_mut(|r| {
        r.generation += 1;
        r.pending_reply = None;
        r.pending_restore = None;
        r.started = None;
    });
}

/// The solver's move was right: count it, and mark it on the board when `to_square` >= 0.
pub(crate) fn on_correct(app: &AppWindow, to_square: i32) {
    RUN.with_borrow_mut(|r| r.correct += 1);
    if to_square < 0 {
        return;
    }
    let b = bridge(app);
    b.set_badge_square(to_square);
    b.set_badge_kind("Correct".into());
}

/// Play the opponent's reply after a short pause; the board waits meanwhile.
/// The check stays on `solver_to` unless the reply captured there.
pub(crate) fn play_reply_later(app: &AppWindow, step: ReplyStep, solver_to: i32) {
    let generation = RUN.with_borrow_mut(|r| {
        r.pending_reply = Some((step, solver_to));
        r.generation
    });
    bridge(app).set_replying(true);
    let app_weak = app.as_weak();
    slint::Timer::single_shot(
        std::time::Duration::from_millis(REPLY_DELAY_MS),
        move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if RUN.with_borrow(|r| r.generation) == generation {
                apply_pending_reply(&app, true);
            }
        },
    );
}

/// Put the waiting reply on the board (gliding in when `animate`).
fn apply_pending_reply(app: &AppWindow, animate: bool) {
    let Some((step, solver_to)) = RUN.with_borrow_mut(|r| r.pending_reply.take()) else {
        return;
    };
    let b = bridge(app);
    b.set_replying(false);
    if step.last.1 == solver_to {
        b.set_badge_square(-1);
        b.set_badge_kind("".into());
    }
    app.set_puzzle_last_move_from(step.last.0);
    app.set_puzzle_last_move_to(step.last.1);
    app.set_puzzle_board_pieces(slint::ModelRc::from(std::rc::Rc::new(
        slint::VecModel::from(step.pieces),
    )));
    match step.anim {
        Some(spec) if animate => crate::util::start_puzzle_anim(app, spec),
        _ => {}
    }
}

/// Keep the wrong move on the board with a red cross until the user presses Try again.
/// `wrong_pieces` is the board after the wrong move, `restore` the puzzle position.
pub(crate) fn on_wrong(
    app: &AppWindow,
    from: i32,
    to: i32,
    wrong_pieces: Vec<slint::SharedString>,
    restore: Vec<slint::SharedString>,
    restore_last: (i32, i32),
) {
    let wrong = RUN.with_borrow_mut(|r| {
        r.wrong += 1;
        r.pending_restore = Some((restore, restore_last));
        r.wrong
    });
    let b = bridge(app);
    b.set_tries(wrong as i32 + 1);
    b.set_flashing(true);
    b.set_badge_square(to);
    b.set_badge_kind("Wrong".into());
    app.set_puzzle_last_move_from(from);
    app.set_puzzle_last_move_to(to);
    app.set_puzzle_board_pieces(slint::ModelRc::from(std::rc::Rc::new(
        slint::VecModel::from(wrong_pieces),
    )));
}

/// Try again: put the position from before the wrong move back.
pub(crate) fn retry(app: &AppWindow) {
    let Some((restore, last)) = RUN.with_borrow_mut(|r| r.pending_restore.take()) else {
        return;
    };
    let b = bridge(app);
    b.set_flashing(false);
    b.set_badge_square(-1);
    b.set_badge_kind("".into());
    app.set_puzzle_last_move_from(last.0);
    app.set_puzzle_last_move_to(last.1);
    app.set_puzzle_board_pieces(slint::ModelRc::from(std::rc::Rc::new(
        slint::VecModel::from(restore),
    )));
    app.set_puzzle_status(
        format!(
            "Your move again (try {}). Take your time.",
            RUN.with_borrow(|r| r.wrong + 1)
        )
        .into(),
    );
}

/// The puzzle ended (solved or solution shown): stop the clock, show the result,
/// store it, and queue a second try if it was not solved first time.
pub(crate) fn on_finished(app: &AppWindow, db_path: &str, solved: bool) {
    // Settle the board first: a wrong move goes back, a waiting reply is played.
    if RUN.with_borrow(|r| !r.finished && r.pending_restore.is_some()) {
        let status = app.get_puzzle_status();
        retry(app);
        app.set_puzzle_status(status);
    }
    if RUN.with_borrow(|r| !r.finished) {
        apply_pending_reply(app, false);
    }
    let Some((id, tries, correct, wrong, secs)) = RUN.with_borrow_mut(|r| {
        if r.finished || r.puzzle_id.is_empty() {
            return None;
        }
        r.finished = true;
        r.pending_restore = None;
        r.generation += 1;
        let secs = r.started.map_or(0, |t| t.elapsed().as_secs());
        let tries = r.wrong + u32::from(solved);
        if !(solved && r.wrong == 0) {
            let loaded = r.loaded;
            r.retry_later.push((r.puzzle_id.clone(), loaded));
        }
        Some((r.puzzle_id.clone(), tries.max(1), r.correct, r.wrong, secs))
    }) else {
        return;
    };
    let b = bridge(app);
    b.set_running(false);
    b.set_flashing(false);
    b.set_replying(false);
    if !solved {
        b.set_badge_square(-1);
        b.set_badge_kind("".into());
    }
    b.set_elapsed(secs as i32);
    b.set_tries(tries as i32);
    let (kind, title, detail) = result_texts(solved, correct, wrong, secs);
    b.set_result(kind.into());
    b.set_result_title(title.into());
    b.set_result_detail(detail.into());
    if let Ok(db) = SqliteStore::new(db_path) {
        let solve = PuzzleSolve {
            puzzle_id: id,
            solved,
            tries,
            seconds: secs.min(u64::from(u32::MAX)) as u32,
            correct_moves: correct,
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
        assert_eq!(result_texts(true, 3, 0, 23).0, "solved");
        assert_eq!(
            result_texts(true, 3, 0, 23).2,
            "Every move right (3 of 3 moves right (100%)) in 0:23."
        );
        // First move right, second wrong, then right: 2 of 3, not "0% first try".
        let late = result_texts(true, 2, 1, 65);
        assert_eq!(late.0, "solved-late");
        assert!(late.2.starts_with("2 of 3 moves right (67%) in 1:05."));
        assert!(result_texts(false, 0, 0, 40).2.starts_with("After 0:40."));
        assert!(result_texts(false, 1, 2, 40)
            .2
            .starts_with("1 of 3 moves right (33%)"));
        assert_eq!(moves_text(1, 0), "1 of 1 move right (100%)");
    }

    #[test]
    fn stats_text_shows_clean_solves_and_move_accuracy() {
        let st = db_manager::PuzzleSolveStats {
            finished: 8,
            solved: 7,
            first_try: 5,
            move_accuracy: Some(83.4),
            fastest_seconds: Some(9),
            avg_solve_seconds: Some(41.4),
            missed_open: 3,
            ..Default::default()
        };
        assert_eq!(
            stats_text(&st),
            "Clean solves 5 of 8 · moves 83% · avg 0:41"
        );
        assert_eq!(stats_text(&Default::default()), "");
    }

    #[test]
    fn cancel_drops_waiting_reply_and_invalidates_timer() {
        let gen_before = RUN.with_borrow_mut(|r| {
            *r = Run::default();
            r.pending_reply = Some((
                ReplyStep {
                    pieces: vec![],
                    last: (0, 1),
                    anim: None,
                },
                1,
            ));
            r.pending_restore = Some((vec![], (0, 0)));
            r.started = Some(Instant::now());
            r.generation
        });
        cancel_state();
        RUN.with_borrow(|r| {
            assert!(r.generation > gen_before);
            assert!(r.pending_reply.is_none());
            assert!(r.pending_restore.is_none());
            assert!(r.started.is_none());
        });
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
