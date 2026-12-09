//! Queries behind the Progress page and the Dashboard's daily plan, plus the
//! `daily_plan` table (one row per step of each day's plan).
//!
//! These return raw rows; the aggregation lives in `forge_core::progress` / `plan`.

use crate::{GameRecord, SqliteStore};
use std::collections::HashMap;

pub const CREATE_DAILY_PLAN: &str = "CREATE TABLE IF NOT EXISTS daily_plan (
    day TEXT NOT NULL,
    step TEXT NOT NULL,
    title TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT '',
    target TEXT NOT NULL DEFAULT '',
    goal INTEGER NOT NULL,
    est_min INTEGER NOT NULL,
    plan_minutes INTEGER NOT NULL,
    sort_order INTEGER NOT NULL,
    done_at TEXT,
    PRIMARY KEY (day, step)
)";

/// One stored step of a day's plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRow {
    pub step: String,
    pub title: String,
    pub detail: String,
    pub target: String,
    pub goal: u32,
    pub est_min: u32,
    pub plan_minutes: u32,
    pub done_at: Option<String>,
}

/// A game with its stored accuracy columns (overall, opening, middlegame, endgame).
#[derive(Debug, Clone, PartialEq)]
pub struct GameProgressRow {
    pub id: String,
    pub white: String,
    pub black: String,
    pub result: Option<String>,
    pub played_at: Option<String>,
    pub accuracy: [Option<f64>; 4],
}

/// Counts of today's activity used to tick off the plan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TodayActivity {
    pub line_reviews: u32,
    pub puzzles: u32,
    pub puzzles_solved: u32,
    pub endgames_passed: u32,
    pub games_analysed: u32,
}

