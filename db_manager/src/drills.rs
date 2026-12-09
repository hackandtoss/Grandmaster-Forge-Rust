//! Persistence for the Drills page (puzzle rush / streak, coordinates, visualization).
//!
//! One row per finished run in `drill_runs`. The summary functions at the bottom
//! (`drill_bests`, `drill_runs_per_day`) are intentionally generic so a Progress
//! page can call them later.

#[cfg(test)]
use crate::TrainingStore;
use crate::{PuzzleRecord, SqliteStore};

const CREATE_DRILL_RUNS: &str = "CREATE TABLE IF NOT EXISTS drill_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    mode TEXT NOT NULL,
    variant TEXT NOT NULL DEFAULT '',
    score INTEGER NOT NULL,
    details TEXT NOT NULL DEFAULT '{}',
    started_at TEXT NOT NULL,
    duration_secs INTEGER NOT NULL DEFAULT 0
)";
const CREATE_DRILL_RUNS_IDX: &str =
    "CREATE INDEX IF NOT EXISTS idx_drill_runs_mode ON drill_runs(mode, variant, score)";

/// One finished drill run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrillRun {
    pub id: i64,
    /// "rush", "streak", "coords", "recall" or "follow".
    pub mode: String,
    /// Mode-specific key, e.g. "3min", "survival", "find_white".
    pub variant: String,
    pub score: i64,
    /// JSON text with mode-specific extras (misses, accuracy, ...).
    pub details: String,
    /// Local "YYYY-MM-DD HH:MM:SS".
    pub started_at: String,
    pub duration_secs: i64,
}

/// Personal best for one (mode, variant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrillBest {
    pub mode: String,
    pub variant: String,
    pub best_score: i64,
    pub runs: i64,
}

