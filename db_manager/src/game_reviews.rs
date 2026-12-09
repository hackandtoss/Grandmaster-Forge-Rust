//! The user's own reviews of their games, separate from engine analysis.
//!
//! `game_reviews` holds one row per game the user has opened in Game Review: whether
//! the review is finished, the checklist result ("find the better move" on each of
//! the user's mistakes) and a free-text takeaway. `review_puzzle_queue` lists puzzles
//! from reviewed games that the Puzzle Trainer serves before anything else.

use crate::SqliteStore;
use rusqlite::OptionalExtension;
use std::collections::HashMap;

/// Review status of one game. A game with no row has not been opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    Started,
    Reviewed,
}

impl ReviewStatus {
    fn from_db(s: &str) -> Option<Self> {
        match s {
            "started" => Some(Self::Started),
            "reviewed" => Some(Self::Reviewed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameReview {
    pub game_id: String,
    pub status: ReviewStatus,
    pub started_at: String,
    pub reviewed_at: Option<String>,
    pub takeaway: String,
    /// Checklist result: user mistakes tried, and found on the first try without a hint.
    pub checklist_total: u32,
    pub checklist_found: u32,
}

/// A Miss / Mistake / Blunder from a game whose review is finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedMistake {
    pub game_id: String,
    pub white: String,
    pub black: String,
    /// Position before the move (its side to move is the player who erred).
    pub fen: String,
    pub class: String,
    pub theme: String,
}

/// A takeaway with the game it belongs to, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeawayRow {
    pub game_id: String,
    pub white: String,
    pub black: String,
    pub played_at: String,
    pub takeaway: String,
}

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";

impl SqliteStore {
    /// Create the review tables (idempotent).
    pub fn init_game_reviews(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS game_reviews (
                    game_id TEXT PRIMARY KEY,
                    status TEXT NOT NULL DEFAULT 'started',
                    started_at TEXT NOT NULL,
                    reviewed_at TEXT,
                    takeaway TEXT NOT NULL DEFAULT '',
                    checklist_total INTEGER NOT NULL DEFAULT 0,
                    checklist_found INTEGER NOT NULL DEFAULT 0,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS review_puzzle_queue (
                    puzzle_id TEXT PRIMARY KEY,
                    game_id TEXT NOT NULL,
                    queued_at TEXT NOT NULL
                );",
            )
            .map_err(|e| e.to_string())
    }

    /// Record that the user opened the game in Game Review (keeps an existing review).
    pub fn start_game_review(&self, game_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                &format!(
                    "INSERT OR IGNORE INTO game_reviews (game_id, status, started_at, updated_at)
                     VALUES (?1, 'started', {NOW}, {NOW})"
                ),
                [game_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Mark the review finished (`true`) or back to in progress (`false`).
    pub fn set_game_reviewed(&self, game_id: &str, reviewed: bool) -> Result<(), String> {
        self.start_game_review(game_id)?;
        let sql = if reviewed {
            format!(
                "UPDATE game_reviews SET status = 'reviewed',
                    reviewed_at = COALESCE(reviewed_at, {NOW}), updated_at = {NOW}
                 WHERE game_id = ?1"
            )
        } else {
            format!(
                "UPDATE game_reviews SET status = 'started', reviewed_at = NULL, updated_at = {NOW}
                 WHERE game_id = ?1"
            )
        };
        self.conn
            .execute(&sql, [game_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Kept for callers that only know "the user reviewed this game".
    pub fn mark_game_user_reviewed(&self, game_id: &str) -> Result<(), String> {
        self.set_game_reviewed(game_id, true)
    }

    pub fn game_review(&self, game_id: &str) -> Result<Option<GameReview>, String> {
        self.conn
            .query_row(
                "SELECT game_id, status, started_at, reviewed_at, takeaway,
                        checklist_total, checklist_found
                 FROM game_reviews WHERE game_id = ?1",
                [game_id],
                |r| {
                    let status: String = r.get(1)?;
                    Ok(GameReview {
                        game_id: r.get(0)?,
                        status: ReviewStatus::from_db(&status).unwrap_or(ReviewStatus::Started),
                        started_at: r.get(2)?,
                        reviewed_at: r.get(3)?,
                        takeaway: r.get(4)?,
                        checklist_total: r.get(5)?,
                        checklist_found: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Save the "What I learned" note (creates the review row if needed).
    pub fn set_review_takeaway(&self, game_id: &str, takeaway: &str) -> Result<(), String> {
        self.start_game_review(game_id)?;
        self.conn
            .execute(
                &format!(
                    "UPDATE game_reviews SET takeaway = ?2, updated_at = {NOW} WHERE game_id = ?1"
                ),
                rusqlite::params![game_id, takeaway.trim()],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Store the latest checklist result for the game.
    pub fn record_review_checklist(
        &self,
        game_id: &str,
        total: u32,
        found: u32,
    ) -> Result<(), String> {
        self.start_game_review(game_id)?;
        self.conn
            .execute(
                &format!(
                    "UPDATE game_reviews SET checklist_total = ?2, checklist_found = ?3,
                        updated_at = {NOW} WHERE game_id = ?1"
                ),
                rusqlite::params![game_id, total, found.min(total)],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Review status of every game the user has opened.
    pub fn review_statuses(&self) -> Result<HashMap<String, ReviewStatus>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT game_id, status FROM game_reviews")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, s) = row.map_err(|e| e.to_string())?;
            if let Some(st) = ReviewStatus::from_db(&s) {
                out.insert(id, st);
            }
        }
        Ok(out)
    }

    /// Ids of games whose review is finished.
    pub fn user_reviewed_game_ids(&self) -> Result<std::collections::HashSet<String>, String> {
        Ok(self
            .review_statuses()?
            .into_iter()
            .filter(|(_, s)| *s == ReviewStatus::Reviewed)
            .map(|(id, _)| id)
            .collect())
    }

    pub fn game_is_user_reviewed(&self, game_id: &str) -> bool {
        matches!(
            self.game_review(game_id),
            Ok(Some(GameReview {
                status: ReviewStatus::Reviewed,
                ..
            }))
        )
    }

    /// Games whose review is not finished. Engine analysis alone never counts.
    pub fn get_unreviewed_games_count(&self) -> Result<u32, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM games g WHERE NOT EXISTS (
                    SELECT 1 FROM game_reviews r WHERE r.game_id = g.id AND r.status = 'reviewed')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    /// The newest game whose review is not finished: (id, white, black, date).
    pub fn latest_unreviewed_game(
        &self,
    ) -> Result<Option<(String, String, String, String)>, String> {
        self.conn
            .query_row(
                "SELECT g.id, g.white, g.black, COALESCE(g.played_at, '') FROM games g
                 WHERE NOT EXISTS (
                    SELECT 1 FROM game_reviews r WHERE r.game_id = g.id AND r.status = 'reviewed')
                 ORDER BY g.played_at DESC, g.id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn games_count(&self) -> Result<u32, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM games", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }

    /// Takeaways written in reviews, newest first.
    pub fn recent_takeaways(&self, limit: u32) -> Result<Vec<TakeawayRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT r.game_id, g.white, g.black, COALESCE(g.played_at, ''), r.takeaway
                 FROM game_reviews r JOIN games g ON g.id = r.game_id
                 WHERE r.takeaway <> ''
                 ORDER BY r.updated_at DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit], |r| {
                Ok(TakeawayRow {
                    game_id: r.get(0)?,
                    white: r.get(1)?,
                    black: r.get(2)?,
                    played_at: r.get(3)?,
                    takeaway: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }

    /// Every Miss / Mistake / Blunder (either side) in games whose review is finished.
    pub fn reviewed_game_mistakes(&self) -> Result<Vec<ReviewedMistake>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.game_id, g.white, g.black, p.fen, p.mistake_class,
                        COALESCE(p.tactical_theme, '')
                 FROM positions p
                 JOIN games g ON g.id = p.game_id
                 JOIN game_reviews r ON r.game_id = p.game_id AND r.status = 'reviewed'
                 WHERE p.mistake_class IN ('Miss', 'Mistake', 'Blunder')
                 ORDER BY p.game_id, p.ply",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ReviewedMistake {
                    game_id: r.get(0)?,
                    white: r.get(1)?,
                    black: r.get(2)?,
                    fen: r.get(3)?,
                    class: r.get(4)?,
                    theme: r.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }

    /// Put own-game puzzles from `game_id` at the front of the puzzle queue. With
    /// `plies`, only puzzles from those plies; otherwise all of the game's puzzles.
    /// Returns how many puzzles are queued for the game afterwards.
    pub fn queue_review_puzzles(
        &self,
        game_id: &str,
        plies: Option<&[u32]>,
    ) -> Result<u32, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, source_ply FROM puzzles WHERE source = 'own' AND source_game_id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let found: Vec<(String, Option<u32>)> = stmt
            .query_map([game_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        for (id, ply) in found {
            let wanted = match (plies, ply) {
                (None, _) => true,
                (Some(list), Some(p)) => list.contains(&p),
                (Some(_), None) => false,
            };
            if wanted {
                self.conn
                    .execute(
                        &format!(
                            "INSERT OR IGNORE INTO review_puzzle_queue (puzzle_id, game_id, queued_at)
                             VALUES (?1, ?2, {NOW})"
                        ),
                        [&id, game_id],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM review_puzzle_queue WHERE game_id = ?1",
                [game_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
    }

    /// Queued puzzle ids, oldest first.
    pub fn review_puzzle_queue(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT puzzle_id FROM review_puzzle_queue ORDER BY queued_at, puzzle_id")
            .map_err(|e| e.to_string())?;
        let ids = stmt
            .query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        Ok(ids)
    }

    /// Take a puzzle off the review queue once it has been attempted.
    pub fn dequeue_review_puzzle(&self, puzzle_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM review_puzzle_queue WHERE puzzle_id = ?1",
                [puzzle_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameRecord, PuzzleRecord, TrainingStore};

    fn store() -> SqliteStore {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        s.run_migrations().unwrap();
        s
    }

    fn game(id: &str, date: &str) -> GameRecord {
        GameRecord {
            id: id.into(),
            source: "t".into(),
            white: "You".into(),
            black: "Bot".into(),
            result: Some("1-0".into()),
            eco: None,
            pgn: "1. e4 e5".into(),
            played_at: Some(date.into()),
        }
    }

    #[test]
    fn review_lifecycle_takeaway_and_counts() {
        let mut s = store();
        s.insert_game(&game("g1", "2026-12-01")).unwrap();
        s.insert_game(&game("g2", "2026-12-02")).unwrap();
        assert_eq!(s.get_unreviewed_games_count().unwrap(), 2);
        assert_eq!(s.game_review("g1").unwrap(), None);

        s.start_game_review("g2").unwrap();
        assert_eq!(
            s.game_review("g2").unwrap().unwrap().status,
            ReviewStatus::Started
        );
        // Opening is not finishing.
        assert_eq!(s.get_unreviewed_games_count().unwrap(), 2);
        assert_eq!(s.latest_unreviewed_game().unwrap().unwrap().0, "g2");

        s.set_review_takeaway("g2", "  Check for hanging pieces before moving.  ")
            .unwrap();
        s.record_review_checklist("g2", 3, 5).unwrap();
        s.set_game_reviewed("g2", true).unwrap();
        let r = s.game_review("g2").unwrap().unwrap();
        assert_eq!(r.status, ReviewStatus::Reviewed);
        assert!(r.reviewed_at.is_some());
        assert_eq!((r.checklist_total, r.checklist_found), (3, 3));
        assert_eq!(r.takeaway, "Check for hanging pieces before moving.");
        assert!(s.game_is_user_reviewed("g2"));
        assert_eq!(s.get_unreviewed_games_count().unwrap(), 1);
        assert_eq!(s.latest_unreviewed_game().unwrap().unwrap().0, "g1");
        let t = s.recent_takeaways(5).unwrap();
        assert_eq!((t.len(), t[0].game_id.as_str()), (1, "g2"));

        // Re-opening keeps the finished review; unmarking reopens it.
        s.start_game_review("g2").unwrap();
        assert!(s.game_is_user_reviewed("g2"));
        s.set_game_reviewed("g2", false).unwrap();
        assert!(!s.game_is_user_reviewed("g2"));
        assert_eq!(
            s.game_review("g2").unwrap().unwrap().takeaway,
            "Check for hanging pieces before moving."
        );
    }

    #[test]
    fn review_queue_holds_the_games_own_puzzles() {
        let mut s = store();
        s.insert_game(&game("g1", "2026-12-01")).unwrap();
        for (ply, id) in [(10u32, "own_a_10"), (20, "own_a_20")] {
            let p = PuzzleRecord {
                id: id.into(),
                fen: "8/8/8/8/8/8/8/K6k w - - 0 1".into(),
                solution_uci: "a1a2".into(),
                theme: "fork".into(),
                difficulty: 1200,
            };
            s.insert_own_puzzle(&p, "g1", ply).unwrap();
        }
        assert_eq!(s.queue_review_puzzles("g1", Some(&[20])).unwrap(), 1);
        assert_eq!(
            s.review_puzzle_queue().unwrap(),
            vec!["own_a_20".to_string()]
        );
        assert_eq!(s.queue_review_puzzles("g1", None).unwrap(), 2);
        s.dequeue_review_puzzle("own_a_20").unwrap();
        assert_eq!(
            s.review_puzzle_queue().unwrap(),
            vec!["own_a_10".to_string()]
        );
        assert_eq!(s.queue_review_puzzles("nope", None).unwrap(), 0);
    }
}
