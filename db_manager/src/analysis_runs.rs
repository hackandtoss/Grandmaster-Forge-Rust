//! Database records describing each engine analysis pass.

use crate::SqliteStore;

/// Provenance captured for one analysis of a stored game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisRun {
    pub id: String,
    pub game_id: String,
    pub engine_name: String,
    /// Full `id name` string reported during the UCI handshake, when available.
    pub engine_id: Option<String>,
    pub depth: u32,
    pub multipv: u32,
    pub movetime_cap_ms: Option<u64>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub plies_total: u32,
    pub plies_failed: u32,
}

/// Number of games whose latest recorded analysis used the exact search depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisDepthCount {
    pub depth: u32,
    pub games: u32,
}

impl SqliteStore {
    /// Create the idempotent analysis provenance schema and migrate old position tables.
    pub fn init_analysis_runs(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS analysis_runs (
                id TEXT PRIMARY KEY,
                game_id TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                engine_name TEXT NOT NULL,
                engine_id TEXT,
                depth INTEGER NOT NULL,
                multipv INTEGER NOT NULL,
                movetime_cap_ms INTEGER,
                started_at TEXT NOT NULL,
                finished_at TEXT,
                plies_total INTEGER NOT NULL DEFAULT 0,
                plies_failed INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_analysis_runs_game_latest
                ON analysis_runs(game_id, started_at DESC, id DESC);",
            )
            .map_err(|e| e.to_string())?;
        let has_column: bool = self.conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('positions') WHERE name = 'analysis_run_id'",
            [],
            |row| row.get::<_, i64>(0),
        ).map_err(|e| e.to_string())? > 0;
        if !has_column {
            self.conn
                .execute_batch("ALTER TABLE positions ADD COLUMN analysis_run_id TEXT")
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Start a run before its first ply is analyzed.
    pub fn start_analysis_run(&self, run: &AnalysisRun) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO analysis_runs
             (id, game_id, engine_name, engine_id, depth, multipv, movetime_cap_ms,
              started_at, finished_at, plies_total, plies_failed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                rusqlite::params![
                    run.id,
                    run.game_id,
                    run.engine_name,
                    run.engine_id,
                    run.depth,
                    run.multipv,
                    run.movetime_cap_ms,
                    run.started_at,
                    run.finished_at,
                    run.plies_total,
                    run.plies_failed
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Mark a run complete and store the observed ply totals.
    pub fn finish_analysis_run(
        &self,
        run_id: &str,
        finished_at: &str,
        plies_total: u32,
        plies_failed: u32,
    ) -> Result<(), String> {
        let changed = self
            .conn
            .execute(
                "UPDATE analysis_runs SET finished_at = ?2, plies_total = ?3, plies_failed = ?4
             WHERE id = ?1",
                rusqlite::params![run_id, finished_at, plies_total, plies_failed],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("analysis run not found: {run_id}"));
        }
        Ok(())
    }

    /// Latest analysis metadata for a game, or `None` if it has not been analyzed.
    pub fn latest_analysis_run(&self, game_id: &str) -> Result<Option<AnalysisRun>, String> {
        self.conn
            .query_row(
                "SELECT id, game_id, engine_name, engine_id, depth, multipv, movetime_cap_ms,
                    started_at, finished_at, plies_total, plies_failed
             FROM analysis_runs WHERE game_id = ?1 AND finished_at IS NOT NULL
             ORDER BY started_at DESC, id DESC LIMIT 1",
                [game_id],
                |row| {
                    Ok(AnalysisRun {
                        id: row.get(0)?,
                        game_id: row.get(1)?,
                        engine_name: row.get(2)?,
                        engine_id: row.get(3)?,
                        depth: row.get(4)?,
                        multipv: row.get(5)?,
                        movetime_cap_ms: row.get(6)?,
                        started_at: row.get(7)?,
                        finished_at: row.get(8)?,
                        plies_total: row.get(9)?,
                        plies_failed: row.get(10)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Count analyzed games per depth, considering only each game's latest run.
    pub fn analysis_depth_summary(&self) -> Result<Vec<AnalysisDepthCount>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT r.depth, COUNT(*) FROM analysis_runs r
             WHERE r.finished_at IS NOT NULL
               AND r.id = (SELECT latest.id FROM analysis_runs latest
                           WHERE latest.game_id = r.game_id AND latest.finished_at IS NOT NULL
                           ORDER BY latest.started_at DESC, latest.id DESC LIMIT 1)
             GROUP BY r.depth ORDER BY r.depth",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AnalysisDepthCount {
                    depth: row.get(0)?,
                    games: row.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
}

use rusqlite::OptionalExtension;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameRecord, PositionRecord, TrainingStore};

    fn store() -> SqliteStore {
        let mut store = SqliteStore::new_in_memory().expect("in-memory store");
        store.bootstrap().expect("bootstrap");
        store
    }

    fn game(store: &mut SqliteStore, id: &str) {
        store
            .insert_game(&GameRecord {
                id: id.into(),
                source: "test".into(),
                white: "W".into(),
                black: "B".into(),
                result: None,
                eco: None,
                pgn: String::new(),
                played_at: None,
            })
            .expect("insert game");
        store
            .insert_position(&PositionRecord {
                id: format!("{id}-1"),
                game_id: id.into(),
                ply: 1,
                fen: "8/8/8/8/8/8/8/8 w - - 0 1".into(),
                played_move: "e2e4".into(),
                centipawn_loss: None,
                mistake_class: None,
                best_move: None,
                tactical_theme: None,
                tactical_note: None,
                eval_cp: None,
                analysis_run_id: None,
            })
            .expect("insert position");
    }

    fn run(id: &str, game_id: &str, depth: u32, started_at: &str) -> AnalysisRun {
        AnalysisRun {
            id: id.into(),
            game_id: game_id.into(),
            engine_name: "Stockfish".into(),
            engine_id: Some("Stockfish 17.1".into()),
            depth,
            multipv: 2,
            movetime_cap_ms: Some(500),
            started_at: started_at.into(),
            finished_at: None,
            plies_total: 0,
            plies_failed: 0,
        }
    }

    #[test]
    fn run_round_trip_and_depth_summary_use_latest_per_game() {
        let mut store = store();
        game(&mut store, "g1");
        game(&mut store, "g2");
        let first = run("r1", "g1", 8, "2026-01-01T00:00:00Z");
        let latest = run("r2", "g1", 18, "2026-01-02T00:00:00Z");
        let other = run("r3", "g2", 8, "2026-01-01T00:00:00Z");
        store.start_analysis_run(&first).unwrap();
        store.start_analysis_run(&latest).unwrap();
        store.start_analysis_run(&other).unwrap();
        store
            .finish_analysis_run("r2", "2026-01-02T00:01:00Z", 20, 1)
            .unwrap();
        store
            .finish_analysis_run("r3", "2026-01-01T00:01:00Z", 1, 0)
            .unwrap();
        assert_eq!(
            store
                .latest_analysis_run("g1")
                .unwrap()
                .unwrap()
                .plies_failed,
            1
        );
        assert_eq!(
            store.analysis_depth_summary().unwrap(),
            vec![
                AnalysisDepthCount { depth: 8, games: 1 },
                AnalysisDepthCount {
                    depth: 18,
                    games: 1
                },
            ]
        );
    }

    #[test]
    fn old_positions_table_migrates_without_losing_rows() {
        let mut store = SqliteStore::new_in_memory().expect("store");
        store.conn.execute_batch(
            "CREATE TABLE games (id TEXT PRIMARY KEY, source TEXT NOT NULL, white TEXT NOT NULL,
             black TEXT NOT NULL, result TEXT, eco TEXT, pgn TEXT NOT NULL, played_at TEXT);
             CREATE TABLE positions (id TEXT PRIMARY KEY, game_id TEXT NOT NULL, ply INTEGER NOT NULL,
             fen TEXT NOT NULL, played_move TEXT NOT NULL, centipawn_loss INTEGER, mistake_class TEXT,
             best_move TEXT, tactical_theme TEXT, tactical_note TEXT, eval_cp INTEGER);
             INSERT INTO games VALUES ('old', 'test', 'W', 'B', NULL, NULL, '', NULL);
             INSERT INTO positions VALUES ('old-1', 'old', 1, 'fen', 'e2e4', 5, 'Good', NULL, NULL, NULL, 10);"
        ).unwrap();
        store.init_analysis_runs().unwrap();
        let row: (i64, i64, Option<String>) = store.conn.query_row(
            "SELECT COUNT(*), MIN(eval_cp), MIN(analysis_run_id) FROM positions WHERE id='old-1'",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).unwrap();
        assert_eq!(row, (1, 10, None));
        store.init_analysis_runs().unwrap();
    }
}
