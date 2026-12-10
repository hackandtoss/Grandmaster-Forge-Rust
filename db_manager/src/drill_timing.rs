//! How long repertoire drill answers take, and the FSRS state of due moves.
//!
//! `review_events.duration_ms` is a nullable column (NULL for events recorded before
//! timing existed, or for sources that are not timed). The plan builder averages it to
//! estimate how long a line review takes, and reads the FSRS state of due moves to
//! estimate how much has been forgotten.

use crate::SqliteStore;

/// One answer longer than this is a break, not thinking time; it is capped in averages.
pub const MAX_ANSWER_MS: i64 = 120_000;

/// Mean drill answer time and how many answers it is based on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrillTiming {
    pub avg_seconds: f64,
    pub samples: u32,
}

impl SqliteStore {
    /// Add `review_events.duration_ms` to databases made before it existed (idempotent).
    pub fn init_drill_timing(&mut self) -> Result<(), String> {
        let has: bool = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('review_events') WHERE name = 'duration_ms'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())?
            > 0;
        if !has {
            self.conn
                .execute_batch("ALTER TABLE review_events ADD COLUMN duration_ms INTEGER")
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Store how long the answer behind a review event took.
    pub fn set_review_event_duration(&mut self, event_id: &str, ms: u64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE review_events SET duration_ms = ?1 WHERE id = ?2",
                rusqlite::params![ms.min(i64::MAX as u64) as i64, event_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Stored answer durations (ms, NULL = not timed) of one target's review events,
    /// oldest first.
    pub fn review_durations_for_target(
        &self,
        target_type: &str,
        target_id: &str,
    ) -> Result<Vec<Option<u64>>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT duration_ms FROM review_events
                 WHERE target_type = ?1 AND target_id = ?2 ORDER BY created_at, rowid",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([target_type, target_id], |r| r.get::<_, Option<i64>>(0))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?.map(|ms| ms.max(0) as u64));
        }
        Ok(out)
    }

    /// Average seconds per timed drill answer (each capped at [`MAX_ANSWER_MS`]).
    pub fn avg_drill_timing(&self) -> Result<Option<DrillTiming>, String> {
        self.conn
            .query_row(
                "SELECT AVG(MIN(duration_ms, ?1)), COUNT(*) FROM review_events
                 WHERE source = 'drill' AND duration_ms IS NOT NULL AND duration_ms > 0",
                [MAX_ANSWER_MS],
                |r| {
                    let n: u32 = r.get(1)?;
                    Ok(r.get::<_, Option<f64>>(0)?
                        .filter(|_| n > 0)
                        .map(|ms| DrillTiming {
                            avg_seconds: ms / 1000.0,
                            samples: n,
                        }))
                },
            )
            .map_err(|e| e.to_string())
    }

    /// (stability in days, days since last review) of the user's repertoire moves that
    /// have FSRS state and are due on `today` (`YYYY-MM-DD`); at most `limit`, most
    /// overdue first.
    pub fn due_fsrs_states(&self, today: &str, limit: usize) -> Result<Vec<(f64, f64)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT fsrs_stability, julianday(?1) - julianday(fsrs_last_review)
                 FROM repertoire_moves
                 WHERE is_my_move = 1 AND fsrs_stability IS NOT NULL
                   AND fsrs_last_review IS NOT NULL
                   AND srs_due_date <> '' AND srs_due_date <= ?1
                 ORDER BY srs_due_date ASC LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![today, limit as i64], |r| {
                Ok((r.get::<_, f64>(0)?, r.get::<_, Option<f64>>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (s, days) = row.map_err(|e| e.to_string())?;
            if let Some(d) = days {
                out.push((s, d.max(0.0)));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ReviewEventRecord, TrainingStore};

    fn store() -> SqliteStore {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        s.run_migrations().unwrap();
        s
    }

    fn event(id: &str, source: &str) -> ReviewEventRecord {
        ReviewEventRecord {
            id: id.into(),
            user_id: "default_user".into(),
            target_type: "repertoire_move".into(),
            target_id: "1".into(),
            rating: 3,
            source: source.into(),
            course_id: None,
            line_id: None,
            move_id: Some(1),
            created_at: "2026-12-08T10:00:00Z".into(),
        }
    }

    #[test]
    fn duration_is_recorded_and_averaged() {
        let mut s = store();
        assert_eq!(s.avg_drill_timing().unwrap(), None);
        for (id, src) in [("a", "drill"), ("b", "drill"), ("c", "drill"), ("d", "bot")] {
            s.insert_review_event(&event(id, src)).unwrap();
        }
        s.set_review_event_duration("a", 4_000).unwrap();
        s.set_review_event_duration("b", 8_000).unwrap();
        s.set_review_event_duration("d", 60_000).unwrap(); // not a drill
        let t = s.avg_drill_timing().unwrap().unwrap();
        assert_eq!(t.samples, 2); // "c" has no duration
        assert!((t.avg_seconds - 6.0).abs() < 1e-9);
        // A long break counts as the cap, not as an hour of thinking.
        s.set_review_event_duration("c", 3_600_000).unwrap();
        let t = s.avg_drill_timing().unwrap().unwrap();
        assert_eq!(t.samples, 3);
        assert!((t.avg_seconds - (4.0 + 8.0 + 120.0) / 3.0).abs() < 1e-9);
    }

    #[test]
    fn old_review_events_table_is_migrated_in_place() {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.conn
            .execute_batch(
                "CREATE TABLE review_events (id TEXT PRIMARY KEY, user_id TEXT NOT NULL,
                 target_type TEXT NOT NULL, target_id TEXT NOT NULL, rating INTEGER NOT NULL,
                 source TEXT NOT NULL, course_id TEXT, line_id TEXT, move_id INTEGER,
                 created_at TEXT NOT NULL);
                 INSERT INTO review_events VALUES
                 ('old', 'u', 'repertoire_move', '1', 3, 'drill', NULL, NULL, 1, '2026-01-01');",
            )
            .unwrap();
        s.init_drill_timing().unwrap();
        s.init_drill_timing().unwrap(); // idempotent
                                        // The old row survives with a NULL duration and is ignored by the average.
        assert_eq!(s.avg_drill_timing().unwrap(), None);
        s.set_review_event_duration("old", 5_000).unwrap();
        assert_eq!(s.avg_drill_timing().unwrap().unwrap().samples, 1);
    }

    #[test]
    fn due_states_report_stability_and_days_since_review() {
        let s = store();
        s.conn
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO repertoire_moves (id, parent_id, child_id, uci, san, is_my_move,
                    source, fsrs_stability, fsrs_difficulty, fsrs_last_review, srs_reps,
                    srs_due_date)
                 VALUES (1, 1, 2, 'e2e4', 'e4', 1, 't', 10.0, 5.0, '2026-12-01', 2, '2026-12-08'),
                        (2, 2, 3, 'e7e5', 'e5', 0, 't', 10.0, 5.0, '2026-12-01', 2, '2026-12-08'),
                        (3, 3, 4, 'g1f3', 'Nf3', 1, 't', 10.0, 5.0, '2026-12-01', 2, '2026-12-30');",
            )
            .unwrap();
        let v = s.due_fsrs_states("2026-12-08", 100).unwrap();
        assert_eq!(v, vec![(10.0, 7.0)]); // only my move, only the due one
    }
}
