//! Pure training decisions behind the puzzle pages, kept out of the Slint
//! controllers so they can be tested: grading a solver move, the second-try queue,
//! result-card and run-summary text, and which position a visualization drill uses.
//!
//! Nothing here touches the UI, the clock or the database. Elapsed time comes in as
//! plain numbers and randomness as an [`Rng`].

use crate::drills::{
    accuracy_pct, follow_task, format_clock, FollowTask, Rng, RushMiss, RushRun, StreakRun,
};
use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Move, Position};

/// The standard starting position.
pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

// ------------------------------------------------------------- move grading

/// How a move typed or clicked by the solver compares with the stored solution.
pub enum MoveGrade {
    /// Not a legal move in the position (or not parseable): nothing is counted.
    Illegal,
    /// A legal move that is not the solution.
    Wrong,
    /// The solution move, or (on the last step) any move that mates.
    Right {
        /// The move in the position it was played from.
        mv: Move,
        /// Its UCI text in standard castling notation.
        played: String,
    },
}

/// Grade `uci_try` in `chess` against the `expected` solution move. On the last
/// solution step any checkmating move is accepted too.
pub fn grade_move(chess: &Chess, expected: &str, is_last: bool, uci_try: &str) -> MoveGrade {
    let Some(mv) = uci_try
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(chess).ok())
    else {
        return MoveGrade::Illegal;
    };
    let played = Uci::from_move(&mv, CastlingMode::Standard).to_string();
    let alt_mate = is_last
        && chess
            .clone()
            .play(&mv)
            .is_ok_and(|next| next.is_checkmate());
    if played != expected && !alt_mate {
        MoveGrade::Wrong
    } else {
        MoveGrade::Right { mv, played }
    }
}

/// What the opponent does after a right solver move.
pub enum OpponentReply {
    /// The solution ends here.
    None,
    /// Play this stored reply (UCI text, and the move in the current position).
    Play { uci: String, mv: Move },
    /// The stored reply cannot be played: count the puzzle as solved.
    Corrupt,
}

/// The stored reply at `index` in `solution`, checked against `chess` (the position
/// after the solver's move).
pub fn opponent_reply(chess: &Chess, solution: &[String], index: usize) -> OpponentReply {
    let Some(reply) = solution.get(index) else {
        return OpponentReply::None;
    };
    match reply
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(chess).ok())
    {
        Some(mv) => OpponentReply::Play {
            uci: reply.clone(),
            mv,
        },
        None => OpponentReply::Corrupt,
    }
}

/// Tries to store for a finished puzzle: wrong moves plus the solving try, at least 1.
pub fn finished_tries(solved: bool, wrong: u32) -> u32 {
    (wrong + u32::from(solved)).max(1)
}

/// A puzzle that was not solved cleanly comes back for a second try.
pub fn needs_second_try(solved: bool, wrong: u32) -> bool {
    !(solved && wrong == 0)
}

/// Leaving a puzzle mid-way counts as unsolved only after a wrong move.
pub fn abandon_counts_as_miss(finished: bool, wrong: u32, has_puzzle: bool) -> bool {
    !finished && wrong > 0 && has_puzzle
}

/// Status line after Try again: "Your move again (try 2). Take your time."
pub fn try_again_status(wrong: u32) -> String {
    format!("Your move again (try {}). Take your time.", wrong + 1)
}

// ---------------------------------------------------------- second-try queue

/// A puzzle missed this session comes back after this many other puzzles.
pub const RETRY_AFTER: u32 = 3;

/// Missed puzzles waiting for a second try, oldest first.
#[derive(Debug, Default, Clone)]
pub struct RetryQueue {
    /// Puzzles loaded this session.
    loaded: u32,
    /// (puzzle id, `loaded` when it was missed).
    waiting: Vec<(String, u32)>,
}

impl RetryQueue {
    /// A puzzle was put on the board: it counts as loaded, and a puzzle being played
    /// is no longer waiting.
    pub fn on_loaded(&mut self, puzzle_id: &str) {
        self.loaded += 1;
        self.waiting.retain(|(id, _)| id != puzzle_id);
    }

    /// The puzzle just played was missed: queue it for later.
    pub fn push_missed(&mut self, puzzle_id: &str) {
        self.waiting.push((puzzle_id.to_string(), self.loaded));
    }

    /// The first missed puzzle that has waited long enough, removed from the queue.
    pub fn take_due(&mut self) -> Option<String> {
        let loaded = self.loaded;
        let pos = self
            .waiting
            .iter()
            .position(|(_, at)| loaded.saturating_sub(*at) >= RETRY_AFTER)?;
        Some(self.waiting.remove(pos).0)
    }

