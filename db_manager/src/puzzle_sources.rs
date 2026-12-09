//! Bulk puzzle-library queries: big imports (Lichess puzzle database, puzzle
//! history sync) and per-source counts, kept out of the core store file.

use crate::{PuzzleRecord, SqliteStore};
use std::collections::HashSet;

impl SqliteStore {
    /// Insert many puzzles in one transaction; ids already stored are skipped.
    /// Returns how many rows were actually added.
    pub fn insert_puzzles_bulk(
        &mut self,
        puzzles: &[PuzzleRecord],
        source: &str,
    ) -> Result<usize, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let mut added = 0usize;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO puzzles (id, fen, solution_uci, theme, difficulty, source)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(|e| e.to_string())?;
            for p in puzzles {
                added += stmt
                    .execute(rusqlite::params![
                        p.id,
                        p.fen,
                        p.solution_uci,
                        p.theme,
                        p.difficulty,
                        source
                    ])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(added)
    }

    /// Ids of every stored puzzle (used to skip duplicates while importing).
    pub fn all_puzzle_ids(&self) -> Result<HashSet<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM puzzles")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<HashSet<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Theme CSV of every puzzle (cheap alternative to loading whole records).
    pub fn all_puzzle_themes(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT theme FROM puzzles")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Puzzle count per source, largest first. The built-in starter puzzles
    /// (`seed_*` ids) are reported as `starter`.
    pub fn puzzle_source_counts(&self) -> Result<Vec<(String, u32)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT CASE WHEN substr(id, 1, 5) = 'seed_' THEN 'starter' ELSE source END AS s,
                        COUNT(*) AS n
                 FROM puzzles GROUP BY s ORDER BY n DESC, s",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Does a puzzle review event with this exact id exist? (history-sync dedupe)
    pub fn review_event_exists(&self, id: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT 1 FROM review_events WHERE id = ?1",
                rusqlite::params![id],
                |_| Ok(()),
            )
            .map(|_| true)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(false),
                e => Err(e.to_string()),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TrainingStore;

    fn rec(id: &str) -> PuzzleRecord {
        PuzzleRecord {
            id: id.into(),
            fen: "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1".into(),
            solution_uci: "d1d8".into(),
            theme: "backRankMate,mateIn1".into(),
            difficulty: 900,
        }
    }

    fn store() -> SqliteStore {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        s
    }

    #[test]
    fn bulk_insert_skips_duplicates_and_counts_by_source() {
        let mut s = store();
        s.insert_puzzle(&rec("seed_a")).unwrap();
        let batch = vec![rec("lichess_1"), rec("lichess_2"), rec("seed_a")];
        assert_eq!(s.insert_puzzles_bulk(&batch, "lichess").unwrap(), 2);
        assert_eq!(s.insert_puzzles_bulk(&batch, "lichess").unwrap(), 0);
        s.insert_puzzles_bulk(&[rec("own_1")], "own").unwrap();
        let counts = s.puzzle_source_counts().unwrap();
        assert_eq!(
            counts,
            vec![
                ("lichess".to_string(), 2),
                ("own".to_string(), 1),
                ("starter".to_string(), 1)
            ]
        );
        assert_eq!(s.all_puzzle_ids().unwrap().len(), 4);
        assert_eq!(s.all_puzzle_themes().unwrap().len(), 4);
    }

    #[test]
    fn review_event_exists_checks_id() {
        let s = store();
        assert!(!s.review_event_exists("nope").unwrap());
    }
}
