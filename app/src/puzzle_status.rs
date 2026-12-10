//! Puzzle Trainer status text lives in `forge_core::puzzle_text`; this module only
//! adapts the two helpers that take app types (`PuzzleSession`, `Instant`).

use crate::state::PuzzleSession;
use std::time::Instant;

pub(crate) use forge_core::puzzle_text::{
    attempt_summary, fetch_label, fsrs_status_text, pick_reason_text, theme_button_label,
    theme_rows, PendingAttempt,
};

/// First outcome of the puzzle, if not taken yet; `started_at` becomes elapsed seconds.
pub(crate) fn take_attempt(
    recorded: &mut bool,
    puzzle_id: &str,
    solved: bool,
    started_at: Option<Instant>,
) -> Option<PendingAttempt> {
    forge_core::puzzle_text::take_attempt(
        recorded,
        puzzle_id,
        solved,
        started_at.map(|t| t.elapsed().as_secs()),
    )
}

/// "This session: 4 of 5 solved · rating +23" (empty before the first attempt).
pub(crate) fn session_text(s: &PuzzleSession) -> String {
    forge_core::puzzle_text::session_text(s.tried, s.solved, s.rating_change)
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_manager::{PuzzleRecord, SqliteStore, TrainingStore};
    use forge_core::service::ForgeService;

    #[test]
    fn adapters_forward_to_core() {
        assert_eq!(session_text(&PuzzleSession::default()), "");
        let s = PuzzleSession {
            tried: 5,
            solved: 4,
            rating_change: 23,
        };
        assert_eq!(session_text(&s), "This session: 4 of 5 solved · rating +23");
        let mut recorded = false;
        let first = take_attempt(&mut recorded, "p1", false, Some(Instant::now()));
        assert!(first.is_some_and(|a| a.elapsed_secs.is_some()));
        assert!(take_attempt(&mut recorded, "p1", true, None).is_none());
    }

    #[test]
    fn attempt_is_written_once_with_event_conventions() {
        let mut db = SqliteStore::new_in_memory().expect("db");
        db.bootstrap().expect("bootstrap");
        db.insert_puzzle(&PuzzleRecord {
            id: "p1".into(),
            fen: "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1".into(),
            solution_uci: "d1d8".into(),
            theme: "backRankMate".into(),
            difficulty: 800,
        })
        .expect("insert");
        let mut svc = ForgeService::from_store(db, ":memory:", "");
        let mut recorded = false;
        for solved in [false, true] {
            if let Some(a) = take_attempt(&mut recorded, "p1", solved, None) {
                svc.record_puzzle_attempt(&a.puzzle_id, a.solved, a.elapsed_secs)
                    .expect("record");
            }
        }
        let reviews = svc.db.get_review_events_by_type("puzzle").expect("reviews");
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].target_id, "p1");
        assert_eq!(reviews[0].rating, 1, "failed first attempt maps to Again");
        assert_eq!(reviews[0].source, "puzzle_trainer");
        assert_eq!(reviews[0].user_id, "default_user");
        // Missing an 800 puzzle at 1500 costs nearly the full K (32).
        assert_eq!(svc.db.get_puzzle_rating("default_user").unwrap_or(0), 1469);
    }
}
