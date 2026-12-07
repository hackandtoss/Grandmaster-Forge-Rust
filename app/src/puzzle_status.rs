//! Pure helpers for the FSRS-scheduled Puzzle Trainer: status text formatting
//! and "record the first outcome exactly once" bookkeeping.

use forge_core::service::{PuzzleSchedulingStats, ScheduledPuzzle};
use std::time::Instant;

/// One puzzle outcome that still has to be written through
/// `ForgeService::record_puzzle_attempt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingAttempt {
    pub(crate) puzzle_id: String,
    pub(crate) solved: bool,
    pub(crate) elapsed_secs: Option<u64>,
}

/// Returns the attempt to record for this outcome, or `None` if the puzzle's
/// first outcome was already taken (`recorded` is flipped on the first call).
pub(crate) fn take_attempt(
    recorded: &mut bool,
    puzzle_id: &str,
    solved: bool,
    started_at: Option<Instant>,
) -> Option<PendingAttempt> {
    if *recorded {
        return None;
    }
    *recorded = true;
    Some(PendingAttempt {
        puzzle_id: puzzle_id.to_string(),
        solved,
        elapsed_secs: started_at.map(|t| t.elapsed().as_secs()),
    })
}

/// "Due review (due 2026-12-03)" / "Weakness: backRankMate, mateIn1" / "New puzzle".
pub(crate) fn pick_reason_text(s: &ScheduledPuzzle) -> String {
    match s.reason.as_str() {
        "due" => match &s.due_date {
            Some(d) => format!("Due review (due {d})"),
            None => "Due review".to_string(),
        },
        "weakness" => format!("Weakness: {}", s.puzzle.theme.replace(',', ", ")),
        "new" => "New puzzle".to_string(),
        other => other.to_string(),
    }
}

/// "Due 3 · New 120 · Learning 4 · Mature 2 · next due 2026-12-09".
pub(crate) fn fsrs_status_text(st: &PuzzleSchedulingStats) -> String {
    let mut out = format!(
        "Due {} · New {} · Learning {} · Mature {}",
        st.due_today, st.new_available, st.learning, st.mature
    );
    if let Some(d) = &st.next_due_date {
        out.push_str(&format!(" · next due {d}"));
    }
    out
}

/// Replace a puzzle-solved/failed status with the rating + next-review summary.
pub(crate) fn attempt_summary(r: &forge_core::service::PuzzleAttemptResult) -> String {
    format!(
        "Rated {} · puzzle rating {} · next review {}",
        r.rating, r.new_puzzle_rating, r.next_due_date
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_manager::{PuzzleRecord, SqliteStore, TrainingStore};
    use forge_core::service::{ForgeService, PuzzleView};

    fn view(theme: &str) -> PuzzleView {
        PuzzleView {
            id: "p1".into(),
            fen: "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1".into(),
            side_to_move: "White".into(),
            theme: theme.into(),
            difficulty: 800,
            solver_moves_count: 1,
        }
    }

    fn sched(reason: &str, due: Option<&str>, theme: &str) -> ScheduledPuzzle {
        ScheduledPuzzle {
            puzzle: view(theme),
            reason: reason.into(),
            due_date: due.map(str::to_string),
            stability: None,
            reps: 0,
        }
    }

    #[test]
    fn pick_reason_text_covers_all_reasons() {
        assert_eq!(
            pick_reason_text(&sched("due", Some("2026-12-03"), "x")),
            "Due review (due 2026-12-03)"
        );
        assert_eq!(pick_reason_text(&sched("due", None, "x")), "Due review");
        assert_eq!(
            pick_reason_text(&sched("weakness", None, "backRankMate,mateIn1")),
            "Weakness: backRankMate, mateIn1"
        );
        assert_eq!(pick_reason_text(&sched("new", None, "x")), "New puzzle");
    }

    #[test]
    fn fsrs_status_text_formats_counts_and_optional_next_due() {
        let mut st = PuzzleSchedulingStats {
            total_puzzles: 130,
            attempted: 6,
            due_today: 3,
            new_available: 120,
            learning: 4,
            mature: 2,
            lapsed: 1,
            next_due_date: Some("2026-12-09".into()),
            puzzle_rating: 1500,
            top_motif: None,
        };
        assert_eq!(
            fsrs_status_text(&st),
            "Due 3 · New 120 · Learning 4 · Mature 2 · next due 2026-12-09"
        );
        st.next_due_date = None;
        assert_eq!(
            fsrs_status_text(&st),
            "Due 3 · New 120 · Learning 4 · Mature 2"
        );
    }

    #[test]
    fn take_attempt_yields_only_the_first_outcome() {
        let mut recorded = false;
        let first = take_attempt(&mut recorded, "p1", false, Some(Instant::now()));
        assert_eq!(first.as_ref().map(|a| a.solved), Some(false));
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
        assert_eq!(svc.db.get_puzzle_rating("default_user").unwrap_or(0), 1490);
    }
}