    /// Puzzles loaded so far this session.
    pub fn loaded(&self) -> u32 {
        self.loaded
    }

    /// Puzzles waiting for a second try.
    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

// ------------------------------------------------------- puzzle result texts

/// "1:05" for 65 seconds.
pub fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// "2 of 3 moves right (67%)", or "" before any move.
pub fn moves_text(correct: u32, wrong: u32) -> String {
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
pub fn result_texts(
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
pub fn stats_text(st: &db_manager::PuzzleSolveStats) -> String {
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

// ------------------------------------------------------- drill run summaries

/// Everything the Puzzle Rush / Streak summary screen and the saved run need.
#[derive(Debug, Clone, PartialEq)]
pub struct RunSummary {
    pub mode: &'static str,
    pub variant: String,
    pub score: i64,
    pub details_json: String,
    /// Puzzles attempted (a run with none is not saved).
    pub attempted: u32,
    pub detail_text: String,
    pub misses: Vec<RushMiss>,
    pub title: String,
}

/// Summary of a finished Puzzle Rush; `reason` opens the detail text.
pub fn rush_summary(r: &RushRun, reason: &str, duration_secs: u32) -> RunSummary {
    RunSummary {
        mode: "rush",
        variant: r.mode.key().to_string(),
        score: r.score(),
        details_json: r.details_json(duration_secs),
        attempted: r.solved + r.strikes,
        detail_text: format!(
            "{reason}\nSolved {} puzzle(s) with {} strike(s) in {}. The ladder reached about {}.",
            r.solved,
            r.strikes,
            format_clock(duration_secs),
            r.target_rating()
        ),
        misses: r.misses.clone(),
        title: format!("Puzzle Rush - {}", r.mode.label()),
    }
}

/// Summary of a finished Puzzle Streak; `failed` is the puzzle that ended it.
pub fn streak_summary(
    s: &StreakRun,
    failed: Option<&RushMiss>,
    reason: &str,
    duration_secs: u32,
) -> RunSummary {
    let misses: Vec<RushMiss> = failed.cloned().into_iter().collect();
    RunSummary {
        mode: "streak",
        variant: "streak".to_string(),
        score: s.score(),
        details_json: s.details_json(duration_secs, failed.map(|m| m.puzzle_id.as_str())),
        attempted: s.streak + misses.len() as u32,
        detail_text: format!(
            "{reason}\nStreak of {} in {}. Difficulty climbed from about {} to {}.",
            s.streak,
            format_clock(duration_secs),
            s.start_rating,
            s.target_rating()
        ),
        misses,
        title: "Puzzle Streak".to_string(),
    }
}

/// Summary miss row: (title, detail) for the `i`-th (0-based) missed puzzle.
pub fn miss_row_text(i: usize, m: &RushMiss) -> (String, String) {
    (
        format!("Miss {} - rated {}", i + 1, m.rating),
        m.puzzle_id.replace("lichess_", ""),
    )
}

/// True when a saved run beat the previous best (a score of 0 never does).
pub fn is_new_best(score: i64, best_before: Option<i64>) -> bool {
    score > 0 && best_before.is_none_or(|b| score > b)
}

/// Whole seconds left and the remaining fraction for a countdown of `limit` seconds.
pub fn countdown(elapsed_ms: u64, limit: u32) -> (u32, f32) {
    let total_ms = u64::from(limit) * 1000;
    let left_ms = total_ms.saturating_sub(elapsed_ms);
    (
        left_ms.div_ceil(1000) as u32,
        left_ms as f32 / total_ms.max(1) as f32,
    )
}

/// Coordinates summary detail line.
pub fn coords_summary_detail(
    correct: u32,
    wrong: u32,
    accuracy_pct: u32,
    round_secs: u32,
) -> String {
    format!("{correct} correct, {wrong} wrong ({accuracy_pct}% accuracy) in {round_secs} seconds.")
}

/// Recall summary detail line.
pub fn recall_summary_detail(correct: u32, total: u32, memorize_secs: u32) -> String {
    format!(
        "{}% correct with {} seconds to memorize. The position is shown again on the board.",
        accuracy_pct(correct, total),
        memorize_secs
    )
}

/// Follow-the-moves summary detail text.
pub fn follow_summary_detail(moves_text: &str, moves: usize, correct: u32, total: u32) -> String {
    format!(
        "{moves_text}\n{moves}-move sequence, {}% correct. The board now shows the final position.",
        accuracy_pct(correct, total)
    )
}

// -------------------------------------------------------- visualization picks

fn is_valid_fen(fen: &str) -> bool {
    fen.parse::<Fen>()
        .ok()
        .and_then(|f| f.into_position::<Chess>(CastlingMode::Standard).ok())
        .is_some()
}

/// Position for a visualization drill, plus a note when the requested `source`
/// ("start", "repertoire", anything else = puzzles) had to fall back.
///
/// `puzzles_near(rating)` returns candidate puzzle FENs around a rating and
/// `repertoire_fen()` a random repertoire position; both are only called when needed.
/// The rating target is drawn from `rng` (500..2300) and so is the candidate.
pub fn pick_fen(
    source: &str,
    rng: &mut Rng,
    mut puzzles_near: impl FnMut(i32) -> Vec<String>,
    repertoire_fen: impl FnOnce() -> Option<String>,
) -> (String, Option<String>) {
    let mut from_puzzle = |rng: &mut Rng| -> Option<String> {
        let target = 500 + rng.below(1800) as i32;
        let mut cands = puzzles_near(target);
        if cands.is_empty() {
            return None;
        }
        let i = rng.below(cands.len());
        Some(cands.swap_remove(i))
    };
    match source {
        "start" => (START_FEN.to_string(), None),
        "repertoire" => match repertoire_fen() {
            Some(f) if is_valid_fen(&f) => (f, None),
            _ => (
                from_puzzle(rng).unwrap_or_else(|| START_FEN.to_string()),
                Some("No repertoire positions yet - used a puzzle position.".to_string()),
            ),
        },
        _ => match from_puzzle(rng) {
            Some(f) => (f, None),
            None => (
                START_FEN.to_string(),
                Some("No puzzles stored - used the start position.".to_string()),
            ),
        },
    }
}

/// Build the follow-the-moves task for a picked position, falling back to the start
/// position when it has no usable line. `None` when even that fails.
pub fn follow_task_for(
    picked: (String, Option<String>),
    moves: usize,
    rng: &mut Rng,
) -> Option<(FollowTask, Option<String>)> {
    let (fen, note) = picked;
    if let Some(task) = follow_task(&fen, moves, rng) {
        return Some((task, note));
    }
    let note = Some("That position had no usable line - used the start position.".to_string());
    follow_task(START_FEN, moves, rng).map(|task| (task, note))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drills::RushMode;

    const BACK_RANK: &str = "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1";

    fn chess(fen: &str) -> Chess {
        fen.parse::<Fen>()
            .unwrap()
            .into_position(CastlingMode::Standard)
            .unwrap()
    }

    #[test]
    fn grading_accepts_solution_rejects_wrong_and_illegal() {
        let c = chess(BACK_RANK);
        assert!(matches!(
            grade_move(&c, "d1d8", true, "d1d8"),
            MoveGrade::Right { played, .. } if played == "d1d8"
        ));
        assert!(matches!(
            grade_move(&c, "d1d8", false, "d1d7"),
            MoveGrade::Wrong
        ));
        assert!(matches!(
            grade_move(&c, "d1d8", true, "d1d7"),
            MoveGrade::Wrong
        ));
        assert!(matches!(
            grade_move(&c, "d1d8", true, "d1d9"),
            MoveGrade::Illegal
        ));
        assert!(matches!(
            grade_move(&c, "d1d8", true, "e5e6"),
            MoveGrade::Illegal
        ));
        assert!(matches!(
            grade_move(&c, "d1d8", true, ""),
            MoveGrade::Illegal
        ));
    }

    #[test]
    fn any_mate_counts_on_the_last_step_only() {
        // Two rooks: Ra8 and Rb8 both mate; the stored solution is Ra8.
        let c = chess("6k1/5ppp/8/8/8/8/1R3PPP/R5K1 w - - 0 1");
        assert!(matches!(
            grade_move(&c, "a1a8", true, "b2b8"),
            MoveGrade::Right { .. }
        ));
        // Not the last step: an alternative mating move is still wrong.
        assert!(matches!(
            grade_move(&c, "a1a8", false, "b2b8"),
            MoveGrade::Wrong
        ));
    }

    #[test]
    fn opponent_reply_plays_stores_or_flags_corrupt() {
        let sol: Vec<String> = ["d1d8", "g8f8"].iter().map(|s| s.to_string()).collect();
        let after = chess("6k1/5ppp/8/8/8/8/5PPP/3R2K1 b - - 0 1");
        assert!(matches!(
            opponent_reply(&after, &sol, 2),
            OpponentReply::None
        ));
        assert!(matches!(
            opponent_reply(&after, &sol, 1),
            OpponentReply::Play { uci, .. } if uci == "g8f8"
        ));
        let bad: Vec<String> = ["d1d8", "a1a2"].iter().map(|s| s.to_string()).collect();
        assert!(matches!(
            opponent_reply(&after, &bad, 1),
            OpponentReply::Corrupt
        ));
    }

    #[test]
    fn finishing_rules() {
        assert_eq!(finished_tries(true, 0), 1);
        assert_eq!(finished_tries(true, 2), 3);
        assert_eq!(finished_tries(false, 0), 1);
        assert_eq!(finished_tries(false, 2), 2);
        assert!(!needs_second_try(true, 0));
        assert!(needs_second_try(true, 1));
        assert!(needs_second_try(false, 0));
        assert!(abandon_counts_as_miss(false, 1, true));
        assert!(!abandon_counts_as_miss(true, 1, true));
        assert!(!abandon_counts_as_miss(false, 0, true));
        assert!(!abandon_counts_as_miss(false, 1, false));
        assert_eq!(
            try_again_status(1),
            "Your move again (try 2). Take your time."
        );
    }

    #[test]
    fn missed_puzzle_returns_after_three_others() {
        let mut q = RetryQueue::default();
        q.on_loaded("p1");
        q.push_missed("p1");
        assert_eq!(q.take_due(), None);
        for id in ["a", "b"] {
            q.on_loaded(id);
        }
        assert_eq!(q.take_due(), None, "only two others so far");
        q.on_loaded("c");
        assert_eq!(q.take_due().as_deref(), Some("p1"));
        assert_eq!(q.take_due(), None);
        assert!(q.is_empty());
        assert_eq!(q.loaded(), 4);
    }

    #[test]
    fn retry_queue_serves_oldest_due_first_and_drops_replayed() {
        let mut q = RetryQueue::default();
        q.on_loaded("p1");
        q.push_missed("p1");
        q.on_loaded("p2");
        q.push_missed("p2");
        assert_eq!(q.len(), 2);
        q.on_loaded("x");
        q.on_loaded("y");
        q.on_loaded("z");
        // p1 waited 5 loads, p2 waited 4: both due, oldest first.
        assert_eq!(q.take_due().as_deref(), Some("p1"));
        // Loading p2 by other means removes it from the queue.
        q.on_loaded("p2");
        assert_eq!(q.take_due(), None);
        assert!(q.is_empty());
    }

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
        assert_eq!(late.1, "Solved");
        assert!(late.2.starts_with("2 of 3 moves right (67%) in 1:05."));
        let shown = result_texts(false, 0, 0, 40);
        assert_eq!(shown.0, "revealed");
        assert_eq!(shown.1, "Solution shown");
        assert_eq!(
            shown.2,
            "After 0:40. It comes back later so you can solve it yourself."
        );
        assert!(result_texts(false, 1, 2, 40)
            .2
            .starts_with("1 of 3 moves right (33%)"));
        assert_eq!(moves_text(1, 0), "1 of 1 move right (100%)");
        assert_eq!(moves_text(0, 0), "");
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
    fn rush_summary_text_and_saved_fields() {
        let mut r = RushRun::new(RushMode::Timed3, 1500);
        r.record_solve();
        r.record_strike("lichess_abc", 910);
        let s = rush_summary(&r, "Time's up!", 65);
        assert_eq!(s.mode, "rush");
        assert_eq!(s.variant, r.mode.key());
        assert_eq!(s.score, 1);
        assert_eq!(s.attempted, 2);
        assert_eq!(s.title, format!("Puzzle Rush - {}", r.mode.label()));
        assert_eq!(
            s.detail_text,
            format!(
                "Time's up!\nSolved 1 puzzle(s) with 1 strike(s) in 1:05. The ladder reached about {}.",
                r.target_rating()
            )
        );
        assert_eq!(s.details_json, r.details_json(65));
        assert_eq!(s.misses, r.misses);
        assert_eq!(
            miss_row_text(0, &s.misses[0]),
            ("Miss 1 - rated 910".into(), "abc".into())
        );
    }

    #[test]
    fn streak_summary_counts_the_failed_puzzle_as_attempted() {
        let mut st = StreakRun::new(1500);
        st.record_solve();
        st.record_solve();
        let miss = RushMiss {
            puzzle_id: "p9".into(),
            rating: 700,
        };
        let s = streak_summary(&st, Some(&miss), "Mistake - streak over.", 125);
        assert_eq!(s.mode, "streak");
        assert_eq!(s.variant, "streak");
        assert_eq!(s.score, 2);
        assert_eq!(s.attempted, 3);
        assert_eq!(s.misses, vec![miss.clone()]);
        assert_eq!(
            s.detail_text,
            format!(
                "Mistake - streak over.\nStreak of 2 in 2:05. Difficulty climbed from about {} to {}.",
                st.start_rating,
                st.target_rating()
            )
        );
        assert_eq!(s.details_json, st.details_json(125, Some("p9")));
        let none = streak_summary(&st, None, "Run ended.", 5);
        assert_eq!(none.attempted, 2);
        assert!(none.misses.is_empty());
    }

    #[test]
    fn new_best_and_countdown() {
        assert!(is_new_best(3, None));
        assert!(is_new_best(4, Some(3)));
        assert!(!is_new_best(3, Some(3)));
        assert!(!is_new_best(0, None));
        assert_eq!(countdown(0, 30), (30, 1.0));
        let (left, frac) = countdown(29_100, 30);
        assert_eq!(left, 1);
        assert!(frac > 0.0 && frac < 0.05);
        assert_eq!(countdown(99_000, 30), (0, 0.0));
    }

    #[test]
    fn drill_summary_detail_texts() {
        assert_eq!(
            coords_summary_detail(12, 3, 80, 30),
            "12 correct, 3 wrong (80% accuracy) in 30 seconds."
        );
        assert_eq!(
            recall_summary_detail(3, 5, 6),
            "60% correct with 6 seconds to memorize. The position is shown again on the board."
        );
        assert_eq!(
            follow_summary_detail("1. e4 e5", 2, 1, 2),
            "1. e4 e5\n2-move sequence, 50% correct. The board now shows the final position."
        );
    }

    #[test]
    fn pick_fen_is_deterministic_for_a_seed_and_uses_rng_for_rating_and_choice() {
        let fens: Vec<String> = ["f1", "f2", "f3", "f4"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let run = |seed: u64| {
            let mut rng = Rng::new(seed);
            let mut asked = Vec::new();
            let got = pick_fen(
                "puzzles",
                &mut rng,
                |t| {
                    asked.push(t);
                    fens.clone()
                },
                || panic!("repertoire not used"),
            );
            (got, asked)
        };
        assert_eq!(run(7), run(7));
        let ((fen, note), asked) = run(7);
        assert!(fens.contains(&fen));
        assert_eq!(note, None);
        assert_eq!(asked.len(), 1);
        assert!((500..2300).contains(&asked[0]));
        // Same draws as the controller made before the move.
        let mut rng = Rng::new(7);
        let target = 500 + rng.below(1800) as i32;
        assert_eq!(asked[0], target);
        assert_eq!(fen, fens[rng.below(fens.len())]);
    }

    #[test]
    fn pick_fen_sources_and_fallbacks() {
        let mut rng = Rng::new(1);
        let none = |_: i32| Vec::<String>::new();
        assert_eq!(
            pick_fen("start", &mut rng, none, || panic!("unused")),
            (START_FEN.to_string(), None)
        );
        let (f, note) = pick_fen("puzzles", &mut rng, none, || None);
        assert_eq!(f, START_FEN);
        assert_eq!(
            note.as_deref(),
            Some("No puzzles stored - used the start position.")
        );
        let rep = "6k1/5ppp/8/8/8/8/5PPP/3R2K1 b - - 0 1".to_string();
        assert_eq!(
            pick_fen("repertoire", &mut rng, none, || Some(rep.clone())),
            (rep.clone(), None)
        );
        // Unusable repertoire FEN falls back to a puzzle, with the note.
        let (f, note) = pick_fen(
            "repertoire",
            &mut rng,
            |_| vec!["puzzle-fen".to_string()],
            || Some("garbage".to_string()),
        );
        assert_eq!(f, "puzzle-fen");
        assert_eq!(
            note.as_deref(),
            Some("No repertoire positions yet - used a puzzle position.")
        );
        let (f, note) = pick_fen("repertoire", &mut rng, none, || None);
        assert_eq!(f, START_FEN);
        assert!(note.is_some());
    }

    #[test]
    fn follow_task_falls_back_to_the_start_position() {
        let mut rng = Rng::new(3);
        let (task, note) = follow_task_for((START_FEN.to_string(), None), 3, &mut rng).unwrap();
        assert_eq!(task.moves_san.len(), 3);
        assert_eq!(note, None);
        // A checkmated position has no line to follow.
        let mated = "7k/6Q1/6K1/8/8/8/8/8 b - - 0 1";
        let (task, note) =
            follow_task_for((mated.to_string(), Some("n".into())), 2, &mut rng).unwrap();
        assert_eq!(task.start_fen, START_FEN);
        assert_eq!(
            note.as_deref(),
            Some("That position had no usable line - used the start position.")
        );
    }
}
