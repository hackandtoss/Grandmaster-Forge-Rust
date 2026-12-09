//! Deterministic tactical scrutinizer built strictly on `shakmaty`.
//!
//! Stockfish decides whether a move was a mistake; this module labels *why* it
//! was likely bad using chess geometry and short deterministic templates. No
//! LLMs and no custom board representation.

use shakmaty::attacks::{between, bishop_attacks, queen_attacks, rook_attacks};
use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::Uci;
use shakmaty::{
    Bitboard, Board, CastlingMode, Chess, Color, File, Move, Position, Rank, Role, Square,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TacticalDiagnosis {
    pub primary_motif: &'static str,
    pub secondary_motifs: Vec<&'static str>,
    pub note: String,
}

fn role_value(role: Role) -> i32 {
    match role {
        Role::Pawn => 1,
        Role::Knight => 3,
        Role::Bishop => 3,
        Role::Rook => 5,
        Role::Queen => 9,
        Role::King => 100,
    }
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Pawn => "pawn",
        Role::Knight => "knight",
        Role::Bishop => "bishop",
        Role::Rook => "rook",
        Role::Queen => "queen",
        Role::King => "king",
    }
}

fn is_slider(role: Role) -> bool {
    matches!(role, Role::Bishop | Role::Rook | Role::Queen)
}

fn slider_rays(role: Role, sq: Square, occupied: Bitboard) -> Bitboard {
    match role {
        Role::Bishop => bishop_attacks(sq, occupied),
        Role::Rook => rook_attacks(sq, occupied),
        Role::Queen => queen_attacks(sq, occupied),
        _ => Bitboard::EMPTY,
    }
}

/// Destination square(s) occupied by the moved piece(s) after `m` is played.
/// Unlike `Move::to()` (which returns the rook's origin square on `Move::Castle`
/// in shakmaty 0.26), this always returns actual post-move piece squares.
fn dest_squares(m: &Move, mover: Color) -> Vec<Square> {
    match *m {
        Move::Castle { king, rook } => {
            let rank = match mover {
                Color::White => Rank::First,
                Color::Black => Rank::Eighth,
            };
            let (k_file, r_file) = if rook.file() > king.file() {
                (File::G, File::F)
            } else {
                (File::C, File::D)
            };
            vec![
                Square::from_coords(r_file, rank),
                Square::from_coords(k_file, rank),
            ]
        }
        _ => vec![m.to()],
    }
}

/// Static Exchange Evaluation (SEE) approximation on `sq` owned by `owner`.
/// Returns `true` if the opponent can win net material by capturing on `sq`.
fn is_piece_hanging(board: &Board, sq: Square, owner: Color) -> bool {
    let Some(role) = board.role_at(sq) else {
        return false;
    };
    if role == Role::King {
        return false;
    }
    let opp = !owner;
    let occ = board.occupied();
    let self_sq = Bitboard::from_square(sq);

    let mut attacker_vals: Vec<i32> = (board.attacks_to(sq, opp, occ) & !self_sq)
        .into_iter()
        .filter_map(|a| board.role_at(a).map(role_value))
        .collect();
    if attacker_vals.is_empty() {
        return false;
    }
    let mut defender_vals: Vec<i32> = (board.attacks_to(sq, owner, occ) & !self_sq)
        .into_iter()
        .filter_map(|d| board.role_at(d).map(role_value))
        .collect();
    if defender_vals.is_empty() {
        return true;
    }

    attacker_vals.sort_unstable();
    defender_vals.sort_unstable();

    // Greedy swap sequence (standard static exchange negamax).
    let mut gains: Vec<i32> = Vec::with_capacity(attacker_vals.len() + defender_vals.len() + 1);
    gains.push(role_value(role));
    let mut on_square = attacker_vals[0];
    let mut a_idx = 1usize;
    let mut d_idx = 0usize;
    let mut defender_turn = true;

    loop {
        if defender_turn {
            let Some(&def_val) = defender_vals.get(d_idx) else {
                break;
            };
            d_idx += 1;
            let prev = *gains.last().unwrap_or(&0);
            gains.push(on_square - prev);
            on_square = def_val;
        } else {
            let Some(&att_val) = attacker_vals.get(a_idx) else {
                break;
            };
            a_idx += 1;
            let prev = *gains.last().unwrap_or(&0);
            gains.push(on_square - prev);
            on_square = att_val;
        }
        defender_turn = !defender_turn;
    }

    for i in (1..gains.len()).rev() {
        let next = gains.get(i).copied().unwrap_or(0);
        if let Some(prev) = gains.get_mut(i - 1) {
            *prev = -((-next).max(*prev));
        }
    }

    gains.first().copied().unwrap_or(0) > 0
}

