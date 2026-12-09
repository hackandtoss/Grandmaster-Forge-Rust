//! Opening tree explorer: master statistics from `opening_tree` merged with the
//! user's repertoire graph (`repertoire_moves`), plus adoption of an explored
//! move into the repertoire (optionally as a named course line).

use crate::service::{AdoptMoveResult, ExplorerMove, ExplorerReport, ForgeService};
use crate::tree;
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Position};
use std::collections::BTreeMap;

const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

fn canonical_side(side: &str) -> Result<&'static str, String> {
    match side.trim().to_ascii_lowercase().as_str() {
        "white" | "w" => Ok("White"),
        "black" | "b" => Ok("Black"),
        other => Err(format!("side must be White or Black, got '{other}'")),
    }
}

fn parse_pos(fen: &str) -> Result<Chess, String> {
    let parsed: Fen = fen.parse().map_err(|e| format!("bad FEN '{fen}': {e}"))?;
    parsed
        .into_position(CastlingMode::Standard)
        .map_err(|e| format!("illegal position '{fen}': {e}"))
}

fn pct(part: i64, total: i64) -> f32 {
    if total <= 0 {
        0.0
    } else {
        part as f32 * 100.0 / total as f32
    }
}

#[derive(Default)]
struct Agg {
    games: i64,
    white: i64,
    draws: i64,
    black: i64,
    // (games of best node so far, name, eco)
    best_named: Option<(i64, Option<String>, Option<String>)>,
}

impl ForgeService {
    /// Opening tree statistics for the moves available from `fen`, merged with
    /// the user's repertoire for `side` ("White"/"Black").
    pub fn explore_position(&self, fen: &str, side: &str) -> Result<ExplorerReport, String> {
        let side = canonical_side(side)?;
        let pos = parse_pos(fen)?;
        let norm = tree::position_key(&pos);
        let tree_available = self.db.opening_tree_count()? > 0;

        let opening_name = self
            .db
            .get_opening_tree_nodes_at_fen(&norm)?
            .into_iter()
            .find_map(|n| n.opening_name.filter(|s| !s.trim().is_empty()));

        let mut agg: BTreeMap<String, Agg> = BTreeMap::new();
        for node in self.db.get_opening_tree_children_for_fen(&norm)? {
            let a = agg.entry(node.move_uci.clone()).or_default();
            a.games += node.master_games;
            a.white += node.white_wins;
            a.draws += node.draws;
            a.black += node.black_wins;
            let better = a
                .best_named
                .as_ref()
                .is_none_or(|(g, _, _)| node.master_games > *g);
            if better && (node.opening_name.is_some() || node.eco.is_some()) {
                a.best_named = Some((node.master_games, node.opening_name, node.eco));
            }
        }

        let rep: BTreeMap<String, (i64, String)> = self
            .db
            .get_repertoire_moves_from(&norm, side)?
            .into_iter()
            .map(|m| (m.uci, (m.id, m.san)))
            .collect();

        let mut moves: Vec<ExplorerMove> = Vec::new();
        for (uci, a) in &agg {
            let Some(san) = uci
                .parse::<Uci>()
                .ok()
                .and_then(|u| u.to_move(&pos).ok())
                .map(|m| San::from_move(&pos, &m).to_string())
            else {
                continue; // stale/corrupt tree row that is illegal here
            };
            let decided = a.white + a.draws + a.black;
            let (name, eco) = a
                .best_named
                .clone()
                .map_or((None, None), |(_, n, e)| (n, e));
            moves.push(ExplorerMove {
                uci: uci.clone(),
                san,
                master_games: a.games,
                white_wins: a.white,
                draws: a.draws,
                black_wins: a.black,
                white_pct: pct(a.white, decided),
                draw_pct: pct(a.draws, decided),
                black_pct: pct(a.black, decided),
                in_repertoire: rep.contains_key(uci),
                repertoire_move_id: rep.get(uci).map(|(id, _)| *id),
                opening_name: name,
                eco,
            });
        }
        moves.sort_by(|a, b| {
            b.master_games
                .cmp(&a.master_games)
                .then_with(|| a.uci.cmp(&b.uci))
        });
        // Repertoire-only moves (not in the tree), stable by edge id.
        let mut only: Vec<(&String, &(i64, String))> =
            rep.iter().filter(|(u, _)| !agg.contains_key(*u)).collect();
        only.sort_by_key(|(_, (id, _))| *id);
        for (uci, (id, san)) in only {
            moves.push(ExplorerMove {
                uci: uci.clone(),
                san: san.clone(),
                master_games: 0,
                white_wins: 0,
                draws: 0,
                black_wins: 0,
                white_pct: 0.0,
                draw_pct: 0.0,
                black_pct: 0.0,
                in_repertoire: true,
                repertoire_move_id: Some(*id),
                opening_name: None,
                eco: None,
            });
        }

        Ok(ExplorerReport {
            fen: norm,
            side: side.to_string(),
            opening_name,
            tree_available,
            moves,
        })
    }