impl SqliteStore {
    /// Create the drill tables (idempotent). Called from `bootstrap`.
    pub fn ensure_drill_tables(&self) -> Result<(), String> {
        self.conn
            .execute(CREATE_DRILL_RUNS, [])
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(CREATE_DRILL_RUNS_IDX, [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Store a finished run; returns its row id.
    pub fn insert_drill_run(
        &self,
        mode: &str,
        variant: &str,
        score: i64,
        details: &str,
        started_at: &str,
        duration_secs: i64,
    ) -> Result<i64, String> {
        self.ensure_drill_tables()?;
        self.conn
            .execute(
                "INSERT INTO drill_runs (mode, variant, score, details, started_at, duration_secs)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![mode, variant, score, details, started_at, duration_secs],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Highest score saved for a (mode, variant), if any run exists.
    pub fn drill_best(&self, mode: &str, variant: &str) -> Result<Option<i64>, String> {
        self.ensure_drill_tables()?;
        self.conn
            .query_row(
                "SELECT MAX(score) FROM drill_runs WHERE mode = ?1 AND variant = ?2",
                rusqlite::params![mode, variant],
                |r| r.get::<_, Option<i64>>(0),
            )
            .map_err(|e| e.to_string())
    }

    /// Newest runs of a mode (all variants), most recent first.
    pub fn drill_recent_runs(&self, mode: &str, limit: usize) -> Result<Vec<DrillRun>, String> {
        self.ensure_drill_tables()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, mode, variant, score, details, started_at, duration_secs
                 FROM drill_runs WHERE mode = ?1
                 ORDER BY started_at DESC, id DESC LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![mode, limit as i64], |r| {
                Ok(DrillRun {
                    id: r.get(0)?,
                    mode: r.get(1)?,
                    variant: r.get(2)?,
                    score: r.get(3)?,
                    details: r.get(4)?,
                    started_at: r.get(5)?,
                    duration_secs: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Personal best and run count for every (mode, variant) ever played.
    pub fn drill_bests(&self) -> Result<Vec<DrillBest>, String> {
        self.ensure_drill_tables()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT mode, variant, MAX(score), COUNT(*) FROM drill_runs
                 GROUP BY mode, variant ORDER BY mode, variant",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DrillBest {
                    mode: r.get(0)?,
                    variant: r.get(1)?,
                    best_score: r.get(2)?,
                    runs: r.get(3)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Runs per local day, oldest first, for runs started on or after `since`
    /// ("YYYY-MM-DD"). Optionally restricted to one mode.
    pub fn drill_runs_per_day(
        &self,
        since: &str,
        mode: Option<&str>,
    ) -> Result<Vec<(String, i64)>, String> {
        self.ensure_drill_tables()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT substr(started_at, 1, 10) AS day, COUNT(*) FROM drill_runs
                 WHERE substr(started_at, 1, 10) >= ?1 AND (?2 IS NULL OR mode = ?2)
                 GROUP BY day ORDER BY day",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![since, mode], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Up to `limit` puzzles of any source, nearest to `target` rating first with
    /// random jitter so repeated calls do not return the same list.
    pub fn drill_puzzles_near(
        &self,
        target: i32,
        limit: usize,
    ) -> Result<Vec<PuzzleRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, fen, solution_uci, theme, difficulty FROM puzzles
                 ORDER BY ABS(difficulty - ?1) + (ABS(RANDOM()) % 120) LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(
                rusqlite::params![target, limit as i64],
                Self::map_puzzle_row,
            )
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// A random non-starting position from the repertoire graph, if any.
    pub fn drill_random_repertoire_fen(&self) -> Result<Option<String>, String> {
        match self.conn.query_row(
            "SELECT fen FROM repertoire_nodes
             WHERE fen NOT LIKE 'rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR%'
             ORDER BY RANDOM() LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        ) {
            Ok(f) => Ok(Some(f)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> SqliteStore {
        let s = SqliteStore::new_in_memory().unwrap();
        s.ensure_drill_tables().unwrap();
        s
    }

    #[test]
    fn best_runs_and_recent_order() {
        let s = store();
        assert_eq!(s.drill_best("rush", "3min").unwrap(), None);
        s.insert_drill_run("rush", "3min", 7, "{}", "2026-01-01 10:00:00", 180)
            .unwrap();
        s.insert_drill_run("rush", "3min", 12, "{}", "2026-01-02 10:00:00", 180)
            .unwrap();
        s.insert_drill_run("rush", "5min", 3, "{}", "2026-01-03 10:00:00", 60)
            .unwrap();
        s.insert_drill_run("streak", "", 4, "{}", "2026-01-03 11:00:00", 30)
            .unwrap();
        assert_eq!(s.drill_best("rush", "3min").unwrap(), Some(12));
        assert_eq!(s.drill_best("rush", "5min").unwrap(), Some(3));
        let recent = s.drill_recent_runs("rush", 2).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].variant, "5min");
        assert_eq!(recent[1].score, 12);
        let bests = s.drill_bests().unwrap();
        assert_eq!(bests.len(), 3);
        assert!(bests
            .iter()
            .any(|b| b.mode == "rush" && b.variant == "3min" && b.best_score == 12 && b.runs == 2));
    }

    #[test]
    fn runs_per_day_groups_and_filters() {
        let s = store();
        for (t, m) in [
            ("2026-01-01 10:00:00", "rush"),
            ("2026-01-01 12:00:00", "coords"),
            ("2026-01-03 09:00:00", "rush"),
        ] {
            s.insert_drill_run(m, "x", 1, "{}", t, 10).unwrap();
        }
        let all = s.drill_runs_per_day("2026-01-01", None).unwrap();
        assert_eq!(
            all,
            vec![("2026-01-01".to_string(), 2), ("2026-01-03".to_string(), 1)]
        );
        let rush = s.drill_runs_per_day("2026-01-02", Some("rush")).unwrap();
        assert_eq!(rush, vec![("2026-01-03".to_string(), 1)]);
    }

    #[test]
    fn puzzles_near_prefers_close_ratings() {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        for (id, d) in [("a", 600), ("b", 1500), ("c", 2400)] {
            s.insert_puzzle(&PuzzleRecord {
                id: id.into(),
                fen: "8/8/8/8/8/8/8/K6k w - - 0 1".into(),
                solution_uci: "a1a2".into(),
                theme: "x".into(),
                difficulty: d,
            })
            .unwrap();
        }
        let got = s.drill_puzzles_near(1500, 1).unwrap();
        assert_eq!(got[0].id, "b");
        assert_eq!(s.drill_puzzles_near(1500, 10).unwrap().len(), 3);
    }
}