fn find_hanging_pieces(board: &Board, owner: Color) -> Vec<(Square, Role)> {
    let mut out = Vec::new();
    for sq in board.by_color(owner) {
        if let Some(role) = board.role_at(sq) {
            if role != Role::King && is_piece_hanging(board, sq, owner) {
                out.push((sq, role));
            }
        }
    }
    out.sort_by_key(|(_, role)| std::cmp::Reverse(role_value(*role)));
    out
}

fn back_rank_for(color: Color) -> Rank {
    match color {
        Color::White => Rank::First,
        Color::Black => Rank::Eighth,
    }
}

fn has_immediate_back_rank_mate(pos: &Chess, attacker: Color) -> Option<String> {
    let defender = !attacker;
    let rank = back_rank_for(defender);
    let def_king = pos.board().king_of(defender)?;
    if def_king.rank() != rank {
        return None;
    }
    for m in pos.legal_moves() {
        let lands_heavy_on_back_rank = dest_squares(&m, attacker)
            .into_iter()
            .any(|sq| sq.rank() == rank && matches!(m.role(), Role::Rook | Role::Queen));
        if !lands_heavy_on_back_rank && !matches!(m, Move::Castle { .. }) {
            continue;
        }
        if let Ok(next) = pos.clone().play(&m) {
            if next.is_checkmate() {
                let heavy_on_rank = dest_squares(&m, attacker).into_iter().any(|sq| {
                    sq.rank() == rank
                        && matches!(next.board().role_at(sq), Some(Role::Rook | Role::Queen))
                });
                if heavy_on_rank {
                    return Some(SanPlus::from_move(pos.clone(), &m).to_string());
                }
            }
        }
    }
    None
}

fn has_forced_back_rank_mate(pos: &Chess, attacker: Color) -> Option<String> {
    if let Some(mate_san) = has_immediate_back_rank_mate(pos, attacker) {
        return Some(mate_san);
    }
    let defender = !attacker;
    let rank = back_rank_for(defender);
    let def_king = pos.board().king_of(defender)?;
    if def_king.rank() != rank {
        return None;
    }
    for m in pos.legal_moves() {
        let heavy_move =
            matches!(m.role(), Role::Rook | Role::Queen) || matches!(m, Move::Castle { .. });
        if !heavy_move {
            continue;
        }
        let Ok(after_check) = pos.clone().play(&m) else {
            continue;
        };
        if !after_check.is_check() {
            continue;
        }
        let check_sq = dest_squares(&m, attacker).into_iter().find(|&sq| {
            sq.rank() == rank
                && matches!(
                    after_check.board().role_at(sq),
                    Some(Role::Rook | Role::Queen)
                )
        });
        if check_sq.is_none() {
            continue;
        }
        let replies = after_check.legal_moves();
        if !replies.is_empty()
            && replies.into_iter().all(|reply| {
                if reply.role() == Role::King && reply.to().rank() != rank {
                    return false;
                }
                after_check
                    .clone()
                    .play(&reply)
                    .ok()
                    .and_then(|after_reply| has_immediate_back_rank_mate(&after_reply, attacker))
                    .is_some()
            })
        {
            return Some(SanPlus::from_move(pos.clone(), &m).to_string());
        }
    }
    None
}

