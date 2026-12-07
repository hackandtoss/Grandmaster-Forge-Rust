use db_manager::OpeningNode;
use lichess_client::LichessClient;
use std::collections::{HashMap, HashSet, VecDeque};

/// BFS-expand the opening tree from starting position up to `max_depth` half-moves.
/// Only expands moves with >= `min_games` master games.
/// Returns all nodes to insert — does NOT hold a DB lock during HTTP calls.
pub async fn collect_opening_nodes(
    client: &LichessClient,
    max_depth: u32,
    min_games: i64,
) -> Result<Vec<OpeningNode>, String> {
    let start_fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    let mut queue: VecDeque<(String, Option<String>, u32)> = VecDeque::new();
    queue.push_back((start_fen.to_string(), None, 0));

    let mut seen: HashSet<String> = HashSet::new();
    let mut all_nodes: Vec<OpeningNode> = Vec::new();
    let mut nodes_by_fen: HashMap<String, Vec<usize>> = HashMap::new();
    let mut requests = 0u32;

    while let Some((fen, parent_id, depth)) = queue.pop_front() {
        let norm_key = db_manager::normalize_fen(&fen);
        if depth >= max_depth || !seen.insert(norm_key.clone()) {
            continue;
        }

        if requests > 0 {
            // Rate-limit between Lichess explorer requests (no trailing sleep after last request).
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
        }
        requests += 1;

        let resp = match client.explorer_masters(&fen).await {
            Ok(r) => r,
            Err(e) => {
                if depth == 0 {
                    return Err(format!("explorer root fetch failed: {e}"));
                }
                eprintln!("explorer error at depth {depth}: {e}");
                continue;
            }
        };

        // Back-populate exact ECO/opening name onto every node (including transpositions)
        // that leads to this position in O(1) via `nodes_by_fen`.
        if let Some(op) = &resp.opening {
            if let Some(indices) = nodes_by_fen.get(&norm_key) {
                for &idx in indices {
                    if let Some(node) = all_nodes.get_mut(idx) {
                        node.eco = op.eco.clone();
                        node.opening_name = op.name.clone();
                    }
                }
            }
        }

        let inherited_eco = resp.opening.as_ref().and_then(|o| o.eco.clone());
        let inherited_name = resp.opening.as_ref().and_then(|o| o.name.clone());

        for mv in &resp.moves {
            let total = mv.white + mv.draws + mv.black;
            if total < min_games {
                continue;
            }

            let next_fen = match apply_uci_to_fen(&fen, &mv.uci) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("move error {}: {e}", mv.uci);
                    continue;
                }
            };

            let node_id = format!("{}_{}", parent_id.as_deref().unwrap_or("root"), mv.uci);
            let next_norm = db_manager::normalize_fen(&next_fen);
            let node_idx = all_nodes.len();

            all_nodes.push(OpeningNode {
                id: node_id.clone(),
                parent_id: parent_id.clone(),
                move_uci: mv.uci.clone(),
                move_san: mv.san.clone(),
                fen: next_fen.clone(),
                // Inherit parent opening as fallback for leaf nodes (`depth + 1 == max_depth`);
                // non-leaf nodes are overwritten with exact opening metadata when popped.
                eco: inherited_eco.clone(),
                opening_name: inherited_name.clone(),
                master_games: total,
                white_wins: mv.white,
                draws: mv.draws,
                black_wins: mv.black,
            });
            nodes_by_fen.entry(next_norm).or_default().push(node_idx);

            queue.push_back((next_fen, Some(node_id), depth + 1));
        }
    }

    Ok(all_nodes)
}

fn apply_uci_to_fen(fen: &str, uci: &str) -> Result<String, String> {
    use shakmaty::fen::Fen;
    use shakmaty::uci::Uci;
    use shakmaty::{CastlingMode, Chess, EnPassantMode, Position};

    let parsed_fen: Fen = fen.parse().map_err(|e| format!("bad fen: {e}"))?;
    let pos: Chess = parsed_fen
        .into_position(CastlingMode::Standard)
        .map_err(|e| format!("illegal position: {e}"))?;
    let uci_move: Uci = uci.parse().map_err(|e| format!("bad uci: {e}"))?;
    let m = uci_move
        .to_move(&pos)
        .map_err(|e| format!("illegal move: {e}"))?;
    let next_pos = pos.play(&m).map_err(|e| format!("play error: {e}"))?;
    Ok(Fen::from_position(next_pos, EnPassantMode::Legal).to_string())
}

