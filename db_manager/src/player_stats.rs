//! Player Stats page storage: ratings fetched from Chess.com and Lichess (latest plus
//! one point per day for history), puzzle results by theme, and the user's own
//! mistakes as rows for pattern analysis.

use crate::SqliteStore;
use std::collections::HashMap;

/// One rating on one site ("chesscom" / "lichess"), e.g. blitz 1650.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlatformRating {
    pub platform: String,
    pub mode: String,
    pub rating: i32,
    pub best: Option<i32>,
    pub games: Option<u32>,
    /// (wins, losses, draws)
    pub record: Option<(u32, u32, u32)>,
    pub provisional: bool,
    pub progress: Option<i32>,
    pub fetched_at: String,
}

/// Puzzle attempts and solves for one theme.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThemeStat {
    pub theme: String,
    pub attempts: u32,
    pub solved: u32,
}

/// A move of one of the stored games with its review verdict, for pattern analysis.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReviewedMove {
    pub game_id: String,
    pub white: String,
    pub black: String,
    pub ply: i64,
    pub fen: String,
    pub played_move: String,
    pub centipawn_loss: i32,
    pub mistake_class: String,
    pub tactical_theme: String,
    /// Engine eval (White's view, centipawns) before this move, from the previous ply.
    pub eval_before: Option<i32>,
}

