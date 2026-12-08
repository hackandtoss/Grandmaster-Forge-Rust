//! Personal repertoire move notes and the Lichess tablebase response cache.
//!
//! Notes are keyed by the edge's parent position (normalized FEN + side) and UCI rather than
//! by `repertoire_moves.id`, so they survive course re-imports and graph rebuilds.

use crate::{normalize_fen, SqliteStore};

impl SqliteStore {
    /// Creates the notes and tablebase-cache tables (idempotent).
    pub fn init_line_extras(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS repertoire_move_notes (
                    fen TEXT NOT NULL,
                    side TEXT NOT NULL,
                    uci TEXT NOT NULL,
                    note TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    PRIMARY KEY (fen, side, uci)
                );
                CREATE TABLE IF NOT EXISTS tablebase_cache (
                    fen TEXT PRIMARY KEY,
                    body TEXT NOT NULL,
                    fetched_at TEXT NOT NULL
                );",
            )
            .map_err(|e| e.to_string())
    }

    /// Saves (or, for an empty note, deletes) the note for the move `uci` played from `fen`.
    pub fn set_move_note(
        &mut self,
        parent_fen: &str,
        side: &str,
        uci: &str,
        note: &str,
        now: &str,
    ) -> Result<(), String> {
        let fen = normalize_fen(parent_fen);
        if note.trim().is_empty() {
            self.conn
                .execute(
                    "DELETE FROM repertoire_move_notes WHERE fen = ?1 AND side = ?2 AND uci = ?3",
                    rusqlite::params![fen, side, uci],
                )
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        self.conn
            .execute(
                "INSERT INTO repertoire_move_notes (fen, side, uci, note, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(fen, side, uci) DO UPDATE SET
                    note = excluded.note, updated_at = excluded.updated_at",
                rusqlite::params![fen, side, uci, note, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_move_note(
        &self,
        parent_fen: &str,
        side: &str,
        uci: &str,
    ) -> Result<Option<String>, String> {
        let fen = normalize_fen(parent_fen);
        match self.conn.query_row(
            "SELECT note FROM repertoire_move_notes WHERE fen = ?1 AND side = ?2 AND uci = ?3",
            rusqlite::params![fen, side, uci],
            |row| row.get::<_, String>(0),
        ) {
            Ok(n) => Ok(Some(n)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Cached tablebase JSON body for a position (key is the normalized FEN).
    pub fn get_tablebase_cache(&self, fen: &str) -> Result<Option<String>, String> {
        match self.conn.query_row(
            "SELECT body FROM tablebase_cache WHERE fen = ?1",
            rusqlite::params![normalize_fen(fen)],
            |row| row.get::<_, String>(0),
        ) {
            Ok(b) => Ok(Some(b)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn put_tablebase_cache(&mut self, fen: &str, body: &str, now: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO tablebase_cache (fen, body, fetched_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(fen) DO UPDATE SET body = excluded.body, fetched_at = excluded.fetched_at",
                rusqlite::params![normalize_fen(fen), body, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TrainingStore;

    fn store() -> SqliteStore {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        s
    }

    const FEN: &str = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";

    #[test]
    fn notes_round_trip_update_and_delete() {
        let mut s = store();
        assert_eq!(s.get_move_note(FEN, "White", "e7e5").unwrap(), None);
        s.set_move_note(FEN, "White", "e7e5", "mirror it", "t1")
            .unwrap();
        assert_eq!(
            s.get_move_note(FEN, "White", "e7e5").unwrap().as_deref(),
            Some("mirror it")
        );
        // Clock fields do not matter: the key is the normalized FEN.
        let other_clock = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 5 9";
        s.set_move_note(other_clock, "White", "e7e5", "updated", "t2")
            .unwrap();
        assert_eq!(
            s.get_move_note(FEN, "White", "e7e5").unwrap().as_deref(),
            Some("updated")
        );
        // Side is part of the key.
        assert_eq!(s.get_move_note(FEN, "Black", "e7e5").unwrap(), None);
        s.set_move_note(FEN, "White", "e7e5", "   ", "t3").unwrap();
        assert_eq!(s.get_move_note(FEN, "White", "e7e5").unwrap(), None);
    }

    #[test]
    fn tablebase_cache_round_trip_and_overwrite() {
        let mut s = store();
        let fen = "8/8/8/4k3/8/3K4/8/R7 w - - 12 40";
        assert_eq!(s.get_tablebase_cache(fen).unwrap(), None);
        s.put_tablebase_cache(fen, "{\"a\":1}", "t1").unwrap();
        assert_eq!(
            s.get_tablebase_cache("8/8/8/4k3/8/3K4/8/R7 w - - 0 1")
                .unwrap()
                .as_deref(),
            Some("{\"a\":1}")
        );
        s.put_tablebase_cache(fen, "{\"a\":2}", "t2").unwrap();
        assert_eq!(
            s.get_tablebase_cache(fen).unwrap().as_deref(),
            Some("{\"a\":2}")
        );
    }

    #[test]
    fn init_is_idempotent() {
        let mut s = store();
        s.init_line_extras().unwrap();
        s.init_line_extras().unwrap();
    }
}
