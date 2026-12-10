//! Shared material- and development-based game phase classification.
//!
//! The opening ends once non-pawn material falls to 48 points or less (enough
//! material has been exchanged), or at least six non-pawn pieces have left their
//! home ranks. Endgame begins at 14 non-pawn points or less; this includes bare
//! king-and-pawn endings, rook endings, and queen versus rook. Positions between
//! those thresholds are middlegames. The thresholds are intentionally simple and
//! deterministic; [`phases_for_game`] makes the result monotonic despite promotions.

use shakmaty::fen::Fen;
use shakmaty::{CastlingMode, Chess, Color, Position, Rank, Role};

/// The three shared game phases, ordered from earliest to latest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum GamePhase {
    #[default]
    Opening,
    Middlegame,
    Endgame,
}

/// Classify one legal chess position by its material and piece development.
/// Invalid FENs conservatively return [`GamePhase::Opening`]. Stored game positions
/// are expected to be legal; this fallback keeps malformed external data harmless.
pub fn phase_of(fen: &str) -> GamePhase {
    let Ok(parsed) = fen.parse::<Fen>() else {
        return GamePhase::Opening;
    };
    let Ok(position) = parsed.into_position(CastlingMode::Standard) else {
        return GamePhase::Opening;
    };
    phase_of_position(&position)
}

/// Classify total non-pawn material with the same thresholds used for boards.
/// This is useful for summaries that no longer retain a FEN; the development
/// condition is necessarily unavailable in that case.
pub fn phase_from_material(non_pawn_material: f64) -> GamePhase {
    if non_pawn_material <= 14.0 {
        GamePhase::Endgame
    } else if non_pawn_material <= 48.0 {
        GamePhase::Middlegame
    } else {
        GamePhase::Opening
    }
}

/// Classify a parsed board using the shared thresholds.
pub fn phase_of_position(position: &Chess) -> GamePhase {
    let board = position.board();
    let non_pawn_material = board.by_role(Role::Queen).count() as i32 * 9
        + board.by_role(Role::Rook).count() as i32 * 5
        + board.by_role(Role::Bishop).count() as i32 * 3
        + board.by_role(Role::Knight).count() as i32 * 3;

    if non_pawn_material <= 14 {
        return GamePhase::Endgame;
    }

    let home_rank_pieces = [Color::White, Color::Black]
        .into_iter()
        .map(|color| {
            let home_rank = match color {
                Color::White => Rank::First,
                Color::Black => Rank::Eighth,
            };
            board
                .by_color(color)
                .into_iter()
                .filter(|&square| {
                    square.rank() == home_rank
                        && board
                            .piece_at(square)
                            .is_some_and(|piece| piece.role != Role::Pawn)
                })
                .count()
        })
        .sum::<usize>();

    // 16 kings and pieces start on the home ranks; 10 or fewer means at least six
    // have moved (or been traded) off them. Four developed pieces is still an opening.
    if non_pawn_material <= 48 || home_rank_pieces <= 10 {
        GamePhase::Middlegame
    } else {
        GamePhase::Opening
    }
}

/// Classify a chronological sequence of pre-move FENs, preventing phase regressions.
pub fn phases_for_game(fens: &[&str]) -> Vec<GamePhase> {
    let mut latest = GamePhase::Opening;
    fens.iter()
        .map(|fen| {
            latest = latest.max(phase_of(fen));
            latest
        })
        .collect()
}

/// Monotonic phase for every row of a mixed list of positions from many games.
/// Each row is `(game key, ply, pre-move FEN)` in any order; the result lines up with
/// the input, with each game's rows classified in ply order via [`phases_for_game`].
pub fn phases_for_rows(rows: &[(&str, i64, &str)]) -> Vec<GamePhase> {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by(|&a, &b| (rows[a].0, rows[a].1).cmp(&(rows[b].0, rows[b].1)));
    let mut out = vec![GamePhase::Opening; rows.len()];
    let mut i = 0;
    while i < order.len() {
        let game = rows[order[i]].0;
        let mut j = i;
        while j < order.len() && rows[order[j]].0 == game {
            j += 1;
        }
        let fens: Vec<&str> = order[i..j].iter().map(|&k| rows[k].2).collect();
        for (&k, phase) in order[i..j].iter().zip(phases_for_game(&fens)) {
            out[k] = phase;
        }
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_opening_middlegame_and_common_endings() {
        assert_eq!(
            phase_of("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"),
            GamePhase::Opening
        );
        assert_eq!(
            phase_of("r1bq1rk1/ppp2ppp/2n2n2/2bp4/2B1p3/2NP1N2/PPP2PPP/R1BQ1RK1 w - - 0 8"),
            GamePhase::Middlegame
        );
        assert_eq!(
            phase_of("8/8/8/8/8/4k3/4P3/4K3 w - - 0 1"),
            GamePhase::Endgame
        );
        assert_eq!(
            phase_of("8/8/8/8/8/4k3/4P3/3RK3 w - - 0 1"),
            GamePhase::Endgame
        );
        assert_eq!(
            phase_of("8/8/8/8/8/4k3/8/3RK3 w - - 0 1"),
            GamePhase::Endgame
        );
        assert_eq!(
            phase_of("8/8/8/8/8/4k3/8/3QK3 w - - 0 1"),
            GamePhase::Endgame
        );
        assert_eq!(phase_of("not a FEN"), GamePhase::Opening);
    }

    #[test]
    fn a_short_pawn_ending_and_promotions_remain_monotonic() {
        let fens = [
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "8/8/8/8/8/4k3/4P3/4K3 w - - 0 11",
            "8/8/8/8/8/4k3/4Q3/4K3 w - - 0 20",
        ];
        let phases = phases_for_game(&fens);
        assert_eq!(
            phases,
            vec![GamePhase::Opening, GamePhase::Endgame, GamePhase::Endgame]
        );
        assert!(phases.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn rows_are_classified_per_game_in_ply_order() {
        let opening = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let ending = "8/8/8/8/8/4k3/4P3/4K3 w - - 0 11";
        // Game "a" given out of order; game "b" never reaches the ending.
        let rows = [("a", 20, opening), ("b", 1, opening), ("a", 10, ending)];
        let phases = phases_for_rows(&rows);
        assert_eq!(
            phases,
            vec![GamePhase::Endgame, GamePhase::Opening, GamePhase::Endgame]
        );
    }
}
