//! Automatic draws by threefold repetition and the 50-move rule.
//!
//! shakmaty's `outcome()` only covers mate, stalemate and insufficient material, so game
//! controllers use this module on top of it. Like chess.com, the draw is applied
//! automatically, with no claim step.

use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Position};

use crate::tree::position_key;

/// Why a game was drawn by rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawRule {
    ThreefoldRepetition,
    FiftyMoveRule,
}

impl DrawRule {
    /// Plain-English text shown to the user.
    pub fn text(self) -> &'static str {
        match self {
            DrawRule::ThreefoldRepetition => "Draw by threefold repetition",
            DrawRule::FiftyMoveRule => "Draw by the 50-move rule",
        }
    }
}

/// Check the last position of `history` (oldest first, start position included) for a
/// rule-based draw. A position that is already over for another reason (checkmate,
/// stalemate, insufficient material) never reports a rule draw, so the caller can
/// report the real reason.
///
/// Positions are compared by placement, side to move, castling rights and the legal
/// en-passant square only (the same key the opening tree uses).
pub fn draw_by_rule(history: &[Chess]) -> Option<DrawRule> {
    let current = history.last()?;
    if current.is_game_over() {
        return None;
    }
    // Only positions since the last capture or pawn move can repeat.
    let reversible = current.halfmoves() as usize;
    let key = position_key(current);
    let start = history.len().saturating_sub(reversible + 1);
    let occurrences = history[start..]
        .iter()
        .filter(|p| position_key(p) == key)
        .count();
    if occurrences >= 3 {
        return Some(DrawRule::ThreefoldRepetition);
    }
    if reversible >= 100 {
        return Some(DrawRule::FiftyMoveRule);
    }
    None
}

/// Replay UCI moves from `start`, returning every position including `start`.
/// Stops quietly at the first move that does not parse or is illegal.
pub fn positions_from_uci(start: &Chess, moves: &[String]) -> Vec<Chess> {
    let mut out = Vec::with_capacity(moves.len() + 1);
    let mut pos = start.clone();
    out.push(pos.clone());
    for uci in moves {
        let Some(mv) = uci.parse::<Uci>().ok().and_then(|u| u.to_move(&pos).ok()) else {
            break;
        };
        pos.play_unchecked(&mv);
        out.push(pos.clone());
    }
    out
}

/// Parse a FEN into a standard-chess position (helper for callers with a custom start).
pub fn position_from_fen(fen: &str) -> Option<Chess> {
    let parsed: shakmaty::fen::Fen = fen.parse().ok()?;
    parsed.into_position(CastlingMode::Standard).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(s: &str) -> String {
        s.to_string()
    }

    fn shuffle(n: usize) -> Vec<String> {
        let cycle = ["g1f3", "g8f6", "f3g1", "f6g8"];
        (0..n * 4).map(|i| mv(cycle[i % 4])).collect()
    }

    #[test]
    fn stalemate_on_the_hundredth_halfmove_is_not_a_fifty_move_draw() {
        let start = position_from_fen("7k/5K2/8/6Q1/8/8/8/8 w - - 99 1").unwrap();
        let h = positions_from_uci(&start, &[mv("g5g6")]);
        assert!(h.last().unwrap().is_stalemate());
        assert_eq!(draw_by_rule(&h), None);
    }

    #[test]
    fn threefold_on_third_occurrence_only() {
        let start = Chess::default();
        // After one full cycle the start position has occurred twice.
        let h = positions_from_uci(&start, &shuffle(1));
        assert_eq!(draw_by_rule(&h), None);
        let h = positions_from_uci(&start, &shuffle(2));
        assert_eq!(draw_by_rule(&h), Some(DrawRule::ThreefoldRepetition));
        // One ply earlier (still second occurrence of the knight-out position) is not a draw.
        let mut moves = shuffle(2);
        moves.pop();
        let h = positions_from_uci(&start, &moves);
        assert_eq!(draw_by_rule(&h), None);
    }

    #[test]
    fn castling_rights_distinguish_positions() {
        // White rook shuffles h1-g1-h1 loses kingside castling the first time round.
        let start = position_from_fen("4k3/8/8/8/8/8/8/4K2R w K - 0 1").unwrap();
        let moves: Vec<String> = [
            "h1g1", "e8d8", "g1h1", "d8e8", "h1g1", "e8d8", "g1h1", "d8e8",
        ]
        .iter()
        .map(|s| mv(s))
        .collect();
        let h = positions_from_uci(&start, &moves);
        // Start has K rights, later identical-looking positions do not: only 2 real repeats.
        assert_eq!(h.len(), 9);
        assert_eq!(draw_by_rule(&h), None);
        // Without the right in the start FEN it is a plain threefold.
        let start = position_from_fen("4k3/8/8/8/8/8/8/4K2R w - - 0 1").unwrap();
        let h = positions_from_uci(&start, &moves);
        assert_eq!(draw_by_rule(&h), Some(DrawRule::ThreefoldRepetition));
    }

    #[test]
    fn phantom_en_passant_does_not_break_repetition() {
        // 1. e4 sets a phantom ep square (no black pawn can capture); the later repeat
        // of the same placement must still count as the same position.
        let mut moves = vec![mv("e2e4")];
        let cycle = ["g8f6", "g1f3", "f6g8", "f3g1"];
        for _ in 0..2 {
            moves.extend(cycle.iter().map(|s| mv(s)));
        }
        let h = positions_from_uci(&Chess::default(), &moves);
        // Position after 1.e4 (black to move) occurs at plies 1, 5, 9.
        assert_eq!(draw_by_rule(&h), Some(DrawRule::ThreefoldRepetition));
    }

    #[test]
    fn fifty_move_rule_triggers_at_100_halfmoves() {
        let start = position_from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 98 80").unwrap();
        let h = positions_from_uci(&start, &[mv("a1a2")]);
        assert_eq!(draw_by_rule(&h), None);
        let start = position_from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 99 80").unwrap();
        let h = positions_from_uci(&start, &[mv("a1a2")]);
        assert_eq!(draw_by_rule(&h), Some(DrawRule::FiftyMoveRule));
    }

    #[test]
    fn capture_or_pawn_move_resets_the_clock() {
        let start = position_from_fen("4k3/8/8/8/8/8/P7/R3K3 w - - 99 80").unwrap();
        let h = positions_from_uci(&start, &[mv("a2a3")]);
        assert_eq!(draw_by_rule(&h), None);
        let start = position_from_fen("4k3/r7/8/8/8/8/8/R3K3 w - - 99 80").unwrap();
        let h = positions_from_uci(&start, &[mv("a1a7")]);
        assert_eq!(draw_by_rule(&h), None);
    }

    #[test]
    fn mate_on_the_hundredth_halfmove_is_mate() {
        // Back-rank mate with the halfmove clock reaching 100.
        let start = position_from_fen("6k1/5ppp/8/8/8/8/8/R3K3 w - - 99 80").unwrap();
        let h = positions_from_uci(&start, &[mv("a1a8")]);
        assert!(h.last().unwrap().is_checkmate());
        assert_eq!(h.last().unwrap().halfmoves(), 100);
        assert_eq!(draw_by_rule(&h), None);
    }

    #[test]
    fn draw_text_is_plain_english() {
        assert_eq!(
            DrawRule::ThreefoldRepetition.text(),
            "Draw by threefold repetition"
        );
        assert_eq!(DrawRule::FiftyMoveRule.text(), "Draw by the 50-move rule");
    }
}
