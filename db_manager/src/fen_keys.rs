//! One-time rewrite of stored position keys to the current `normalize_fen` form.
//!
//! `normalize_fen` keeps an en passant square only when a capture is actually possible.
//! Keys written before that rule may carry a square no pawn can use, so lookups with the
//! new key would miss them and a re-import would create a second node for the same
//! position. This rewrites those keys and merges any node that now duplicates another,
//! keeping every move, course line and review event.

use crate::{normalize_fen, SqliteStore};

const FEN_KEY_VERSION_KEY: &str = "fen_key_version";
const FEN_KEY_VERSION: &str = "legal-ep-1";

impl SqliteStore {
    /// Rewrite repertoire and opening-tree keys once (guarded by an app setting).
    pub fn migrate_fen_keys(&mut self) -> Result<(), String> {
        if self.get_setting(FEN_KEY_VERSION_KEY)?.as_deref() == Some(FEN_KEY_VERSION) {
            return Ok(());
        }
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        rewrite_repertoire_nodes(&tx)?;
        rewrite_opening_tree(&tx)?;
        tx.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [FEN_KEY_VERSION_KEY, FEN_KEY_VERSION],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }
}

fn sql<T>(r: rusqlite::Result<T>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

/// Only keys with an en passant square can change.
fn stale_keys(conn: &rusqlite::Connection, table: &str) -> Result<Vec<(String, String)>, String> {
    let mut stmt = sql(conn.prepare(&format!(
        "SELECT id, fen FROM {table} WHERE fen NOT LIKE '% % % - %'"
    )))?;
    let rows = sql(stmt.query_map([], |r| {
        Ok((
            r.get::<_, rusqlite::types::Value>(0)?,
            r.get::<_, String>(1)?,
        ))
    }))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, fen) = sql(row)?;
        let id = match id {
            rusqlite::types::Value::Integer(i) => i.to_string(),
            rusqlite::types::Value::Text(t) => t,
            _ => continue,
        };
        let key = normalize_fen(&fen);
        if key != fen {
            out.push((id, key));
        }
    }
    Ok(out)
}

fn rewrite_opening_tree(tx: &rusqlite::Transaction) -> Result<(), String> {
    for (id, key) in stale_keys(tx, "opening_tree")? {
        sql(tx.execute(
            "UPDATE opening_tree SET fen = ?1 WHERE id = ?2",
            [&key, &id],
        ))?;
    }
    Ok(())
}

fn rewrite_repertoire_nodes(tx: &rusqlite::Transaction) -> Result<(), String> {
    for (id, key) in stale_keys(tx, "repertoire_nodes")? {
        let old: i64 = id.parse().map_err(|_| format!("bad node id {id}"))?;
        let side: String = sql(tx.query_row(
            "SELECT side FROM repertoire_nodes WHERE id = ?1",
            [old],
            |r| r.get(0),
        ))?;
        let existing: Option<i64> = match tx.query_row(
            "SELECT id FROM repertoire_nodes WHERE fen = ?1 AND side = ?2",
            rusqlite::params![key, side],
            |r| r.get(0),
        ) {
            Ok(v) => Some(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e.to_string()),
        };
        match existing {
            None => {
                sql(tx.execute(
                    "UPDATE repertoire_nodes SET fen = ?1 WHERE id = ?2",
                    rusqlite::params![key, old],
                ))?;
            }
            Some(target) => merge_node(tx, old, target)?,
        }
    }
    Ok(())
}

