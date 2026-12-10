//! Deterministic, geometry-based chess move coaching built on `shakmaty`.
//!
//! This module does not evaluate moves with a language model or engine. It
//! describes observable features of a legal move and keeps the short idea hint
//! free of move notation and square names.

use crate::{pawns, tactical};
use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::Uci;
use shakmaty::{Chess, Color, EnPassantMode, File, Move, Position, Rank, Role, Square};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveCoachGuidance {
    pub idea_hint: String,
    pub explanation: String,
    pub piece_name: &'static str,
    pub category: &'static str,
}

#[derive(Clone, Copy)]
struct MoveIdea {
    category: &'static str,
    idea_hint: &'static str,
    detail: &'static str,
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

fn role_value(role: Role) -> u8 {
    match role {
        Role::Pawn => 1,
        Role::Knight | Role::Bishop => 3,
        Role::Rook => 5,
        Role::Queen => 9,
        Role::King => 20,
    }
}

fn home_rank(color: Color) -> Rank {
    match color {
        Color::White => Rank::First,
        Color::Black => Rank::Eighth,
    }
}

fn is_central_square(square: Square) -> bool {
    matches!(
        (square.file(), square.rank()),
        (File::D, Rank::Fourth)
            | (File::E, Rank::Fourth)
            | (File::D, Rank::Fifth)
            | (File::E, Rank::Fifth)
            | (File::C, Rank::Fourth)
            | (File::C, Rank::Fifth)
            | (File::F, Rank::Fourth)
            | (File::F, Rank::Fifth)
    )
}

fn file_is_open(pos: &Chess, file: File) -> bool {
    pos.board()
        .by_role(Role::Pawn)
        .into_iter()
        .all(|square| square.file() != file)
}

fn move_idea(pos: &Chess, mv: &Move, after: &Chess, pgn_comment: Option<&str>) -> MoveIdea {
    let mover = pos.turn();
    let role = mv.role();
    let from = mv.from();
    let to = mv.to();

    if after.is_checkmate() {
        return MoveIdea {
            category: "checkmate",
            idea_hint: "Look for a forcing finish that leaves the opposing king no legal escape.",
            detail: "The move delivers checkmate.",
        };
    }
    if after.is_check() {
        return MoveIdea {
            category: "check",
            idea_hint: "Use a forcing threat to make the opposing king respond.",
            detail: "The move gives check and demands an immediate reply.",
        };
    }

    if let Move::Castle { king, rook } = mv {
        let kingside = rook.file() > king.file();
        return MoveIdea {
            category: if kingside {
                "castling_kingside"
            } else {
                "castling_queenside"
            },
            idea_hint: "Secure the king while bringing a rook closer to the action.",
            detail: if kingside {
                "This is kingside castling: the king is tucked away and the rook joins play."
            } else {
                "This is queenside castling: the king is tucked away and the rook joins play."
            },
        };
    }

    if mv.is_promotion() {
        return MoveIdea {
            category: "promotion",
            idea_hint: "Turn a passed pawn into a more powerful piece before it can be stopped.",
            detail: "The pawn promotes, increasing its power and changing the material balance.",
        };
    }

    if mv.is_capture() {
        let captured_role = pos
            .board()
            .role_at(to)
            // En passant captures the pawn behind the destination square.
            .or_else(|| {
                if role == Role::Pawn && from.is_some_and(|sq| sq.file() != to.file()) {
                    Some(Role::Pawn)
                } else {
                    None
                }
            });
        let capture_category = if pgn_comment
            .is_some_and(|comment| comment.to_ascii_lowercase().contains("recaptur"))
        {
            "capture_recapturing"
        } else if captured_role.is_some_and(|captured| role_value(captured) > role_value(role)) {
            "capture_winning"
        } else if captured_role.is_some_and(|captured| role_value(captured) == role_value(role)) {
            "capture_trading"
        } else {
            "capture"
        };
        let detail = match capture_category {
            "capture_recapturing" => "This capture is identified as a recapture by the supplied game comment.",
            "capture_winning" => "The exchange takes a more valuable opposing piece with a less valuable one.",
            "capture_trading" => "The capture exchanges pieces of equal material value.",
            _ => "The move captures an opposing piece; the resulting position determines whether the exchange is sound.",
        };
        return MoveIdea {
            category: capture_category,
            idea_hint:
                "Resolve the tension in your favor and consider what can recapture afterward.",
            detail,
        };
    }

    if role == Role::Bishop
        && matches!(
            (to.file(), to.rank()),
            (File::B, Rank::Second)
                | (File::G, Rank::Second)
                | (File::B, Rank::Seventh)
                | (File::G, Rank::Seventh)
        )
    {
        return MoveIdea {
            category: "fianchetto",
            idea_hint: "Place a bishop on a long diagonal to influence the center from a distance.",
            detail: "The bishop takes a fianchetto-style post on a long diagonal.",
        };
    }

    if role == Role::Pawn && is_central_square(to) {
        return MoveIdea {
            category: "central_pawn_control",
            idea_hint: "Claim central space, support key squares, or prepare a timely pawn break.",
            detail: "The pawn move contests central squares and can open lines for the pieces.",
        };
    }

    if matches!(role, Role::Knight | Role::Bishop)
        && from.is_some_and(|square| square.rank() == home_rank(mover))
        && to.rank() != home_rank(mover)
    {
        return MoveIdea {
            category: "minor_piece_development",
            idea_hint: "Bring a back-rank minor piece into play to improve coordination.",
            detail: "A knight or bishop develops from its home rank toward active play.",
        };
    }

    if role == Role::Rook
        && (matches!(to.file(), File::C | File::D | File::E | File::F)
            || file_is_open(after, to.file()))
    {
        return MoveIdea {
            category: "rook_activation",
            idea_hint: "Improve a rook by connecting it with central or open lines.",
            detail: "The rook becomes more active on a central or pawn-free file.",
        };
    }

    if role == Role::Queen {
        let attacked = !after
            .board()
            .attacks_to(to, !mover, after.board().occupied())
            .is_empty();
        return MoveIdea {
            category: if attacked {
                "queen_safety"
            } else {
                "queen_activation"
            },
            idea_hint: if attacked {
                "Keep the queen safe from immediate pressure while preserving useful activity."
            } else {
                "Improve the queen's influence without exposing it to immediate attack."
            },
            detail: if attacked {
                "The queen reaches a square attacked by the opponent, so its safety needs attention."
            } else {
                "The queen reaches a square not currently attacked by the opponent."
            },
        };
    }

    MoveIdea {
        category: "positional_improvement",
        idea_hint:
            "Improve piece coordination, remove a weakness, or prepare a useful future plan.",
        detail: "This is a quiet positional improvement rather than a forcing tactical move.",
    }
}

fn comment_suffix(pgn_comment: Option<&str>) -> String {
    match pgn_comment
        .map(str::trim)
        .filter(|comment| !comment.is_empty())
    {
        Some(comment) => format!(" Game comment: {comment}"),
        None => String::new(),
    }
}

/// " This move ..." sentence listing pawn-structure consequences, or empty when none.
fn structure_suffix(pos: &Chess, after: &Chess) -> String {
    let changes = pawns::pawn_structure_change_boards(pos.board(), after.board(), pos.turn());
    if changes.is_empty() {
        return String::new();
    }
    let text = match changes.as_slice() {
        [only] => only.clone(),
        [init @ .., last] => format!("{}, and {last}", init.join(", ")),
        [] => String::new(),
    };
    format!(" This move {text}.")
}

/// Coach a legal UCI move in `pos` with a short idea hint and a full explanation.
///
/// The idea hint intentionally avoids SAN/UCI and square names so it does not
/// reveal the move itself. A recapture label is used only when the supplied PGN
/// comment explicitly identifies one; a position alone does not encode move
/// history.
pub fn coach_move(
    pos: &Chess,
    uci_str: &str,
    pgn_comment: Option<&str>,
) -> Option<MoveCoachGuidance> {
    let uci = uci_str.parse::<Uci>().ok()?;
    let mv = uci.to_move(pos).ok()?;
    let after = pos.clone().play(&mv).ok()?;
    let san = SanPlus::from_move(pos.clone(), &mv).to_string();
    let role = mv.role();
    let idea = move_idea(pos, &mv, &after, pgn_comment);
    let structure = if matches!(
        idea.category,
        "checkmate" | "check" | "castling_kingside" | "castling_queenside" | "promotion"
    ) {
        String::new()
    } else {
        structure_suffix(pos, &after)
    };
    let explanation = format!(
        "{} {}: {}{}{}",
        role_name(role),
        san,
        idea.detail,
        structure,
        comment_suffix(pgn_comment)
    );

    Some(MoveCoachGuidance {
        idea_hint: idea.idea_hint.to_owned(),
        explanation,
        piece_name: role_name(role),
        category: idea.category,
    })
}

/// Explain the played move in contrast with the repertoire's intended move,
/// without the tactics detector's note (see [`explain_deviation`]).
pub fn explain_deviation_plain(
    pos: &Chess,
    played_uci: &str,
    expected_uci: &str,
    pgn_comment: Option<&str>,
) -> String {
    let played = coach_move(pos, played_uci, pgn_comment);
    let expected = coach_move(pos, expected_uci, None);

    match (played, expected) {
        (Some(played), Some(expected)) => format!(
            "You played {}. The repertoire intended {}. Its idea was: {}",
            played.explanation.trim_end_matches('.'),
            expected.explanation.trim_end_matches('.'),
            expected.idea_hint
        ),
        (Some(played), None) => format!(
            "You played {}. The repertoire move could not be parsed or was not legal in this position.",
            played.explanation.trim_end_matches('.')
        ),
        (None, Some(expected)) => format!(
            "The played move could not be parsed or was not legal in this position. The repertoire intended {}. {}",
            expected.explanation.trim_end_matches('.'),
            expected.idea_hint
        ),
        (None, None) => "Neither move could be parsed as a legal move in this position.".to_owned(),
    }
}

/// Like [`explain_deviation_plain`], plus the tactics detector's note when it
/// finds a concrete reason the intended move was better (a missed fork, a hanging piece...).
pub fn explain_deviation(
    pos: &Chess,
    played_uci: &str,
    expected_uci: &str,
    pgn_comment: Option<&str>,
) -> String {
    let mut text = explain_deviation_plain(pos, played_uci, expected_uci, pgn_comment);
    let fen = Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string();
    if let Some(d) = tactical::scrutinize_mistake(&fen, played_uci, expected_uci)
        .filter(|d| d.primary_motif != "unclear")
    {
        let note = d.note.trim();
        if !note.is_empty() {
            text.push(' ');
            text.push_str(note);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::fen::Fen;
    use shakmaty::CastlingMode;

    fn position(fen: &str) -> Chess {
        match fen
            .parse::<Fen>()
            .ok()
            .and_then(|parsed| parsed.into_position(CastlingMode::Standard).ok())
        {
            Some(pos) => pos,
            None => panic!("test FEN must describe a valid chess position"),
        }
    }

    fn guidance(pos: &Chess, uci: &str) -> MoveCoachGuidance {
        match coach_move(pos, uci, None) {
            Some(result) => result,
            None => panic!("test UCI must describe a legal move"),
        }
    }

    #[test]
    fn coaches_kingside_castling() {
        let pos = position("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
        assert_eq!(guidance(&pos, "e1h1").category, "castling_kingside");
    }

    #[test]
    fn coaches_knight_development() {
        let pos = Chess::default();
        let advice = guidance(&pos, "b1c3");
        assert_eq!(advice.category, "minor_piece_development");
        assert_eq!(advice.piece_name, "knight");
    }

    #[test]
    fn coaches_a_central_pawn_break() {
        let pos = Chess::default();
        assert_eq!(guidance(&pos, "d2d4").category, "central_pawn_control");
    }

    #[test]
    fn coaches_a_capture() {
        let pos = position("rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2");
        let advice = guidance(&pos, "e4d5");
        assert!(advice.category.starts_with("capture"));
        assert!(advice.explanation.contains("exd5"));
    }

    #[test]
    fn coaches_check() {
        let pos = position("4k3/8/8/8/8/8/R7/4K3 w - - 0 1");
        assert_eq!(guidance(&pos, "a2a8").category, "check");
    }

    #[test]
    fn idea_hint_does_not_reveal_square_or_san() {
        let pos = Chess::default();
        let advice = guidance(&pos, "b1c3");
        assert!(!advice.idea_hint.contains("c3"));
        assert!(!advice.idea_hint.contains("Nc3"));
        assert!(!advice.idea_hint.contains("b1"));
    }

    #[test]
    fn deviation_compares_played_and_intended_ideas() {
        let pos = Chess::default();
        let text = explain_deviation(&pos, "a2a3", "e2e4", Some("Prepare the center"));
        assert!(text.contains("a3"));
        assert!(text.contains("e4"));
        assert!(text.contains("Prepare the center"));
        assert!(text.contains("repertoire intended"));
    }

    #[test]
    fn deviation_includes_tactics_note_when_the_detector_finds_one() {
        // White could fork king and rook with Nc7+ but plays a3.
        let pos = position("r3k3/ppp2ppp/8/1N6/8/8/PPP2PPP/4K3 w q - 0 1");
        let text = explain_deviation(&pos, "a2a3", "b5c7", None);
        assert!(text.contains("Missed fork"), "{text}");
        assert!(!explain_deviation_plain(&pos, "a2a3", "b5c7", None).contains("Missed fork"));
    }

    #[test]
    fn quiet_pawn_move_mentions_pawn_structure() {
        let pos = position("4k3/8/8/8/3P4/8/8/4K3 w - - 0 1");
        // Already passed, so a push says nothing about structure.
        assert!(!guidance(&pos, "d4d5").explanation.contains("passed pawn"));
        // Capturing the only guard of d-file makes a new passed pawn.
        let pos = position("4k3/8/8/3p4/2P1P3/8/8/4K3 w - - 0 1");
        let text = guidance(&pos, "c4d5").explanation;
        assert!(text.contains("creates a passed pawn on d5"), "{text}");
    }

    #[test]
    fn rejects_illegal_or_malformed_uci() {
        let pos = Chess::default();
        assert!(coach_move(&pos, "e2e5", None).is_none());
        assert!(coach_move(&pos, "not a move", None).is_none());
    }
}