fn detect_back_rank(
    after_played: &Chess,
    after_best: &Chess,
    best_move: &Move,
    best_san: &str,
    mover: Color,
) -> Option<String> {
    let opp = !mover;
    // Defensive back-rank blunder: the played move allowed a forced back-rank checkmate
    // (immediate or via forced interposition) that the best move prevented.
    if let Some(opp_mate_san) = has_forced_back_rank_mate(after_played, opp) {
        if has_forced_back_rank_mate(after_best, opp).is_none() {
            return Some(format!(
                "Your move allowed a back-rank checkmate starting with {opp_mate_san}; {best_san} defended the back rank."
            ));
        }
    }

    // Offensive back-rank tactic: `best_move` checks a trapped opponent king on its back rank.
    let back_rank = back_rank_for(opp);
    let board = after_best.board();
    let opp_king = board.king_of(opp)?;
    if opp_king.rank() != back_rank || !after_best.is_check() {
        return None;
    }
    let check_sq = dest_squares(best_move, mover).into_iter().find(|&sq| {
        sq.rank() == back_rank && matches!(board.role_at(sq), Some(Role::Rook | Role::Queen))
    })?;

    if after_best.is_checkmate() {
        return Some(format!(
            "Missed back-rank checkmate with {best_san} against the trapped king on {opp_king}."
        ));
    }

    // Non-mate check: only count as a back-rank tactic if the opponent has NO legal escape
    // off the back rank AND every legal reply still walks into immediate back-rank checkmate
    // (for example forced interpositions like ...Rf8 Rxf8#).
    let legal = after_best.legal_moves();
    if legal.is_empty() {
        return None;
    }
    let all_replies_mated_on_back_rank = legal.into_iter().all(|reply| {
        if reply.role() == Role::King && reply.to().rank() != back_rank {
            return false;
        }
        // If the opponent can safely capture the checking piece and survive, it's not a back-rank mate threat.
        if reply.to() == check_sq {
            return after_best
                .clone()
                .play(&reply)
                .ok()
                .and_then(|after_reply| has_immediate_back_rank_mate(&after_reply, mover))
                .is_some();
        }
        after_best
            .clone()
            .play(&reply)
            .ok()
            .and_then(|after_reply| has_immediate_back_rank_mate(&after_reply, mover))
            .is_some()
    });
    if all_replies_mated_on_back_rank {
        return Some(format!(
            "Missed back-rank tactic with {best_san} against the trapped king on {opp_king}."
        ));
    }
    None
}

fn detect_fork(
    after_best: &Chess,
    best_move: &Move,
    best_san: &str,
    mover: Color,
) -> Option<String> {
    let opp = !mover;
    let board = after_best.board();
    for to in dest_squares(best_move, mover) {
        let Some(forker_role) = board.role_at(to) else {
            continue;
        };
        if forker_role == Role::King {
            continue;
        }
        // A piece that can simply be won immediately is not executing a clean fork.
        if is_piece_hanging(board, to, mover) {
            continue;
        }
        let forker_val = role_value(forker_role);
        let attacks = board.attacks_from(to);

        let mut targets: Vec<(Square, Role)> = Vec::new();
        for sq in attacks & board.by_color(opp) {
            let Some(role) = board.role_at(sq) else {
                continue;
            };
            let val = role_value(role);
            let target_undefended = board.attacks_to(sq, opp, board.occupied()).is_empty();
            // Valuable target: king, strictly higher-value piece than the forker,
            // or a minor/major piece that is genuinely undefended.
            if role == Role::King || val > forker_val || (val >= 3 && target_undefended) {
                targets.push((sq, role));
            }
        }
        if targets.len() < 2 {
            continue;
        }
        targets.sort_by_key(|(_, r)| std::cmp::Reverse(role_value(*r)));
        if let (Some(&(sq1, r1)), Some(&(sq2, r2))) = (targets.first(), targets.get(1)) {
            return Some(format!(
                "Missed fork with {best_san} attacking the {} on {sq1} and {} on {sq2}.",
                role_name(r1),
                role_name(r2)
            ));
        }
    }
    None
}

