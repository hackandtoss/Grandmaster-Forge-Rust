//! Per-attempt detail for the Endgame Trainer and Puzzle Trainer.
//!
//! `endgame_attempts` holds one row per finished endgame drill: whether it passed,
//! whether the user needed help (hints or takebacks), and move accuracy. A drill is
//! *mastered* once it passes without help.
//!
//! `puzzle_solves` holds one row per finished puzzle (time and tries), and
//! `puzzle_misses` lists puzzles not solved on the first try until the user solves
//! them on the first try on a later visit.

use crate::SqliteStore;
use std::collections::HashMap;

/// One finished endgame drill attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct EndgameAttempt {
    pub drill_id: String,
    pub passed: bool,
    pub hints: u32,
    pub takebacks: u32,
    pub user_moves: u32,
    /// Mean move quality 0..=100 over the moves the tablebase could judge.
    pub accuracy: Option<f32>,
    /// Fewest moves that would have done it (tablebase distance to mate at the start).
    pub optimal_moves: Option<u32>,
    pub created_at: String,
}

impl EndgameAttempt {
    /// Passed with no hints and no takebacks.
    pub fn unassisted(&self) -> bool {
        self.passed && self.hints == 0 && self.takebacks == 0
    }
}

/// What the drill list shows for one drill.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EndgameProgress {
    pub attempts: u32,
    /// Passed at least once with help, but not yet on its own.
    pub passed_with_help: bool,
    /// Passed at least once without hints or takebacks.
    pub mastered: bool,
    /// Best accuracy among passed attempts.
    pub best_accuracy: Option<f32>,
}

/// One finished puzzle: solved (possibly after misses) or given up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PuzzleSolve {
    pub puzzle_id: String,
    pub solved: bool,
    /// Wrong moves plus the final right one (1 = first try).
    pub tries: u32,
    pub seconds: u32,
    /// Solver moves played right on this puzzle (each wrong move is one of `tries`).
    pub correct_moves: u32,
    pub created_at: String,
}

impl PuzzleSolve {
    /// Wrong moves played on this puzzle.
    pub fn wrong_moves(&self) -> u32 {
        self.tries.saturating_sub(u32::from(self.solved))
    }
}

/// Totals for the Puzzle Trainer's stats line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PuzzleSolveStats {
    pub finished: u32,
    pub solved: u32,
    pub first_try: u32,
    /// Right moves over all moves played, from puzzles that recorded moves.
    pub move_accuracy: Option<f32>,
    pub fastest_seconds: Option<u32>,
    /// Right and total solver moves, from puzzles that recorded moves.
    pub moves_right: u32,
    pub moves_total: u32,
    /// Mean seconds over solved puzzles.
    pub avg_solve_seconds: Option<f32>,
    pub missed_open: u32,
}