/// Pick which explorer moves to adopt at this node.
/// My turn: the single most-played move. Opponent turn: the top_n most-played.
pub fn select_adoption_moves(
    moves: &[lichess_client::explorer::ExplorerMove],
    is_my_turn: bool,
    top_n: usize,
) -> Vec<String> {
    let mut sorted: Vec<&lichess_client::explorer::ExplorerMove> = moves.iter().collect();
    sorted.sort_by_key(|m| std::cmp::Reverse(m.white + m.draws + m.black));
    let take = if is_my_turn { 1 } else { top_n };
    sorted
        .into_iter()
        .take(take)
        .map(|m| m.uci.clone())
        .collect()
}

/// Walk the masters explorer from start_fen, returning (parent_fen, uci) pairs to adopt.
///
/// A depth-8 walk can issue on the order of a hundred explorer requests, so a
/// transient failure or HTTP 429 partway through is expected rather than
/// exceptional. Rather than discarding everything collected so far, the walk
/// stops early and returns whatever pairs it already gathered alongside the
/// stop reason: `None` if the frontier was fully exhausted, or
/// `Some(error_string)` if a fetch error cut the walk short.
pub async fn adopt_explorer_lines(
    client: &lichess_client::LichessClient,
    start_fen: &str,
    my_side: &str,
    depth: u32,
    top_n: usize,
) -> (Vec<(String, String)>, Option<String>) {
    use shakmaty::{CastlingMode, Position};
    let mut out: Vec<(String, String)> = Vec::new();
    // BFS frontier of (full_fen, remaining_depth) with transposition deduplication.
    let mut frontier: VecDeque<(String, u32)> = VecDeque::new();
    frontier.push_back((start_fen.to_string(), depth));
    let mut visited: HashSet<String> = HashSet::new();
    let mut stop_reason: Option<String> = None;
    let mut requests = 0u32;
    while let Some((fen, remaining)) = frontier.pop_front() {
        if remaining == 0 {
            continue;
        }
        let parsed: shakmaty::fen::Fen = match fen.parse() {
            Ok(f) => f,
            Err(_) => continue,
        };
        let pos: shakmaty::Chess = match parsed.into_position(CastlingMode::Standard) {
            Ok(p) => p,
            Err(_) => continue,
        };
        let norm_key = crate::tree::position_key(&pos);
        if !visited.insert(norm_key) {
            continue;
        }
        if requests > 0 {
            tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
        }
        requests += 1;
        let resp = match client.explorer_masters(&fen).await {
            Ok(r) => r,
            Err(e) => {
                stop_reason = Some(e);
                break;
            }
        };
        if resp.moves.is_empty() {
            continue;
        }
        let is_my_turn = (pos.turn() == shakmaty::Color::White) == (my_side == "White");
        for uci_str in select_adoption_moves(&resp.moves, is_my_turn, top_n) {
            let uci: shakmaty::uci::Uci = match uci_str.parse() {
                Ok(u) => u,
                Err(_) => continue,
            };
            let m = match uci.to_move(&pos) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let next = match pos.clone().play(&m) {
                Ok(p) => p,
                Err(_) => continue,
            };
            let next_fen =
                shakmaty::fen::Fen::from_position(next, shakmaty::EnPassantMode::Legal).to_string();
            out.push((fen.clone(), uci_str));
            frontier.push_back((next_fen, remaining - 1));
        }
    }
    (out, stop_reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adoption_selection_respects_turn() {
        use lichess_client::explorer::ExplorerMove;
        let mk = |uci: &str, games: i64| ExplorerMove {
            uci: uci.into(),
            san: uci.into(),
            white: games,
            draws: 0,
            black: 0,
            average_rating: None,
        };
        let moves = vec![mk("e2e4", 100), mk("d2d4", 300), mk("c2c4", 50)];
        assert_eq!(select_adoption_moves(&moves, true, 3), vec!["d2d4"]);
        assert_eq!(
            select_adoption_moves(&moves, false, 2),
            vec!["d2d4", "e2e4"]
        );
    }
}