/// Detect whether a sliding move `best_move` creates a pin or a skewer along one of its rays.
/// Returns `(Option<pin_note>, Option<skewer_note>)`.
fn detect_pin_and_skewer(
    after_best: &Chess,
    best_move: &Move,
    best_san: &str,
    mover: Color,
) -> (Option<String>, Option<String>) {
    let opp = !mover;
    let board = after_best.board();
    let occ = board.occupied();
    let mut pin_note = None;
    let mut skewer_note = None;

    for to in dest_squares(best_move, mover) {
        let Some(slider_role) = board.role_at(to) else {
            continue;
        };
        if !is_slider(slider_role) || is_piece_hanging(board, to, mover) {
            continue;
        }
        let slider_val = role_value(slider_role);
        let first_hits = slider_rays(slider_role, to, occ) & board.by_color(opp);

        for front in first_hits {
            let Some(front_role) = board.role_at(front) else {
                continue;
            };
            // Remove the front piece from occupancy to see what lies directly behind it on the same ray.
            let occ_without_front = occ.without(front);
            let xray = slider_rays(slider_role, to, occ_without_front)
                & !slider_rays(slider_role, to, occ)
                & board.by_color(opp);
            for behind in xray {
                if !between(to, behind).contains(front) {
                    continue;
                }
                let Some(behind_role) = board.role_at(behind) else {
                    continue;
                };
                let front_val = role_value(front_role);
                let behind_val = role_value(behind_role);

                // Pin: a minor/major piece (not a pawn) pinned in front of a more valuable target (R/Q/K).
                if front_role != Role::King
                    && front_val >= 3
                    && behind_val >= 5
                    && behind_val > front_val
                    && pin_note.is_none()
                {
                    pin_note = Some(format!(
                        "Missed pin with {best_san}: the {} on {front} is pinned to the {} on {behind}.",
                        role_name(front_role),
                        role_name(behind_role)
                    ));
                }

                // Skewer: attacks a high-value piece (K/Q/R) that MUST move (check, cheaper slider,
                // or hanging front) exposing a valuable target behind that can be won.
                let front_forced = front_role == Role::King
                    || slider_val < front_val
                    || is_piece_hanging(board, front, opp);
                let behind_winnable = behind_val > slider_val
                    || board.attacks_to(behind, opp, occ_without_front).is_empty();
                if front_val >= 5
                    && behind_val >= 3
                    && front_val > behind_val
                    && front_forced
                    && behind_winnable
                    && skewer_note.is_none()
                {
                    skewer_note = Some(format!(
                        "Missed skewer with {best_san} through the {} on {front} to the {} on {behind}.",
                        role_name(front_role),
                        role_name(behind_role)
                    ));
                }
            }
        }
    }

    (pin_note, skewer_note)
}

fn detect_overloaded_defender(
    before: &Chess,
    after_played: &Chess,
    after_best: &Chess,
    played_move: &Move,
    mover: Color,
) -> Option<String> {
    if after_played.is_checkmate() {
        return None;
    }
    let from = played_move.from()?;
    let moved_role = before.board().role_at(from)?;
    let before_board = before.board();
    let after_board = after_played.board();
    let best_board = after_best.board();
    let moved_dests = dest_squares(played_move, mover);

    // Did moving this piece abandon a valuable friendly piece that was safe before,
    // stays safe after the best move, and is now hanging?
    let defended_before = before_board.attacks_from(from) & before_board.by_color(mover);
    for ally_sq in defended_before {
        if ally_sq == from || moved_dests.contains(&ally_sq) {
            continue;
        }
        let Some(ally_role) = after_board.role_at(ally_sq) else {
            continue;
        };
        if role_value(ally_role) >= 3
            && !is_piece_hanging(before_board, ally_sq, mover)
            && is_piece_hanging(after_board, ally_sq, mover)
            && !is_piece_hanging(best_board, ally_sq, mover)
        {
            return Some(format!(
                "Moving the {} from {from} abandoned defense of the {} on {ally_sq}.",
                role_name(moved_role),
                role_name(ally_role)
            ));
        }
    }
    None
}

