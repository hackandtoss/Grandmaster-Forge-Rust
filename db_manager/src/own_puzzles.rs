//! Storage for puzzles generated from the user's own games.
//!
//! Own-game puzzles live in the shared `puzzles` table with `source = 'own'` plus a link
//! back to the game and ply they came from. `game_puzzle_scan` remembers which games were
//! already scanned so re-running the generator never repeats engine work.

use crate::{PuzzleRecord, SqliteStore};
use std::collections::HashSet;

pub const SOURCE_OWN: &str = "own";

/// Where an own-game puzzle came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPuzzleOrigin {
    pub game_id: String,
    pub ply: u32,
    pub white: String,
    pub black: String,
}

impl SqliteStore {
    /// Create the scan ledger and add the own-game columns to `puzzles` (idempotent).
    pub fn init_own_puzzles(&mut self) -> Result<(), String> {
        self.conn
            .execute(
                "CREATE TABLE IF NOT EXISTS game_puzzle_scan (
                    game_id TEXT PRIMARY KEY,
                    scanned_at TEXT NOT NULL,
                    candidates INTEGER NOT NULL DEFAULT 0,
                    puzzles INTEGER NOT NULL DEFAULT 0
                )",
                [],
            )
            .map_err(|e| e.to_string())?;
        for sql in [
            "ALTER TABLE puzzles ADD COLUMN source TEXT NOT NULL DEFAULT 'lichess'",
            "ALTER TABLE puzzles ADD COLUMN source_game_id TEXT",
            "ALTER TABLE puzzles ADD COLUMN source_ply INTEGER",
        ] {
            if let Err(e) = self.conn.execute(sql, []) {
                if !e.to_string().contains("duplicate column name") {
                    return Err(e.to_string());
                }
            }
        }
        Ok(())
    }

    /// Insert an own-game puzzle; returns false if the id already existed.
    pub fn insert_own_puzzle(
        &mut self,
        puzzle: &PuzzleRecord,
        game_id: &str,
        ply: u32,
    ) -> Result<bool, String> {
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO puzzles
                    (id, fen, solution_uci, theme, difficulty, source, source_game_id, source_ply)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    puzzle.id,
                    puzzle.fen,
                    puzzle.solution_uci,
                    puzzle.theme,
                    puzzle.difficulty,
                    SOURCE_OWN,
                    game_id,
                    ply
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    /// Ids of every puzzle whose `source` is `source`.
    pub fn get_puzzle_ids_by_source(&self, source: &str) -> Result<HashSet<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM puzzles WHERE source = ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([source], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<HashSet<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn count_own_puzzles(&self) -> Result<u32, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM puzzles WHERE source = ?1",
                [SOURCE_OWN],
                |r| r.get::<_, u32>(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn count_scanned_games(&self) -> Result<u32, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM game_puzzle_scan", [], |r| {
                r.get::<_, u32>(0)
            })
            .map_err(|e| e.to_string())
    }

    pub fn is_game_puzzle_scanned(&self, game_id: &str) -> bool {
        self.conn
            .query_row(
                "SELECT 1 FROM game_puzzle_scan WHERE game_id = ?1",
                [game_id],
                |_| Ok(()),
            )
            .is_ok()
    }

    pub fn mark_game_puzzle_scanned(
        &mut self,
        game_id: &str,
        scanned_at: &str,
        candidates: u32,
        puzzles: u32,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO game_puzzle_scan (game_id, scanned_at, candidates, puzzles)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(game_id) DO UPDATE SET scanned_at = excluded.scanned_at,
                    candidates = excluded.candidates, puzzles = excluded.puzzles",
                rusqlite::params![game_id, scanned_at, candidates, puzzles],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Source game/ply and player names of an own-game puzzle (None for other puzzles).
    pub fn get_own_puzzle_origin(
        &self,
        puzzle_id: &str,
    ) -> Result<Option<OwnPuzzleOrigin>, String> {
        let r = self.conn.query_row(
            "SELECT p.source_game_id, p.source_ply, COALESCE(g.white, ''), COALESCE(g.black, '')
             FROM puzzles p LEFT JOIN games g ON g.id = p.source_game_id
             WHERE p.id = ?1 AND p.source = ?2 AND p.source_game_id IS NOT NULL",
            rusqlite::params![puzzle_id, SOURCE_OWN],
            |r| {
                Ok(OwnPuzzleOrigin {
                    game_id: r.get(0)?,
                    ply: r.get::<_, Option<u32>>(1)?.unwrap_or(0),
                    white: r.get(2)?,
                    black: r.get(3)?,
                })
            },
        );
        match r {
            Ok(o) => Ok(Some(o)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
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

    fn rec(id: &str) -> PuzzleRecord {
        PuzzleRecord {
            id: id.into(),
            fen: "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1".into(),
            solution_uci: "d1d8".into(),
            theme: "mateIn1".into(),
            difficulty: 900,
        }
    }

    #[test]
    fn own_puzzles_are_idempotent_and_filterable_by_source() {
        let mut s = store();
        s.init_own_puzzles().unwrap(); // second init is a no-op
        s.insert_puzzle(&rec("lichess_a")).unwrap();
        assert!(s.insert_own_puzzle(&rec("own_1"), "g1", 7).unwrap());
        assert!(!s.insert_own_puzzle(&rec("own_1"), "g1", 7).unwrap());
        assert_eq!(s.count_own_puzzles().unwrap(), 1);
        let own = s.get_puzzle_ids_by_source("own").unwrap();
        assert!(own.contains("own_1") && !own.contains("lichess_a"));
        let lichess = s.get_puzzle_ids_by_source("lichess").unwrap();
        assert!(lichess.contains("lichess_a") && !lichess.contains("own_1"));
    }

    #[test]
    fn scan_ledger_and_origin_lookup() {
        let mut s = store();
        assert!(!s.is_game_puzzle_scanned("g1"));
        s.mark_game_puzzle_scanned("g1", "2026-01-01", 3, 1)
            .unwrap();
        s.mark_game_puzzle_scanned("g1", "2026-01-02", 4, 2)
            .unwrap();
        assert!(s.is_game_puzzle_scanned("g1"));
        assert_eq!(s.count_scanned_games().unwrap(), 1);
        s.insert_own_puzzle(&rec("own_1"), "g1", 7).unwrap();
        let o = s.get_own_puzzle_origin("own_1").unwrap().unwrap();
        assert_eq!((o.game_id.as_str(), o.ply), ("g1", 7));
        assert!(s.get_own_puzzle_origin("nope").unwrap().is_none());
    }
}