impl SqliteStore {
    pub fn ensure_progress_tables(&self) -> Result<(), String> {
        self.conn
            .execute(CREATE_DAILY_PLAN, [])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// (timestamp, rating after the attempt, solved) for every puzzle attempt, oldest first.
    pub fn puzzle_rating_history(&self) -> Result<Vec<(String, f64, bool)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT created_at, score_delta, outcome FROM training_events
                 WHERE kind = 'puzzle' ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let outcome: String = r.get(2)?;
                Ok((
                    r.get::<_, String>(0)?,
                    f64::from(r.get::<_, f32>(1)?),
                    outcome.eq_ignore_ascii_case("correct"),
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// (comma-joined themes of the puzzle, solved) per past attempt of a stored puzzle.
    pub fn puzzle_attempt_themes(&self) -> Result<Vec<(String, bool)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.theme, te.outcome FROM training_events te
                 JOIN puzzles p ON p.id = te.target_id
                 WHERE te.kind = 'puzzle'",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let outcome: String = r.get(1)?;
                Ok((
                    r.get::<_, String>(0)?,
                    outcome.eq_ignore_ascii_case("correct"),
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn games_for_progress(&self) -> Result<Vec<GameProgressRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, white, black, result, played_at,
                        accuracy_overall, accuracy_opening, accuracy_middlegame, accuracy_endgame
                 FROM games ORDER BY played_at ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(GameProgressRow {
                    id: r.get(0)?,
                    white: r.get(1)?,
                    black: r.get(2)?,
                    result: r.get(3)?,
                    played_at: r.get(4)?,
                    accuracy: [r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?],
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Games whose PGN carries `%clk` comments.
    pub fn games_with_clocks(&self) -> Result<Vec<GameRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, source, white, black, result, eco, pgn, played_at
                 FROM games WHERE pgn LIKE '%[%clk %' ORDER BY played_at ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(GameRecord {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    white: r.get(2)?,
                    black: r.get(3)?,
                    result: r.get(4)?,
                    eco: r.get(5)?,
                    pgn: r.get(6)?,
                    played_at: r.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// (timestamp, rating) of real repertoire reviews (`drill` source), oldest first.
    pub fn repertoire_review_history(&self) -> Result<Vec<(String, i32)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT created_at, rating FROM review_events
                 WHERE target_type = 'repertoire_move' AND source = 'drill'
                 ORDER BY created_at ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// (move id, timestamp, rating) of every repertoire move review, any source.
    pub fn repertoire_move_reviews(&self) -> Result<Vec<(i64, String, i32)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT move_id, created_at, rating FROM review_events
                 WHERE target_type = 'repertoire_move' AND move_id IS NOT NULL",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i32>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Required user moves of every course line (the moves a line review tests).
    pub fn line_required_moves(&self) -> Result<Vec<Vec<i64>>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT clm.line_id, clm.move_id FROM course_line_moves clm
                 JOIN repertoire_moves m ON m.id = clm.move_id
                 WHERE clm.is_required = 1 AND m.is_my_move = 1
                 ORDER BY clm.line_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut by_line: HashMap<String, Vec<i64>> = HashMap::new();
        for row in rows {
            let (line, mv) = row.map_err(|e| e.to_string())?;
            by_line.entry(line).or_default().push(mv);
        }
        Ok(by_line.into_values().collect())
    }

    /// Timestamps of everything that counts as training (see `forge_core::progress`).
    pub fn training_timestamps(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT created_at FROM training_events WHERE kind <> 'mistake_tree'
                 UNION ALL SELECT created_at FROM review_events",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut out = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        out.extend(self.drill_run_timestamps()?);
        Ok(out)
    }

    /// Drill runs (Puzzle Rush, Streak, ...) count as training: one timestamp at the
    /// start and one every minute until the run's recorded duration, so a run is
    /// credited roughly its real length under the gap rule.
    fn drill_run_timestamps(&self) -> Result<Vec<String>, String> {
        let has: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='drill_runs'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if has == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare("SELECT started_at, duration_secs FROM drill_runs")
            .map_err(|e| e.to_string())?;
        let runs = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for (start, dur) in runs {
            let dur = dur.clamp(0, 3600);
            let mut offset = 0;
            loop {
                let stamp: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT strftime('%Y-%m-%d %H:%M:%S', ?1, '+' || ?2 || ' seconds')",
                        rusqlite::params![start, offset],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if let Some(s) = stamp {
                    out.push(s);
                }
                if offset >= dur {
                    break;
                }
                offset = (offset + 60).min(dur);
            }
        }
        Ok(out)
    }

    /// Most recent pass time per endgame drill id.
    pub fn endgame_last_passed(&self) -> Result<HashMap<String, String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT target_id, MAX(created_at) FROM training_events
                 WHERE kind = 'endgame_drill' GROUP BY target_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|e| e.to_string())
    }

    /// The newest game the user has not opened in Game Review: (id, white, black, date).
    pub fn latest_unreviewed_game(
        &self,
    ) -> Result<Option<(String, String, String, String)>, String> {
        match self.conn.query_row(
            "SELECT g.id, g.white, g.black, COALESCE(g.played_at, '') FROM games g
             WHERE g.user_reviewed_at IS NULL
             ORDER BY g.played_at DESC, g.id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        ) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// True when the user has opened the game in Game Review.
    pub fn game_is_user_reviewed(&self, game_id: &str) -> bool {
        self.conn
            .query_row(
                "SELECT 1 FROM games WHERE id = ?1 AND user_reviewed_at IS NOT NULL",
                [game_id],
                |_| Ok(()),
            )
            .is_ok()
    }

    /// True when the game has at least one analysed position.
    pub fn game_is_analysed(&self, game_id: &str) -> bool {
        self.conn
            .query_row(
                "SELECT 1 FROM positions WHERE game_id = ?1
                   AND (mistake_class IS NOT NULL OR centipawn_loss IS NOT NULL) LIMIT 1",
                [game_id],
                |_| Ok(()),
            )
            .is_ok()
    }

    /// Activity logged on `day` (`YYYY-MM-DD`, UTC like every event timestamp).
    pub fn activity_on(&self, day: &str) -> Result<TodayActivity, String> {
        let like = format!("{day}%");
        let count = |sql: &str| -> Result<u32, String> {
            self.conn
                .query_row(sql, [&like], |r| r.get::<_, u32>(0))
                .map_err(|e| e.to_string())
        };
        Ok(TodayActivity {
            line_reviews: count(
                "SELECT COUNT(*) FROM training_events WHERE kind = 'line_run'
                 AND created_at LIKE ?1 AND outcome NOT LIKE 'Lesson%'",
            )?,
            puzzles: count(
                "SELECT COUNT(*) FROM training_events WHERE kind = 'puzzle' AND created_at LIKE ?1",
            )?,
            puzzles_solved: count(
                "SELECT COUNT(*) FROM training_events WHERE kind = 'puzzle'
                 AND outcome = 'Correct' AND created_at LIKE ?1",
            )?,
            endgames_passed: count(
                "SELECT COUNT(*) FROM training_events WHERE kind = 'endgame_drill'
                 AND outcome = 'Passed' AND created_at LIKE ?1",
            )?,
            games_analysed: count(
                "SELECT COUNT(*) FROM training_events WHERE kind = 'mistake_tree'
                 AND created_at LIKE ?1",
            )?,
        })
    }

    pub fn plan_rows(&self, day: &str) -> Result<Vec<PlanRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT step, title, detail, target, goal, est_min, plan_minutes, done_at
                 FROM daily_plan WHERE day = ?1 ORDER BY sort_order ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([day], |r| {
                Ok(PlanRow {
                    step: r.get(0)?,
                    title: r.get(1)?,
                    detail: r.get(2)?,
                    target: r.get(3)?,
                    goal: r.get(4)?,
                    est_min: r.get(5)?,
                    plan_minutes: r.get(6)?,
                    done_at: r.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Replace the whole plan of `day` (rows keep their order).
    pub fn replace_plan(&mut self, day: &str, rows: &[PlanRow]) -> Result<(), String> {
        self.run_in_savepoint(|db| {
            db.conn
                .execute("DELETE FROM daily_plan WHERE day = ?1", [day])
                .map_err(|e| e.to_string())?;
            for (i, r) in rows.iter().enumerate() {
                db.conn
                    .execute(
                        "INSERT INTO daily_plan
                         (day, step, title, detail, target, goal, est_min, plan_minutes, sort_order, done_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        rusqlite::params![
                            day,
                            r.step,
                            r.title,
                            r.detail,
                            r.target,
                            r.goal,
                            r.est_min,
                            r.plan_minutes,
                            i as i64,
                            r.done_at
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }

    /// Remember when a step was first seen finished (keeps the tick even if counts change).
    pub fn mark_plan_step_done(&mut self, day: &str, step: &str, at: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE daily_plan SET done_at = ?3 WHERE day = ?1 AND step = ?2 AND done_at IS NULL",
                rusqlite::params![day, step, at],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PositionRecord, ReviewEventRecord, TrainingEventRecord, TrainingStore};

    fn store() -> SqliteStore {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        s.run_migrations().unwrap();
        s
    }

    fn ev(
        kind: &str,
        target: &str,
        outcome: &str,
        delta: f32,
        at: &str,
        n: u32,
    ) -> TrainingEventRecord {
        TrainingEventRecord {
            id: format!("e{n}"),
            user_id: "default_user".into(),
            kind: kind.into(),
            target_id: target.into(),
            outcome: outcome.into(),
            score_delta: delta,
            created_at: at.into(),
        }
    }

    fn game(id: &str, played: &str, pgn: &str) -> GameRecord {
        GameRecord {
            id: id.into(),
            source: "test".into(),
            white: "You".into(),
            black: "Bot".into(),
            result: Some("1-0".into()),
            eco: None,
            pgn: pgn.into(),
            played_at: Some(played.into()),
        }
    }

    fn pos(game_id: &str, ply: u32, class: Option<&str>, cpl: Option<i32>) -> PositionRecord {
        PositionRecord {
            id: format!("{game_id}-{ply}"),
            game_id: game_id.into(),
            ply,
            fen: "8/8/8/8/8/8/8/8 w - - 0 1".into(),
            played_move: "e2e4".into(),
            centipawn_loss: cpl,
            mistake_class: class.map(str::to_string),
            best_move: None,
            tactical_theme: None,
            tactical_note: None,
            eval_cp: None,
        }
    }

    #[test]
    fn rating_history_and_themes() {
        let mut s = store();
        s.insert_puzzle(&crate::PuzzleRecord {
            id: "p1".into(),
            fen: "8/8/8/8/8/8/8/8 w - - 0 1".into(),
            solution_uci: "e2e4".into(),
            theme: "fork,short".into(),
            difficulty: 1500,
        })
        .unwrap();
        s.insert_training_event(&ev(
            "puzzle",
            "p1",
            "Failed",
            1490.0,
            "2026-12-02T10:00:00Z",
            2,
        ))
        .unwrap();
        s.insert_training_event(&ev(
            "puzzle",
            "p1",
            "Correct",
            1510.0,
            "2026-12-01T10:00:00Z",
            1,
        ))
        .unwrap();
        s.insert_training_event(&ev(
            "endgame_drill",
            "cm_kq_vs_k",
            "Passed",
            20.0,
            "2026-12-03T10:00:00Z",
            3,
        ))
        .unwrap();
        let h = s.puzzle_rating_history().unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0], ("2026-12-01T10:00:00Z".to_string(), 1510.0, true));
        assert!(!h[1].2);
        let t = s.puzzle_attempt_themes().unwrap();
        assert_eq!(t.iter().filter(|(c, _)| c == "fork,short").count(), 2);
        let last = s.endgame_last_passed().unwrap();
        assert_eq!(last["cm_kq_vs_k"], "2026-12-03T10:00:00Z");
        // Timestamps feed the training-time rule; the puzzle rows are all there.
        assert_eq!(s.training_timestamps().unwrap().len(), 3);
    }

    #[test]
    fn games_clock_and_unanalysed() {
        let mut s = store();
        s.insert_game(&game(
            "g1",
            "2026-12-01",
            "1. e4 { [%clk 0:05:00] } e5 { [%clk 0:05:00] }",
        ))
        .unwrap();
        s.insert_game(&game("g2", "2026-12-05", "1. d4 d5"))
            .unwrap();
        s.insert_game(&game("g3", "2026-12-03", "1. c4 c5"))
            .unwrap();
        s.insert_position(&pos("g3", 1, Some("Best"), Some(0)))
            .unwrap();
        assert_eq!(s.games_with_clocks().unwrap().len(), 1);
        assert_eq!(s.games_for_progress().unwrap().len(), 3);
        assert!(s.game_is_analysed("g3"));
        assert!(!s.game_is_analysed("g2"));
        // Engine analysis is not a review: g2 is the newest game the user has not opened.
        s.insert_position(&pos("g2", 1, None, Some(10))).unwrap();
        assert_eq!(s.latest_unreviewed_game().unwrap().unwrap().0, "g2");
        assert_eq!(s.get_unreviewed_games_count().unwrap(), 3);
        s.mark_game_user_reviewed("g2").unwrap();
        assert!(s.game_is_user_reviewed("g2"));
        assert!(s.user_reviewed_game_ids().unwrap().contains("g2"));
        assert_eq!(s.latest_unreviewed_game().unwrap().unwrap().0, "g3");
        assert_eq!(s.get_unreviewed_games_count().unwrap(), 2);
    }

    #[test]
    fn review_history_filters_source() {
        let mut s = store();
        for (i, (src, rating)) in [("drill", 3), ("bot_deviation", 1), ("drill", 1)]
            .iter()
            .enumerate()
        {
            s.insert_review_event(&ReviewEventRecord {
                id: format!("r{i}"),
                user_id: "default_user".into(),
                target_type: "repertoire_move".into(),
                target_id: "x".into(),
                rating: *rating,
                source: (*src).into(),
                course_id: None,
                line_id: None,
                move_id: None,
                created_at: format!("2026-12-0{}T10:00:00Z", i + 1),
            })
            .unwrap();
        }
        let h = s.repertoire_review_history().unwrap();
        assert_eq!(h.iter().map(|x| x.1).collect::<Vec<_>>(), vec![3, 1]);
        // No move ids recorded: nothing to replay.
        assert!(s.repertoire_move_reviews().unwrap().is_empty());
        assert!(s.line_required_moves().unwrap().is_empty());
    }

    #[test]
    fn plan_rows_round_trip_and_activity() {
        let mut s = store();
        let row = |step: &str, done: Option<&str>| PlanRow {
            step: step.into(),
            title: format!("t {step}"),
            detail: "d".into(),
            target: "tg".into(),
            goal: 3,
            est_min: 5,
            plan_minutes: 20,
            done_at: done.map(str::to_string),
        };
        s.replace_plan("2026-12-08", &[row("reviews", None), row("puzzles", None)])
            .unwrap();
        s.mark_plan_step_done("2026-12-08", "puzzles", "2026-12-08T10:00:00Z")
            .unwrap();
        // A second mark keeps the first time.
        s.mark_plan_step_done("2026-12-08", "puzzles", "2026-12-08T11:00:00Z")
            .unwrap();
        let rows = s.plan_rows("2026-12-08").unwrap();
        assert_eq!(
            rows.iter().map(|r| r.step.as_str()).collect::<Vec<_>>(),
            ["reviews", "puzzles"]
        );
        assert_eq!(rows[1].done_at.as_deref(), Some("2026-12-08T10:00:00Z"));
        assert!(s.plan_rows("2026-12-09").unwrap().is_empty());
        s.replace_plan("2026-12-08", &[row("game", None)]).unwrap();
        assert_eq!(s.plan_rows("2026-12-08").unwrap().len(), 1);

        let day = "2026-12-08";
        let at = |h: u32| format!("{day}T{h:02}:00:00Z");
        for (n, (kind, outcome)) in [
            ("line_run", "Review passed"),
            ("line_run", "Lesson complete"),
            ("line_run", "Drill missed"),
            ("puzzle", "Correct"),
            ("puzzle", "Failed"),
            ("endgame_drill", "Passed"),
            ("mistake_tree", "worst drop"),
        ]
        .iter()
        .enumerate()
        {
            s.insert_training_event(&ev(kind, "x", outcome, 0.0, &at(n as u32), n as u32))
                .unwrap();
        }
        s.insert_training_event(&ev(
            "puzzle",
            "x",
            "Correct",
            0.0,
            "2026-12-07T10:00:00Z",
            99,
        ))
        .unwrap();
        let a = s.activity_on(day).unwrap();
        assert_eq!(
            a,
            TodayActivity {
                line_reviews: 2,
                puzzles: 2,
                puzzles_solved: 1,
                endgames_passed: 1,
                games_analysed: 1
            }
        );
    }
}