fn detect_hanging_piece(
    before: &Chess,
    after_played: &Chess,
    after_best: &Chess,
    played_move: &Move,
    best_move: &Move,
    best_san: &str,
    mover: Color,
) -> Option<String> {
    if after_played.is_checkmate() {
        return None;
    }
    let opp = !mover;
    let moved_dests = dest_squares(played_move, mover);

    // Case 1: The played move placed a piece en prise or left a friendly piece hanging
    // that would have been safe after the engine's best move.
    let hanging_after_played = find_hanging_pieces(after_played.board(), mover);
    let hanging_after_best: Vec<Square> = find_hanging_pieces(after_best.board(), mover)
        .into_iter()
        .map(|(sq, _)| sq)
        .collect();

    if let Some((sq, role)) = hanging_after_played
        .iter()
        .find(|(sq, _)| !hanging_after_best.contains(sq))
    {
        if moved_dests.contains(sq) {
            return Some(format!(
                "Your move placed the {} on {sq} en prise.",
                role_name(*role)
            ));
        }
        return Some(format!(
            "Your move left the {} on {sq} undefended.",
            role_name(*role)
        ));
    }

    // Case 2: The engine best move captured a hanging/loose opponent piece (minor/major)
    // that the played move missed. (Pawns are excluded so forks like Nxc7+ aren't masked.)
    if best_move.is_capture() && !played_move.is_capture() {
        let target_sq = best_move.to();
        if let Some(captured_role) = before.board().role_at(target_sq) {
            if role_value(captured_role) >= 3 && is_piece_hanging(before.board(), target_sq, opp) {
                return Some(format!(
                    "Missed capturing the hanging {} on {target_sq} with {best_san}.",
                    role_name(captured_role)
                ));
            }
        }
    }

    None
}

fn detect_missed_forcing_move(
    after_best: &Chess,
    after_played: &Chess,
    played_move: &Move,
    best_move: &Move,
    best_san: &str,
) -> Option<String> {
    let played_is_quiet =
        !played_move.is_capture() && !after_played.is_check() && !played_move.is_promotion();
    if !played_is_quiet {
        return None;
    }
    if after_best.is_checkmate() {
        return Some(format!("Missed checkmate with {best_san}."));
    }
    if best_move.is_promotion() {
        return Some(format!("Missed forcing promotion {best_san}."));
    }
    if after_best.is_check() {
        return Some(format!("Missed forcing check {best_san}."));
    }
    if best_move.is_capture() {
        return Some(format!("Missed forcing capture {best_san}."));
    }
    None
}

