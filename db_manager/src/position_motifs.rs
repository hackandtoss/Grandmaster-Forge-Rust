//! Every tactical motif found for a reviewed move, not just the primary one.
//!
//! `positions.tactical_theme` keeps only the primary motif. `positions.tactical_motifs`
//! holds the full comma-separated list (primary first), e.g. `fork,hanging_piece`.
//! It is NULL for positions reviewed before this column existed.

use crate::SqliteStore;
use std::collections::HashMap;

impl SqliteStore {
    /// Add `positions.tactical_motifs` when missing (safe to call repeatedly).
    pub fn init_position_motifs(&mut self) -> Result<(), String> {
        let has: bool = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('positions') WHERE name = 'tactical_motifs'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())?
            > 0;
        if !has {
            self.conn
                .execute("ALTER TABLE positions ADD COLUMN tactical_motifs TEXT", [])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Store the motif list for one position (`None` clears it).
    pub fn set_position_motifs(
        &self,
        position_id: &str,
        motifs: Option<&str>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE positions SET tactical_motifs = ?2 WHERE id = ?1",
                rusqlite::params![position_id, motifs],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Motif lists of a game's positions, keyed by ply. Positions without one are left out.
    pub fn position_motifs_for_game(&self, game_id: &str) -> Result<HashMap<u32, String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ply, tactical_motifs FROM positions
                 WHERE game_id = ?1 AND tactical_motifs IS NOT NULL AND tactical_motifs <> ''",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([game_id], |r| {
                Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_positions_table_gains_motifs_column_and_stores_lists() {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.conn
            .execute_batch(
                "CREATE TABLE positions (id TEXT PRIMARY KEY, game_id TEXT NOT NULL,
                 ply INTEGER NOT NULL, tactical_theme TEXT);
                 INSERT INTO positions (id, game_id, ply, tactical_theme) VALUES ('a', 'g', 3, 'fork');",
            )
            .unwrap();
        s.init_position_motifs().unwrap();
        s.init_position_motifs().unwrap(); // idempotent
        assert!(s.position_motifs_for_game("g").unwrap().is_empty());
        s.set_position_motifs("a", Some("fork,hanging_piece"))
            .unwrap();
        let m = s.position_motifs_for_game("g").unwrap();
        assert_eq!(m.get(&3).map(String::as_str), Some("fork,hanging_piece"));
        s.set_position_motifs("a", None).unwrap();
        assert!(s.position_motifs_for_game("g").unwrap().is_empty());
    }
}
