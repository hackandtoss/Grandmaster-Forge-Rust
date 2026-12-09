//! Opening Insights storage: a cache of Lichess explorer responses so the gap
//! finder never refetches a position within the reuse window.

use crate::SqliteStore;

pub const EXPLORER_CACHE_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS explorer_cache (
    fen TEXT NOT NULL,
    params TEXT NOT NULL,
    json TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (fen, params)
)";

/// Cached explorer responses older than this are refetched.
pub const EXPLORER_CACHE_MAX_AGE_SECS: i64 = 30 * 24 * 3600;

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl SqliteStore {
    pub fn init_insights_schema(&self) -> Result<(), String> {
        self.conn
            .execute(EXPLORER_CACHE_SCHEMA, [])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Cached JSON for `(fen, params)` if it was fetched within `max_age_secs`.
    pub fn explorer_cache_get(
        &self,
        fen: &str,
        params: &str,
        max_age_secs: i64,
    ) -> Result<Option<String>, String> {
        self.init_insights_schema()?;
        let key = crate::normalize_fen(fen);
        match self.conn.query_row(
            "SELECT json, fetched_at FROM explorer_cache WHERE fen = ?1 AND params = ?2",
            rusqlite::params![key, params],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        ) {
            Ok((json, at)) if now_secs() - at <= max_age_secs => Ok(Some(json)),
            Ok(_) | Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn explorer_cache_put(&self, fen: &str, params: &str, json: &str) -> Result<(), String> {
        self.explorer_cache_put_at(fen, params, json, now_secs())
    }

    pub fn explorer_cache_put_at(
        &self,
        fen: &str,
        params: &str,
        json: &str,
        fetched_at: i64,
    ) -> Result<(), String> {
        self.init_insights_schema()?;
        self.conn
            .execute(
                "INSERT INTO explorer_cache (fen, params, json, fetched_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(fen, params) DO UPDATE SET json = excluded.json, fetched_at = excluded.fetched_at",
                rusqlite::params![crate::normalize_fen(fen), params, json, fetched_at],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    #[test]
    fn cache_roundtrip_and_params_isolation() {
        let db = SqliteStore::new_in_memory().expect("db");
        assert_eq!(
            db.explorer_cache_get(FEN, "a", EXPLORER_CACHE_MAX_AGE_SECS)
                .expect("get"),
            None
        );
        db.explorer_cache_put(FEN, "a", "{\"x\":1}").expect("put");
        assert_eq!(
            db.explorer_cache_get(FEN, "a", EXPLORER_CACHE_MAX_AGE_SECS)
                .expect("get")
                .as_deref(),
            Some("{\"x\":1}")
        );
        assert!(db
            .explorer_cache_get(FEN, "b", EXPLORER_CACHE_MAX_AGE_SECS)
            .expect("get")
            .is_none());
        // move counters in the FEN do not matter
        assert!(db
            .explorer_cache_get(
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 5 9",
                "a",
                EXPLORER_CACHE_MAX_AGE_SECS
            )
            .expect("get")
            .is_some());
    }

    #[test]
    fn stale_entries_are_ignored() {
        let db = SqliteStore::new_in_memory().expect("db");
        let old = now_secs() - EXPLORER_CACHE_MAX_AGE_SECS - 10;
        db.explorer_cache_put_at(FEN, "a", "{}", old).expect("put");
        assert!(db
            .explorer_cache_get(FEN, "a", EXPLORER_CACHE_MAX_AGE_SECS)
            .expect("get")
            .is_none());
        db.explorer_cache_put(FEN, "a", "{\"n\":2}").expect("put");
        assert!(db
            .explorer_cache_get(FEN, "a", EXPLORER_CACHE_MAX_AGE_SECS)
            .expect("get")
            .is_some());
    }
}