/// Fold node `old` into `target`: every edge, course line and review that pointed at
/// `old` (or at a move from it that `target` already has) moves to `target`.
fn merge_node(tx: &rusqlite::Transaction, old: i64, target: i64) -> Result<(), String> {
    sql(tx.execute(
        "UPDATE repertoire_moves SET child_id = ?2 WHERE child_id = ?1",
        [old, target],
    ))?;
    sql(tx.execute(
        "UPDATE course_lines SET root_node_id = ?2 WHERE root_node_id = ?1",
        [old, target],
    ))?;
    let moves: Vec<(i64, String)> = {
        let mut stmt =
            sql(tx.prepare("SELECT id, uci FROM repertoire_moves WHERE parent_id = ?1"))?;
        let rows = sql(stmt.query_map([old], |r| Ok((r.get(0)?, r.get(1)?))))?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(|e| e.to_string())?
    };
    for (move_id, uci) in moves {
        let twin: Option<i64> = match tx.query_row(
            "SELECT id FROM repertoire_moves WHERE parent_id = ?1 AND uci = ?2",
            rusqlite::params![target, uci],
            |r| r.get(0),
        ) {
            Ok(v) => Some(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e.to_string()),
        };
        match twin {
            None => {
                sql(tx.execute(
                    "UPDATE repertoire_moves SET parent_id = ?2 WHERE id = ?1",
                    [move_id, target],
                ))?;
            }
            Some(keep) => {
                // The same move already exists from the merged node: keep that one and
                // point everything that referred to the duplicate at it.
                sql(tx.execute(
                    "UPDATE course_line_moves SET move_id = ?2 WHERE move_id = ?1",
                    [move_id, keep],
                ))?;
                sql(tx.execute(
                    "UPDATE review_events SET move_id = ?2 WHERE move_id = ?1",
                    [move_id, keep],
                ))?;
                sql(tx.execute(
                    "UPDATE review_events SET target_id = ?2
                     WHERE target_type = 'repertoire_move' AND target_id = ?1",
                    [move_id.to_string(), keep.to_string()],
                ))?;
                sql(tx.execute("DELETE FROM repertoire_moves WHERE id = ?1", [move_id]))?;
            }
        }
    }
    sql(tx.execute("DELETE FROM repertoire_nodes WHERE id = ?1", [old]))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{SqliteStore, TrainingStore};

    // After 1. e4 the old rule stored "e3"; no black pawn can capture there.
    const OLD_KEY: &str = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
    const NEW_KEY: &str = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
    const AFTER_E5: &str = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 1";

    fn store() -> SqliteStore {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        s.run_migrations().unwrap();
        s.conn
            .execute("DELETE FROM app_settings WHERE key = 'fen_key_version'", [])
            .unwrap();
        s
    }

    fn node(s: &SqliteStore, fen: &str) -> i64 {
        s.conn
            .execute(
                "INSERT INTO repertoire_nodes (fen, side) VALUES (?1, 'White')",
                [fen],
            )
            .unwrap();
        s.conn.last_insert_rowid()
    }

    fn edge(s: &SqliteStore, parent: i64, child: i64, uci: &str) -> i64 {
        s.conn
            .execute(
                "INSERT INTO repertoire_moves (parent_id, child_id, uci, san, is_my_move, source)
                 VALUES (?1, ?2, ?3, ?3, 1, 'test')",
                rusqlite::params![parent, child, uci],
            )
            .unwrap();
        s.conn.last_insert_rowid()
    }

    fn count(s: &SqliteStore, sql: &str) -> i64 {
        s.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn a_lone_stale_key_is_rewritten() {
        let mut s = store();
        let id = node(&s, OLD_KEY);
        s.migrate_fen_keys().unwrap();
        let fen: String = s
            .conn
            .query_row(
                "SELECT fen FROM repertoire_nodes WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fen, NEW_KEY);
        // Runs once.
        s.conn
            .execute(
                "UPDATE repertoire_nodes SET fen = ?1 WHERE id = ?2",
                rusqlite::params![OLD_KEY, id],
            )
            .unwrap();
        s.migrate_fen_keys().unwrap();
        assert_eq!(
            count(
                &s,
                "SELECT COUNT(*) FROM repertoire_nodes WHERE fen LIKE '% e3 %'"
            ),
            1
        );
    }

    #[test]
    fn a_duplicate_node_is_merged_keeping_moves_and_reviews() {
        let mut s = store();
        let root = node(&s, START);
        let old = node(&s, OLD_KEY);
        let new = node(&s, NEW_KEY);
        let reply = node(&s, AFTER_E5);
        edge(&s, root, old, "e2e4");
        let kept = edge(&s, new, reply, "e7e5");
        let dup = edge(&s, old, reply, "e7e5");
        let other = edge(&s, old, reply, "c7c5");
        s.conn
            .execute(
                "INSERT INTO review_events (id, user_id, target_type, target_id, rating, source, move_id, created_at)
                 VALUES ('r1', 'u', 'repertoire_move', ?1, 3, 'drill', ?2, '2026-01-01')",
                rusqlite::params![dup.to_string(), dup],
            )
            .unwrap();

        s.migrate_fen_keys().unwrap();

        assert_eq!(count(&s, "SELECT COUNT(*) FROM repertoire_nodes"), 3);
        let e4_child: i64 = s
            .conn
            .query_row(
                "SELECT child_id FROM repertoire_moves WHERE uci = 'e2e4'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(e4_child, new);
        let c5_parent: i64 = s
            .conn
            .query_row(
                "SELECT parent_id FROM repertoire_moves WHERE id = ?1",
                [other],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(c5_parent, new);
        let (target, move_id): (String, i64) = s
            .conn
            .query_row(
                "SELECT target_id, move_id FROM review_events WHERE id = 'r1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((target, move_id), (kept.to_string(), kept));
        assert_eq!(count(&s, "SELECT COUNT(*) FROM repertoire_moves"), 3);
    }
}