impl SqliteStore {
    pub fn init_practice_stats(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS endgame_attempts (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    drill_id TEXT NOT NULL,
                    passed INTEGER NOT NULL,
                    hints INTEGER NOT NULL DEFAULT 0,
                    takebacks INTEGER NOT NULL DEFAULT 0,
                    user_moves INTEGER NOT NULL DEFAULT 0,
                    accuracy REAL,
                    optimal_moves INTEGER,
                    created_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_endgame_attempts_drill
                    ON endgame_attempts(drill_id);
                CREATE TABLE IF NOT EXISTS puzzle_solves (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    puzzle_id TEXT NOT NULL,
                    solved INTEGER NOT NULL,
                    tries INTEGER NOT NULL,
                    seconds INTEGER NOT NULL,
                    created_at TEXT NOT NULL,
                    correct_moves INTEGER NOT NULL DEFAULT 0,
                    wrong_moves INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX IF NOT EXISTS idx_puzzle_solves_puzzle
                    ON puzzle_solves(puzzle_id);
                CREATE TABLE IF NOT EXISTS puzzle_misses (
                    puzzle_id TEXT PRIMARY KEY,
                    misses INTEGER NOT NULL DEFAULT 1,
                    first_missed_at TEXT NOT NULL,
                    last_missed_at TEXT NOT NULL
                );",
            )
            .map_err(|e| e.to_string())?;
        // Tables made before moves were counted.
        for col in ["correct_moves", "wrong_moves"] {
            let has: bool = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('puzzle_solves') WHERE name = ?1",
                    [col],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|e| e.to_string())?
                > 0;
            if !has {
                self.conn
                    .execute_batch(&format!(
                        "ALTER TABLE puzzle_solves ADD COLUMN {col} INTEGER NOT NULL DEFAULT 0"
                    ))
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub fn record_endgame_attempt(&self, a: &EndgameAttempt) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO endgame_attempts
                    (drill_id, passed, hints, takebacks, user_moves, accuracy, optimal_moves, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    a.drill_id,
                    a.passed,
                    a.hints,
                    a.takebacks,
                    a.user_moves,
                    a.accuracy.map(f64::from),
                    a.optimal_moves,
                    a.created_at
                ],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Progress per drill id, from every recorded attempt.
    pub fn endgame_progress(&self) -> Result<HashMap<String, EndgameProgress>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT drill_id, COUNT(*),
                        MAX(passed AND (hints > 0 OR takebacks > 0)),
                        MAX(passed AND hints = 0 AND takebacks = 0),
                        MAX(CASE WHEN passed THEN accuracy END)
                 FROM endgame_attempts GROUP BY drill_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    EndgameProgress {
                        attempts: r.get(1)?,
                        passed_with_help: r.get::<_, i64>(2)? != 0,
                        mastered: r.get::<_, i64>(3)? != 0,
                        best_accuracy: r.get::<_, Option<f64>>(4)?.map(|v| v as f32),
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Records a finished puzzle. A puzzle not solved on the first try goes on the
    /// missed list; solving a listed puzzle on the first try takes it off.
    pub fn record_puzzle_solve(&self, s: &PuzzleSolve) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO puzzle_solves
                    (puzzle_id, solved, tries, seconds, created_at, correct_moves, wrong_moves)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    s.puzzle_id,
                    s.solved,
                    s.tries,
                    s.seconds,
                    s.created_at,
                    s.correct_moves,
                    s.wrong_moves()
                ],
            )
            .map_err(|e| e.to_string())?;
        let first_try = s.solved && s.tries <= 1;
        let sql = if first_try {
            "DELETE FROM puzzle_misses WHERE puzzle_id = ?1"
        } else {
            "INSERT INTO puzzle_misses (puzzle_id, misses, first_missed_at, last_missed_at)
             VALUES (?1, 1, ?2, ?2)
             ON CONFLICT(puzzle_id) DO UPDATE SET
                misses = misses + 1, last_missed_at = excluded.last_missed_at"
        };
        let result = if first_try {
            self.conn.execute(sql, rusqlite::params![s.puzzle_id])
        } else {
            self.conn
                .execute(sql, rusqlite::params![s.puzzle_id, s.created_at])
        };
        result.map(|_| ()).map_err(|e| e.to_string())
    }

    /// Missed puzzles, the longest-waiting first.
    pub fn missed_puzzle_ids(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT puzzle_id FROM puzzle_misses ORDER BY last_missed_at, puzzle_id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn puzzle_solve_stats(&self) -> Result<PuzzleSolveStats, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(solved), 0),
                        COALESCE(SUM(solved AND tries <= 1), 0),
                        AVG(CASE WHEN solved THEN seconds END),
                        MIN(CASE WHEN solved THEN seconds END),
                        COALESCE(SUM(correct_moves), 0),
                        COALESCE(SUM(CASE WHEN correct_moves + wrong_moves > 0
                                          THEN wrong_moves END), 0),
                        (SELECT COUNT(*) FROM puzzle_misses)
                 FROM puzzle_solves",
                [],
                |r| {
                    let right: i64 = r.get(5)?;
                    let wrong: i64 = r.get(6)?;
                    Ok(PuzzleSolveStats {
                        finished: r.get(0)?,
                        solved: r.get(1)?,
                        first_try: r.get(2)?,
                        avg_solve_seconds: r.get::<_, Option<f64>>(3)?.map(|v| v as f32),
                        fastest_seconds: r.get(4)?,
                        move_accuracy: (right + wrong > 0)
                            .then(|| (right as f64 * 100.0 / (right + wrong) as f64) as f32),
                        missed_open: r.get(7)?,
                        moves_right: right.max(0) as u32,
                        moves_total: (right + wrong).max(0) as u32,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TrainingStore;

    fn store() -> SqliteStore {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        s.run_migrations().unwrap();
        s
    }

    fn attempt(passed: bool, hints: u32, accuracy: f32) -> EndgameAttempt {
        EndgameAttempt {
            drill_id: "kq".into(),
            passed,
            hints,
            takebacks: 0,
            user_moves: 9,
            accuracy: Some(accuracy),
            optimal_moves: Some(7),
            created_at: "2026-12-09T20:00:00Z".into(),
        }
    }

    #[test]
    fn a_drill_is_mastered_only_without_help() {
        let s = store();
        s.record_endgame_attempt(&attempt(true, 2, 90.0)).unwrap();
        s.record_endgame_attempt(&attempt(false, 0, 99.0)).unwrap();
        let p = s.endgame_progress().unwrap()["kq"].clone();
        assert_eq!(p.attempts, 2);
        assert!(p.passed_with_help);
        assert!(!p.mastered);
        assert_eq!(p.best_accuracy, Some(90.0));

        s.record_endgame_attempt(&attempt(true, 0, 80.0)).unwrap();
        let p = s.endgame_progress().unwrap()["kq"].clone();
        assert!(p.mastered);
        assert_eq!(p.best_accuracy, Some(90.0));
    }

    #[test]
    fn missed_puzzles_stay_listed_until_solved_first_try() {
        let s = store();
        let solve = |id: &str, solved: bool, tries: u32, at: &str| PuzzleSolve {
            puzzle_id: id.into(),
            solved,
            tries,
            seconds: 30,
            // Two-move puzzles: the right moves of a solve, one fewer when given up.
            correct_moves: if solved { 2 } else { 1 },
            created_at: at.into(),
        };
        s.record_puzzle_solve(&solve("a", true, 3, "2026-12-09T10:00:00Z"))
            .unwrap();
        s.record_puzzle_solve(&solve("b", false, 2, "2026-12-09T09:00:00Z"))
            .unwrap();
        s.record_puzzle_solve(&solve("c", true, 1, "2026-12-09T11:00:00Z"))
            .unwrap();
        assert_eq!(s.missed_puzzle_ids().unwrap(), vec!["b", "a"]);

        // Solving "a" after a miss again keeps it listed; a first-try solve clears it.
        s.record_puzzle_solve(&solve("a", true, 2, "2026-12-09T12:00:00Z"))
            .unwrap();
        assert_eq!(s.missed_puzzle_ids().unwrap(), vec!["b", "a"]);
        s.record_puzzle_solve(&solve("a", true, 1, "2026-12-09T13:00:00Z"))
            .unwrap();
        assert_eq!(s.missed_puzzle_ids().unwrap(), vec!["b"]);

        let st = s.puzzle_solve_stats().unwrap();
        assert_eq!(st.finished, 5);
        assert_eq!(st.first_try, 2);
        assert_eq!(st.missed_open, 1);
        assert_eq!(st.avg_solve_seconds, Some(30.0));
        assert_eq!(st.solved, 4);
        assert_eq!(st.fastest_seconds, Some(30));
        // Right 2+1+2+2+2 = 9; wrong 2+2+0+1+0 = 5.
        assert_eq!(st.move_accuracy, Some(9.0 * 100.0 / 14.0));
    }

    #[test]
    fn old_puzzle_table_gets_move_columns() {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.conn
            .execute_batch(
                "CREATE TABLE puzzle_solves (id INTEGER PRIMARY KEY AUTOINCREMENT,
                 puzzle_id TEXT NOT NULL, solved INTEGER NOT NULL, tries INTEGER NOT NULL,
                 seconds INTEGER NOT NULL, created_at TEXT NOT NULL);
                 INSERT INTO puzzle_solves (puzzle_id, solved, tries, seconds, created_at)
                 VALUES ('x', 1, 2, 10, '2026-12-01');",
            )
            .unwrap();
        s.init_practice_stats().unwrap();
        let st = s.puzzle_solve_stats().unwrap();
        assert_eq!(st.finished, 1);
        assert_eq!(st.move_accuracy, None);
    }
}