impl SqliteStore {
    pub fn init_player_stats(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS platform_ratings (
                    platform TEXT NOT NULL,
                    mode TEXT NOT NULL,
                    rating INTEGER NOT NULL,
                    best INTEGER,
                    games INTEGER,
                    wins INTEGER,
                    losses INTEGER,
                    draws INTEGER,
                    provisional INTEGER NOT NULL DEFAULT 0,
                    progress INTEGER,
                    fetched_at TEXT NOT NULL,
                    PRIMARY KEY (platform, mode)
                );
                CREATE TABLE IF NOT EXISTS platform_rating_history (
                    platform TEXT NOT NULL,
                    mode TEXT NOT NULL,
                    day TEXT NOT NULL,
                    rating INTEGER NOT NULL,
                    PRIMARY KEY (platform, mode, day)
                );",
            )
            .map_err(|e| e.to_string())
    }

    /// Replaces one site's ratings and adds today's point to the history.
    pub fn save_platform_ratings(
        &mut self,
        platform: &str,
        ratings: &[PlatformRating],
        fetched_at: &str,
    ) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM platform_ratings WHERE platform = ?1",
            [platform],
        )
        .map_err(|e| e.to_string())?;
        let day = fetched_at.get(..10).unwrap_or(fetched_at);
        for r in ratings {
            let (w, l, d) = match r.record {
                Some((w, l, d)) => (Some(w), Some(l), Some(d)),
                None => (None, None, None),
            };
            tx.execute(
                "INSERT INTO platform_ratings (platform, mode, rating, best, games, wins, losses,
                    draws, provisional, progress, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                rusqlite::params![
                    platform,
                    r.mode,
                    r.rating,
                    r.best,
                    r.games,
                    w,
                    l,
                    d,
                    r.provisional,
                    r.progress,
                    fetched_at
                ],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO platform_rating_history (platform, mode, day, rating)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(platform, mode, day) DO UPDATE SET rating = excluded.rating",
                rusqlite::params![platform, r.mode, day, r.rating],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn platform_ratings(&self) -> Result<Vec<PlatformRating>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT platform, mode, rating, best, games, wins, losses, draws, provisional,
                        progress, fetched_at
                 FROM platform_ratings ORDER BY platform, rowid",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let wins: Option<u32> = r.get(5)?;
                Ok(PlatformRating {
                    platform: r.get(0)?,
                    mode: r.get(1)?,
                    rating: r.get(2)?,
                    best: r.get(3)?,
                    games: r.get(4)?,
                    record: match wins {
                        Some(w) => Some((
                            w,
                            r.get::<_, Option<u32>>(6)?.unwrap_or(0),
                            r.get::<_, Option<u32>>(7)?.unwrap_or(0),
                        )),
                        None => None,
                    },
                    provisional: r.get(8)?,
                    progress: r.get(9)?,
                    fetched_at: r.get(10)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Daily rating points for one site and mode, oldest first.
    pub fn platform_rating_history(
        &self,
        platform: &str,
        mode: &str,
    ) -> Result<Vec<(String, i32)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT day, rating FROM platform_rating_history
                 WHERE platform = ?1 AND mode = ?2 ORDER BY day",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([platform, mode], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Puzzle attempts and solves per theme, from the training log.
    pub fn puzzle_theme_stats(&self) -> Result<Vec<ThemeStat>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.theme, t.outcome FROM training_events t
                 JOIN puzzles p ON p.id = t.target_id
                 WHERE t.kind = 'puzzle'",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut by_theme: HashMap<String, ThemeStat> = HashMap::new();
        for row in rows {
            let (themes, outcome) = row.map_err(|e| e.to_string())?;
            let solved = !outcome.eq_ignore_ascii_case("failed");
            for theme in themes
                .split([',', ' '])
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                let e = by_theme
                    .entry(theme.to_string())
                    .or_insert_with(|| ThemeStat {
                        theme: theme.to_string(),
                        ..Default::default()
                    });
                e.attempts += 1;
                e.solved += u32::from(solved);
            }
        }
        let mut out: Vec<ThemeStat> = by_theme.into_values().collect();
        out.sort_by(|a, b| b.attempts.cmp(&a.attempts).then(a.theme.cmp(&b.theme)));
        Ok(out)
    }

    /// Every reviewed move of every analysed game (both sides), with the eval before it.
    pub fn reviewed_moves(&self) -> Result<Vec<ReviewedMove>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.game_id, g.white, g.black, p.ply, p.fen, p.played_move,
                        p.centipawn_loss, COALESCE(p.mistake_class, ''),
                        COALESCE(p.tactical_theme, ''), p.eval_before
                 FROM (
                     SELECT game_id, ply, fen, played_move, centipawn_loss,
                            mistake_class, tactical_theme,
                            LAG(eval_cp) OVER (PARTITION BY game_id ORDER BY ply) AS eval_before
                     FROM positions
                 ) p JOIN games g ON g.id = p.game_id
                 WHERE p.centipawn_loss IS NOT NULL
                 ORDER BY p.game_id, p.ply",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ReviewedMove {
                    game_id: r.get(0)?,
                    white: r.get(1)?,
                    black: r.get(2)?,
                    ply: r.get(3)?,
                    fen: r.get(4)?,
                    played_move: r.get(5)?,
                    centipawn_loss: r.get(6)?,
                    mistake_class: r.get(7)?,
                    tactical_theme: r.get(8)?,
                    eval_before: r.get(9)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
}

impl SqliteStore {
    /// (right, total) answers in repertoire drills: a review rated Hard, Good or Easy
    /// counts as right, Again as wrong. One wrong answer at a position with several
    /// accepted moves writes an Again event per accepted move (for scheduling), all in
    /// the same second for the same line, so those count as a single trial.
    pub fn repertoire_drill_answers(&self) -> Result<(u32, u32), String> {
        self.conn
            .query_row(
                "SELECT
                    (SELECT COUNT(*) FROM review_events
                      WHERE target_type = 'repertoire_move' AND source = 'drill' AND rating >= 2),
                    (SELECT COUNT(*) FROM (
                        SELECT 1 FROM review_events
                         WHERE target_type = 'repertoire_move' AND source = 'drill' AND rating < 2
                         GROUP BY created_at, COALESCE(course_id, ''), COALESCE(line_id, '')))",
                [],
                |r| {
                    let right: u32 = r.get(0)?;
                    let wrong: u32 = r.get(1)?;
                    Ok((right, right + wrong))
                },
            )
            .map_err(|e| e.to_string())
    }

    /// (unassisted passes, attempts) in the Endgame Trainer.
    pub fn endgame_unassisted_passes(&self) -> Result<(u32, u32), String> {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(passed AND hints = 0 AND takebacks = 0), 0), COUNT(*)
                 FROM endgame_attempts",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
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

    #[test]
    fn counts_drill_answers_and_unassisted_endgame_passes() {
        let s = store();
        s.conn
            .execute_batch(
                "INSERT INTO review_events (id, user_id, target_type, target_id, rating, source, created_at) VALUES
                    ('1', 'u', 'repertoire_move', 'm', 1, 'drill', 't'),
                    ('2', 'u', 'repertoire_move', 'm', 3, 'drill', 't'),
                    ('3', 'u', 'repertoire_move', 'm', 2, 'drill', 't'),
                    ('4', 'u', 'repertoire_move', 'm', 1, 'bot_deviation', 't'),
                    ('5', 'u', 'puzzle', 'p', 3, 'drill', 't');",
            )
            .unwrap();
        assert_eq!(s.repertoire_drill_answers().unwrap(), (2, 3));
        assert_eq!(s.endgame_unassisted_passes().unwrap(), (0, 0));
    }

    #[test]
    fn one_wrong_answer_counts_once_however_many_moves_were_accepted() {
        let s = store();
        s.conn
            .execute_batch(
                "INSERT INTO review_events (id, user_id, target_type, target_id, rating, source, course_id, line_id, created_at) VALUES
                    ('a', 'u', 'repertoire_move', 'm1', 1, 'drill', 'c', 'l', '2026-12-08T10:00:00Z'),
                    ('b', 'u', 'repertoire_move', 'm2', 1, 'drill', 'c', 'l', '2026-12-08T10:00:00Z'),
                    ('c', 'u', 'repertoire_move', 'm3', 1, 'drill', 'c', 'l', '2026-12-08T10:00:00Z'),
                    ('d', 'u', 'repertoire_move', 'm1', 1, 'drill', 'c', 'l', '2026-12-08T10:00:09Z'),
                    ('e', 'u', 'repertoire_move', 'm1', 3, 'drill', 'c', 'l', '2026-12-08T10:00:20Z');",
            )
            .unwrap();
        assert_eq!(s.repertoire_drill_answers().unwrap(), (1, 3));
    }

    #[test]
    fn ratings_replace_per_site_and_keep_one_point_a_day() {
        let mut s = store();
        let r = |mode: &str, rating: i32| PlatformRating {
            platform: "lichess".into(),
            mode: mode.into(),
            rating,
            games: Some(10),
            ..Default::default()
        };
        s.save_platform_ratings(
            "lichess",
            &[r("blitz", 1600), r("puzzle", 1900)],
            "2026-12-08T10:00:00Z",
        )
        .unwrap();
        s.save_platform_ratings("lichess", &[r("blitz", 1620)], "2026-12-08T18:00:00Z")
            .unwrap();
        s.save_platform_ratings("lichess", &[r("blitz", 1640)], "2026-12-09T09:00:00Z")
            .unwrap();
        let now = s.platform_ratings().unwrap();
        assert_eq!(now.len(), 1);
        assert_eq!(now[0].rating, 1640);
        assert_eq!(now[0].fetched_at, "2026-12-09T09:00:00Z");
        assert_eq!(
            s.platform_rating_history("lichess", "blitz").unwrap(),
            vec![
                ("2026-12-08".to_string(), 1620),
                ("2026-12-09".to_string(), 1640)
            ]
        );
    }

    #[test]
    fn eval_before_is_the_previous_ply_not_the_previous_analysed_one() {
        let s = store();
        s.conn
            .execute_batch(
                "INSERT INTO games (id, source, white, black, pgn) VALUES ('g', 'x', 'w', 'b', '');
                 INSERT INTO positions (id, game_id, ply, fen, played_move, centipawn_loss, eval_cp)
                    VALUES ('a', 'g', 1, 'f', 'e2e4', 10, 30),
                           ('b', 'g', 2, 'f', 'e7e5', NULL, NULL),
                           ('c', 'g', 3, 'f', 'g1f3', 20, 50),
                           ('d', 'g', 4, 'f', 'b8c6', 5, 40);",
            )
            .unwrap();
        let m = s.reviewed_moves().unwrap();
        let before: Vec<(i64, Option<i32>)> = m.iter().map(|r| (r.ply, r.eval_before)).collect();
        assert_eq!(before, vec![(1, None), (3, None), (4, Some(50))]);
    }

    #[test]
    fn theme_stats_split_theme_lists() {
        let s = store();
        s.conn
            .execute_batch(
                "INSERT INTO puzzles (id, fen, solution_uci, theme, difficulty)
                    VALUES ('p1', 'x', 'e2e4', 'fork,middlegame', 1500),
                           ('p2', 'x', 'e2e4', 'fork', 1500);
                 INSERT INTO training_events (id, user_id, kind, target_id, outcome, score_delta, created_at)
                    VALUES ('1', 'u', 'puzzle', 'p1', 'Correct', 0, '2026-12-01'),
                           ('2', 'u', 'puzzle', 'p2', 'Failed', 0, '2026-12-01');",
            )
            .unwrap();
        let t = s.puzzle_theme_stats().unwrap();
        assert_eq!(
            t[0],
            ThemeStat {
                theme: "fork".into(),
                attempts: 2,
                solved: 1
            }
        );
        assert_eq!(t[1].theme, "middlegame");
    }
}