    /// Adopt `uci` (played after `path_uci` from the standard start position) into the
    /// repertoire graph for `side` with source "explorer". The whole path plus the move
    /// is validated with shakmaty before anything is written. With `chapter_id`, the line
    /// is also recorded as a named course line (opening name if known, else numbered SAN).
    pub fn adopt_explorer_move(
        &mut self,
        path_uci: &[String],
        uci: &str,
        side: &str,
        chapter_id: Option<&str>,
    ) -> Result<AdoptMoveResult, String> {
        let side = canonical_side(side)?;
        let mut all: Vec<String> = path_uci.to_vec();
        all.push(uci.to_string());

        let mut pos = parse_pos(START_FEN)?;
        let mut parent_key = String::new();
        let mut sans: Vec<String> = Vec::with_capacity(all.len());
        let mut last_san = String::new();
        // Store canonical UCI (e.g. castling "e1h1" -> "e1g1") so graph edges match
        // tree/explorer moves and never duplicate.
        let mut canonical: Vec<String> = Vec::with_capacity(all.len());
        for (i, u) in all.iter().enumerate() {
            parent_key = tree::position_key(&pos);
            let parsed: Uci = u.parse().map_err(|e| format!("bad UCI '{u}': {e}"))?;
            let m = parsed
                .to_move(&pos)
                .map_err(|e| format!("illegal move '{u}' at ply {}: {e}", i + 1))?;
            last_san = San::from_move(&pos, &m).to_string();
            canonical.push(Uci::from_move(&m, shakmaty::CastlingMode::Standard).to_string());
            sans.push(if pos.turn() == shakmaty::Color::White {
                format!("{}. {last_san}", i / 2 + 1)
            } else if i == 0 {
                format!("{}... {last_san}", i / 2 + 1)
            } else {
                last_san.clone()
            });
            pos = pos
                .play(&m)
                .map_err(|e| format!("cannot play '{u}': {e}"))?;
        }
        let child_fen = tree::position_key(&pos);
        let all = canonical;

        let before = self.db.repertoire_move_count()?;
        let course_line_id = if let Some(chapter) = chapter_id {
            let title = self
                .db
                .get_opening_tree_nodes_at_fen(&child_fen)?
                .into_iter()
                .find_map(|n| n.opening_name.filter(|s| !s.trim().is_empty()))
                .unwrap_or_else(|| sans.join(" "));
            Some(tree::import_uci_line_as_course_line(
                &mut self.db,
                START_FEN,
                &all,
                side,
                "explorer",
                chapter,
                &title,
            )?)
        } else {
            self.db.run_in_savepoint(|db| {
                let mut fen = START_FEN.to_string();
                for u in &all {
                    fen = tree::add_move_edge(db, &fen, u, side, "explorer")?.1;
                }
                Ok(())
            })?;
            None
        };
        let after = self.db.repertoire_move_count()?;

        let move_id = self
            .db
            .get_repertoire_moves_from(&parent_key, side)?
            .into_iter()
            .find(|m| all.last().is_some_and(|last| &m.uci == last))
            .map(|m| m.id)
            .ok_or_else(|| "adopted move missing from repertoire graph".to_string())?;

        Ok(AdoptMoveResult {
            move_id,
            san: last_san,
            child_fen,
            new_edges: after.saturating_sub(before),
            course_line_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::uci_to_san_and_post_fen;
    use db_manager::{OpeningNode, SqliteStore, TrainingStore};

    fn svc() -> ForgeService {
        let mut db = SqliteStore::new_in_memory().expect("db");
        db.bootstrap().expect("bootstrap");
        ForgeService::from_store(db, ":memory:", "stockfish")
    }

    /// Insert a tree node for `uci` played from `parent_fen`; returns (id, fen after).
    #[allow(clippy::too_many_arguments)]
    fn node(
        svc: &mut ForgeService,
        id: &str,
        parent: Option<&str>,
        parent_fen: &str,
        uci: &str,
        games: i64,
        name: Option<&str>,
    ) -> String {
        let (san, post) = uci_to_san_and_post_fen(parent_fen, uci).expect("legal");
        svc.db
            .insert_opening_node(&OpeningNode {
                id: id.into(),
                parent_id: parent.map(str::to_string),
                move_uci: uci.into(),
                move_san: san,
                // Store a non-normalized FEN (real clocks) to prove normalized matching.
                fen: post.clone(),
                eco: name.map(|_| "B20".to_string()),
                opening_name: name.map(str::to_string),
                master_games: games,
                white_wins: games * 4 / 10,
                draws: games * 3 / 10,
                black_wins: games - games * 4 / 10 - games * 3 / 10,
            })
            .expect("node");
        post
    }

    fn seeded() -> ForgeService {
        let mut s = svc();
        let e4 = node(
            &mut s,
            "n1",
            None,
            START_FEN,
            "e2e4",
            100,
            Some("King's Pawn"),
        );
        node(&mut s, "n2", None, START_FEN, "d2d4", 50, None);
        node(
            &mut s,
            "n3",
            Some("n1"),
            &e4,
            "c7c5",
            30,
            Some("Sicilian Defense"),
        );
        node(&mut s, "n4", Some("n1"), &e4, "e7e5", 60, None);
        s
    }

    #[test]
    fn empty_tree_is_unavailable() {
        let s = svc();
        let r = s.explore_position(START_FEN, "White").expect("explore");
        assert!(!r.tree_available);
        assert!(r.moves.is_empty());
        assert!(s.explore_position("garbage", "White").is_err());
        assert!(s.explore_position(START_FEN, "purple").is_err());
    }

    #[test]
    fn start_position_returns_roots() {
        let r = seeded()
            .explore_position(START_FEN, "White")
            .expect("explore");
        assert!(r.tree_available);
        let ucis: Vec<&str> = r.moves.iter().map(|m| m.uci.as_str()).collect();
        assert_eq!(ucis, ["e2e4", "d2d4"]);
        assert_eq!(r.moves[0].san, "e4");
        assert_eq!(r.moves[0].master_games, 100);
        assert_eq!(r.moves[0].opening_name.as_deref(), Some("King's Pawn"));
        let m = &r.moves[0];
        assert!((m.white_pct + m.draw_pct + m.black_pct - 100.0).abs() < 0.01);
        assert!(!m.in_repertoire);
    }

    #[test]
    fn deeper_fen_returns_children_with_normalized_match() {
        let s = seeded();
        // Different clocks than the stored FEN must still match.
        let r = s
            .explore_position(
                "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 5 9",
                "Black",
            )
            .expect("explore");
        let ucis: Vec<&str> = r.moves.iter().map(|m| m.uci.as_str()).collect();
        assert_eq!(ucis, ["e7e5", "c7c5"]);
        assert_eq!(r.opening_name.as_deref(), Some("King's Pawn"));
        assert_eq!(r.moves[1].san, "c5");
        assert_eq!(r.moves[1].eco.as_deref(), Some("B20"));
        assert_eq!(r.side, "Black");
    }

    #[test]
    fn merges_repertoire_moves() {
        let mut s = seeded();
        // e4 (in tree) and "g1f3" (repertoire only, not in the tree) from the start position.
        let e4 = s
            .adopt_explorer_move(&[], "e2e4", "White", None)
            .expect("e4");
        s.adopt_explorer_move(&[], "g1f3", "White", None)
            .expect("nf3");
        let r = s.explore_position(START_FEN, "White").expect("explore");
        let ucis: Vec<&str> = r.moves.iter().map(|m| m.uci.as_str()).collect();
        assert_eq!(ucis, ["e2e4", "d2d4", "g1f3"]);
        assert!(r.moves[0].in_repertoire);
        assert_eq!(r.moves[0].repertoire_move_id, Some(e4.move_id));
        assert!(!r.moves[1].in_repertoire);
        assert!(r.moves[2].in_repertoire);
        assert_eq!(r.moves[2].master_games, 0);
        assert_eq!(r.moves[2].san, "Nf3");
        // Other side's repertoire is separate.
        let b = s.explore_position(START_FEN, "Black").expect("explore");
        assert!(b.moves.iter().all(|m| !m.in_repertoire));
    }

    #[test]
    fn adopt_rejects_illegal_moves_and_writes_nothing() {
        let mut s = svc();
        assert!(s.adopt_explorer_move(&[], "e2e5", "White", None).is_err());
        let path = vec!["e2e4".to_string(), "e2e4".to_string()];
        assert!(s.adopt_explorer_move(&path, "e7e5", "White", None).is_err());
        assert!(s.adopt_explorer_move(&[], "e2e4", "nobody", None).is_err());
        assert_eq!(s.db.repertoire_move_count().expect("count"), 0);
    }

    #[test]
    fn adopt_creates_edges_and_is_idempotent() {
        let mut s = svc();
        let path = vec!["e2e4".to_string(), "e7e5".to_string()];
        let r = s
            .adopt_explorer_move(&path, "g1f3", "White", None)
            .expect("adopt");
        assert_eq!(r.new_edges, 3);
        assert_eq!(r.san, "Nf3");
        assert!(r.course_line_id.is_none());
        assert!(r.child_fen.contains(" b KQkq"));
        let again = s
            .adopt_explorer_move(&path, "g1f3", "White", None)
            .expect("adopt");
        assert_eq!(again.new_edges, 0);
        assert_eq!(again.move_id, r.move_id);
    }

    #[test]
    fn adopt_castling_alias_is_stored_canonically() {
        let mut s = svc();
        let path: Vec<String> = ["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6"]
            .iter()
            .map(|m| m.to_string())
            .collect();
        let king_takes_rook = s
            .adopt_explorer_move(&path, "e1h1", "White", None)
            .expect("adopt e1h1");
        let canonical = s
            .adopt_explorer_move(&path, "e1g1", "White", None)
            .expect("adopt e1g1");
        assert_eq!(
            canonical.new_edges, 0,
            "alias must not create a duplicate edge"
        );
        assert_eq!(canonical.move_id, king_takes_rook.move_id);
        assert_eq!(king_takes_rook.san, "O-O");
    }

    #[test]
    fn adopt_with_chapter_creates_named_course_line() {
        let mut s = svc();
        let course = s
            .create_course("Open Games", "White", "", "")
            .expect("course");
        let chapter = format!("{}-main", course.id);
        let path = vec!["e2e4".to_string(), "e7e5".to_string()];
        let r = s
            .adopt_explorer_move(&path, "g1f3", "White", Some(&chapter))
            .expect("adopt");
        let id = r.course_line_id.expect("line id");
        let line = s.db.get_course_line(&id).expect("q").expect("line");
        assert_eq!(line.title, "1. e4 e5 2. Nf3");
        assert_eq!(s.db.get_course_line_moves(&id).expect("m").len(), 3);
        assert_eq!(r.new_edges, 3);
        // Unknown chapter is an error.
        assert!(s
            .adopt_explorer_move(&path, "g1f3", "White", Some("missing"))
            .is_err());
    }

    #[test]
    fn adopt_names_line_after_known_opening() {
        let mut s = seeded();
        let course = s
            .create_course("Sicilian", "Black", "", "")
            .expect("course");
        let chapter = format!("{}-main", course.id);
        let r = s
            .adopt_explorer_move(&["e2e4".to_string()], "c7c5", "Black", Some(&chapter))
            .expect("adopt");
        let line =
            s.db.get_course_line(&r.course_line_id.expect("id"))
                .expect("q")
                .expect("line");
        assert_eq!(line.title, "Sicilian Defense");
    }
}