/// Scrutinize a confirmed user mistake (`fen_before`, `played_uci`, `best_uci`)
/// and return a primary motif, optional secondary motifs, and a deterministic note.
pub fn scrutinize_mistake(
    fen_before: &str,
    played_uci: &str,
    best_uci: &str,
) -> Option<TacticalDiagnosis> {
    if played_uci == best_uci || best_uci.is_empty() {
        return None;
    }
    let parsed_fen: Fen = fen_before.parse().ok()?;
    let before: Chess = parsed_fen.into_position(CastlingMode::Standard).ok()?;
    let mover = before.turn();

    let played_move = played_uci.parse::<Uci>().ok()?.to_move(&before).ok()?;
    let best_move = best_uci.parse::<Uci>().ok()?.to_move(&before).ok()?;
    let best_san = SanPlus::from_move(before.clone(), &best_move).to_string();

    let after_played = before.clone().play(&played_move).ok()?;
    let after_best = before.clone().play(&best_move).ok()?;

    let mut matches: Vec<(&'static str, String)> = Vec::new();

    if let Some(note) = detect_back_rank(&after_played, &after_best, &best_move, &best_san, mover) {
        matches.push(("back_rank_weakness", note));
    }
    if let Some(note) =
        detect_overloaded_defender(&before, &after_played, &after_best, &played_move, mover)
    {
        matches.push(("overloaded_defender", note));
    }
    if let Some(note) = detect_hanging_piece(
        &before,
        &after_played,
        &after_best,
        &played_move,
        &best_move,
        &best_san,
        mover,
    ) {
        matches.push(("hanging_piece", note));
    }
    if let Some(note) = detect_fork(&after_best, &best_move, &best_san, mover) {
        matches.push(("fork", note));
    }
    let (pin_note, skewer_note) = detect_pin_and_skewer(&after_best, &best_move, &best_san, mover);
    if let Some(note) = skewer_note {
        matches.push(("skewer", note));
    }
    if let Some(note) = pin_note {
        matches.push(("pin", note));
    }
    if let Some(note) = detect_missed_forcing_move(
        &after_best,
        &after_played,
        &played_move,
        &best_move,
        &best_san,
    ) {
        matches.push(("missed_forcing_move", note));
    }

    if let Some((primary_motif, note)) = matches.first().cloned() {
        let secondary_motifs = matches.iter().skip(1).map(|(m, _)| *m).collect();
        Some(TacticalDiagnosis {
            primary_motif,
            secondary_motifs,
            note,
        })
    } else {
        Some(TacticalDiagnosis {
            primary_motif: "unclear",
            secondary_motifs: Vec::new(),
            note: format!("Engine preferred {best_san} here."),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_back_rank_weakness() {
        // White has Rd8# back rank mate, plays h3 instead.
        let fen = "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1";
        let d = scrutinize_mistake(fen, "h2h3", "d1d8").unwrap();
        assert_eq!(d.primary_motif, "back_rank_weakness");
        assert!(d.note.contains("Rd8#"));
    }

    #[test]
    fn detects_defensive_back_rank_blunder() {
        // White rook on e1 guards back rank against Black rook on a8; playing Re2 allows Ra1+ Re1 Rxe1#.
        let fen = "r5k1/5ppp/8/8/8/8/5PPP/4R1K1 w - - 0 1";
        let d = scrutinize_mistake(fen, "e1e2", "g1f1").unwrap();
        assert_eq!(d.primary_motif, "back_rank_weakness");
        assert!(d.note.contains("Ra1+"));
    }

    #[test]
    fn back_rank_rejects_safely_capturable_rook_check() {
        // Black rook on a8 covers d8; Rd8+ is simply met by Rxd8!
        let fen = "r5k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1";
        let d = scrutinize_mistake(fen, "h2h3", "d1d8").unwrap();
        assert_ne!(d.primary_motif, "back_rank_weakness");
    }

    #[test]
    fn detects_fork() {
        // White knight on b5 can fork Black king on e8 and rook on a8 via Nc7+; plays a3 instead.
        let fen = "r3k3/ppp2ppp/8/1N6/8/8/PPP2PPP/4K3 w q - 0 1";
        let d = scrutinize_mistake(fen, "a2a3", "b5c7").unwrap();
        assert_eq!(d.primary_motif, "fork");
        assert!(d.note.contains("Nxc7+"));
    }

    #[test]
    fn fork_and_skewer_reject_queen_eyeing_defended_pieces() {
        // White queen on d2 moves to d4 eyeing defended Black rooks on a4 (defended by b5 pawn)
        // and d7 (defended by c8 bishop, with bishop on d8 behind) -> neither fork nor skewer.
        let fen = "2bk4/3r4/8/1p6/r7/8/3Q4/4K3 w - - 0 1";
        let d = scrutinize_mistake(fen, "e1d1", "d2d4").unwrap();
        assert_ne!(d.primary_motif, "fork");
        assert_ne!(d.primary_motif, "skewer");
    }

    #[test]
    fn detects_skewer() {
        // Black king on e5, Black rook on e8, White rook on a1 -> Re1+ skewers king to rook.
        let fen = "4r3/8/8/4k3/8/8/8/R5K1 w - - 0 1";
        let d = scrutinize_mistake(fen, "g1f2", "a1e1").unwrap();
        assert_eq!(d.primary_motif, "skewer");
        assert!(d.note.contains("Re1+"));
    }

    #[test]
    fn detects_pin() {
        // Black king on e8, Black rook on e6, White rook on a1, White king on f1 defending e1 -> Re1 pins rook to king.
        let fen = "4k3/8/4r3/8/8/8/8/R4K2 w - - 0 1";
        let d = scrutinize_mistake(fen, "f1f2", "a1e1").unwrap();
        assert_eq!(d.primary_motif, "pin");
        assert!(d.note.contains("Re1"));
    }

    #[test]
    fn pin_rejects_pawn_in_front_of_king() {
        // White rook moves to e1 eyeing a pawn on e7 in front of king on e8 -> not a tactical pin.
        let fen = "4k3/4p3/8/8/8/8/8/R5K1 w - - 0 1";
        let d = scrutinize_mistake(fen, "g1f2", "a1e1").unwrap();
        assert_ne!(d.primary_motif, "pin");
    }

    #[test]
    fn detects_hanging_piece() {
        // White puts knight on e5 where d6 pawn attacks it undefended, vs Kd2.
        let fen = "4k3/ppp2ppp/3p4/8/8/5N2/PPP2PPP/4K3 w - - 0 1";
        let d = scrutinize_mistake(fen, "f3e5", "e1d2").unwrap();
        assert_eq!(d.primary_motif, "hanging_piece");
        assert!(d.note.contains("e5"));
    }

    #[test]
    fn detects_overloaded_defender() {
        // White rook on d1 defends knight on d4 (attacked by Black rook on a4); moving Rd1-e1 abandons d4.
        let fen = "4k3/8/8/8/r2N4/8/8/3R2K1 w - - 0 1";
        let d = scrutinize_mistake(fen, "d1e1", "d4b5").unwrap();
        assert_eq!(d.primary_motif, "overloaded_defender");
        assert!(d.note.contains("d4"));
    }

    #[test]
    fn detects_missed_forcing_move() {
        // White plays a quiet move instead of a forcing check that isn't back-rank/fork/pin/skewer/hanging.
        let fen = "8/5k2/8/8/8/8/2Q5/4K3 w - - 0 1";
        let d = scrutinize_mistake(fen, "e1d1", "c2c7").unwrap();
        assert_eq!(d.primary_motif, "missed_forcing_move");
        assert!(d.note.contains("Qc7+"));
    }

    #[test]
    fn detects_castling_pin_using_actual_rook_dest() {
        // White can castle queenside (e1c1 -> rook lands on d1, pinning Black knight on d5 to king on d8).
        let fen = "3k4/8/8/3n4/8/8/8/R3K3 w Q - 0 1";
        let d = scrutinize_mistake(fen, "e1f2", "e1c1").unwrap();
        assert_eq!(d.primary_motif, "pin");
        assert!(d.note.contains("O-O-O"));
    }

    #[test]
    fn quiet_positional_difference_falls_back_to_unclear() {
        // Opening quiet moves: 1. a3 vs 1. e4 — neither is tactical.
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let d = scrutinize_mistake(fen, "a2a3", "e2e4").unwrap();
        assert_eq!(d.primary_motif, "unclear");
    }
}
