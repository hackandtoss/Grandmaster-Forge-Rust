//! Curated practical endgame drills and outcome evaluation for the Endgame Trainer.
//!
//! Every built-in drill uses a verified, legal, non-terminal FEN whose side to move
//! matches `drill.side`, paired with a concise coaching brief and guiding principle.

use shakmaty::{Chess, Color, Outcome, Position};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndgameGoal {
    Win,
    HoldDraw,
}

impl EndgameGoal {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Win => "Win",
            Self::HoldDraw => "Hold Draw",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndgameCategory {
    BasicCheckmates,
    KingAndPawn,
    RookEndgames,
    MinorPieces,
}

impl EndgameCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BasicCheckmates => "Checkmates",
            Self::KingAndPawn => "King & Pawn",
            Self::RookEndgames => "Rook",
            Self::MinorPieces => "Minor Pieces",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndgameDrill {
    pub id: &'static str,
    pub title: &'static str,
    pub category: EndgameCategory,
    pub difficulty: &'static str,
    pub goal: EndgameGoal,
    pub side: &'static str,
    pub fen: &'static str,
    pub coach_brief: &'static str,
    pub key_principle: &'static str,
    pub draw_target_plies: u32,
}

static BUILTIN_ENDGAME_DRILLS: [EndgameDrill; 16] = [
    // ---- Basic Checkmates (4) ----
    EndgameDrill {
        id: "cm_kq_vs_k",
        title: "K+Q vs K",
        category: EndgameCategory::BasicCheckmates,
        difficulty: "Beginner",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/8/8/4k3/8/8/8/4K2Q w - - 0 1",
        coach_brief: "Use the queen to restrict the enemy king into a shrinking box, driving it toward the edge of the board. Once the king is trapped on the edge, bring your own king close to support the final checkmate. Always verify the defending king still has at least one legal move before delivering mate to avoid stalemate.",
        key_principle: "Box the enemy king to the edge with the queen, bring your king up, and watch for stalemate.",
        draw_target_plies: 0,
    },
    EndgameDrill {
        id: "cm_kr_vs_k",
        title: "K+R vs K",
        category: EndgameCategory::BasicCheckmates,
        difficulty: "Beginner",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/8/8/4k3/8/8/8/4K2R w - - 0 1",
        coach_brief: "Cut off the enemy king along a rank or file with your rook so it cannot escape back toward the center. Advance your king into opposition; if the enemy king steps aside, follow it, or use a waiting rook move to force it into opposition before delivering a rank check.",
        key_principle: "Cut off the king, take opposition, and use waiting rook moves to push it back rank by rank.",
        draw_target_plies: 0,
    },
    EndgameDrill {
        id: "cm_two_rooks_ladder",
        title: "Two Rooks Ladder",
        category: EndgameCategory::BasicCheckmates,
        difficulty: "Beginner",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/8/4k3/8/8/8/R7/1R2K3 w - - 0 1",
        coach_brief: "Coordinate your two rooks on adjacent files or ranks to deliver alternating checks that roll the enemy king straight to the edge. Keep your rooks staggered so they never block one another, and swing them to the opposite side of the board if the enemy king approaches to attack one.",
        key_principle: "Alternate rook checks step by step like a ladder, swinging away when the king approaches.",
        draw_target_plies: 0,
    },
    EndgameDrill {
        id: "cm_k2b_vs_k",
        title: "K+2B vs K",
        category: EndgameCategory::BasicCheckmates,
        difficulty: "Intermediate",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/8/8/4k3/8/8/8/2B1KB2 w - - 0 1",
        coach_brief: "Place your two bishops side by side on adjacent diagonals to build an impenetrable barrier across the board. Advance your king together with the bishops to herd the lone king first to the edge and then into a corner, where one bishop takes the corner escape square and the other delivers mate.",
        key_principle: "Keep both bishops side by side with king support to herd the lone king into a corner.",
        draw_target_plies: 0,
    },
    // ---- King & Pawn (4) ----
    EndgameDrill {
        id: "kp_opposition_key_squares",
        title: "Opposition & Key Squares",
        category: EndgameCategory::KingAndPawn,
        difficulty: "Beginner",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "4k3/8/8/4P3/4K3/8/8/8 w - - 0 1",
        coach_brief: "Your king must lead the pawn by stepping onto one of the key squares ahead of it rather than pushing the pawn prematurely. Seize the opposition or outflank the defending king so your king reaches the sixth rank in front of the pawn, guaranteeing promotion.",
        key_principle: "Lead with your king to claim the key squares ahead of the pawn before pushing it.",
        draw_target_plies: 0,
    },
    EndgameDrill {
        id: "kp_holding_opposition",
        title: "Holding Opposition (Draw)",
        category: EndgameCategory::KingAndPawn,
        difficulty: "Beginner",
        goal: EndgameGoal::HoldDraw,
        side: "Black",
        fen: "8/8/8/4k3/4P3/4K3/8/8 b - - 0 1",
        coach_brief: "Retreat straight back along the pawn's file so that whenever the attacking king steps to one side, you meet it directly in opposition. Stay directly in front of the pawn and wait for the pawn push to either secure a stalemate trap or maintain front-on opposition.",
        key_principle: "Retreat straight back in front of the pawn and answer every king advance with direct opposition.",
        draw_target_plies: 16,
    },
    EndgameDrill {
        id: "kp_rule_of_the_square",
        title: "Rule of the Square",
        category: EndgameCategory::KingAndPawn,
        difficulty: "Beginner",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/8/8/P7/8/7k/8/7K w - - 0 1",
        coach_brief: "Count the squares from your passed pawn to the promotion rank and project that same distance sideways to form the pawn's square. Because the enemy king stands outside the square after your pawn advances, push immediately without wasting a single tempo on king moves.",
        key_principle: "When the defending king cannot enter the pawn's square, push the passed pawn immediately.",
        draw_target_plies: 0,
    },
    EndgameDrill {
        id: "kp_protected_passed_pawn",
        title: "Protected Passed Pawn",
        category: EndgameCategory::KingAndPawn,
        difficulty: "Intermediate",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/2p5/1k6/3P4/2P5/4K3/8/8 w - - 0 1",
        coach_brief: "Your d5 pawn is protected by the c4 pawn, tying the Black king down to guard the promotion path. Activate your king through the center and advance the c-pawn at the right moment to drive the defender away and clear the road to queening.",
        key_principle: "Use the protected passed pawn as a decoy while your king invades and supports the decisive push.",
        draw_target_plies: 0,
    },
    // ---- Rook Endgames (4) ----
    EndgameDrill {
        id: "rook_lucena",
        title: "Lucena Position (Build the Bridge)",
        category: EndgameCategory::RookEndgames,
        difficulty: "Intermediate",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "1K1k4/1P6/8/8/8/8/r7/2R5 w - - 0 1",
        coach_brief: "First drive the Black king one more file away with a rook check so it cannot interfere with your king's exit. Next lift your rook to the fourth rank (building the bridge) so that when your king steps out from in front of the pawn and faces vertical checks, your rook can interpose and shield it.",
        key_principle: "Cut the enemy king off by a file, lift your rook to the fourth rank, and shield your king from checks.",
        draw_target_plies: 0,
    },
    EndgameDrill {
        id: "rook_philidor",
        title: "Philidor Defense (3rd-Rank Draw)",
        category: EndgameCategory::RookEndgames,
        difficulty: "Intermediate",
        goal: EndgameGoal::HoldDraw,
        side: "Black",
        fen: "8/4k3/8/3KP3/8/8/1R6/r7 b - - 0 1",
        coach_brief: "Place your rook on your third rank (the sixth rank for Black) to stop the White king from ever stepping ahead of the pawn. Hold the third rank patiently until White pushes the pawn to the sixth, then drop your rook to the first rank and deliver endless checks from behind.",
        key_principle: "Keep your rook on your 3rd rank until the pawn advances, then switch behind the king for perpetual checks.",
        draw_target_plies: 16,
    },
    EndgameDrill {
        id: "rook_cutoff_file",
        title: "Rook Cutoff on the File",
        category: EndgameCategory::RookEndgames,
        difficulty: "Intermediate",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "3k4/8/2K5/3P4/8/8/r7/4R3 w - - 0 1",
        coach_brief: "Your rook on the e-file already cuts off the Black king on the long side, denying it access to the center and the pawn. Keep that file barrier intact while advancing your king and pawn together toward a winning Lucena-style setup.",
        key_principle: "Maintain the rook cutoff along the file while escorting your passed pawn with your king.",
        draw_target_plies: 0,
    },
    EndgameDrill {
        id: "rook_behind_passed_pawn",
        title: "Rook Behind Passed Pawn",
        category: EndgameCategory::RookEndgames,
        difficulty: "Intermediate",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/5pk1/8/1P6/8/8/r5P1/1R4K1 w - - 0 1",
        coach_brief: "Rooks belong behind passed pawns because the rook gains more scope with every square the pawn advances. Push your b-pawn decisively while your rook supports it from b1, forcing the enemy rook into complete passivity or winning it outright.",
        key_principle: "Keep your rook behind your passed pawn so its mobility grows with every advance.",
        draw_target_plies: 0,
    },
    // ---- Minor Pieces (4) ----
    EndgameDrill {
        id: "mp_wrong_bishop_rook_pawn",
        title: "Wrong-Color Bishop & Rook Pawn (Draw)",
        category: EndgameCategory::MinorPieces,
        difficulty: "Intermediate",
        goal: EndgameGoal::HoldDraw,
        side: "Black",
        fen: "7k/8/6K1/7P/8/5B2/8/8 b - - 0 1",
        coach_brief: "The h8 promotion square is dark, whereas White's bishop travels only on light squares, so it can never evict your king from the corner. Simply shuttle between h8 and g8 (or h7 when legal), welcoming stalemate whenever White tries to advance the pawn.",
        key_principle: "Occupy the corner square opposite the bishop's color and stay put for a textbook stalemate draw.",
        draw_target_plies: 16,
    },
    EndgameDrill {
        id: "mp_opposite_colored_bishops",
        title: "Opposite-Colored Bishops (Draw)",
        category: EndgameCategory::MinorPieces,
        difficulty: "Intermediate",
        goal: EndgameGoal::HoldDraw,
        side: "Black",
        fen: "8/4bk2/3p4/3P1P2/4K3/5B2/8/8 b - - 0 1",
        coach_brief: "Even down a pawn, opposite-colored bishops offer an impregnable fortress when you blockade on the color complex controlled by your bishop. Place your king and bishop on dark squares in front of the pawns so White's light-squared bishop can never dislodge your blockade.",
        key_principle: "Set up a blockade with king and bishop on the squares your opponent's bishop cannot attack.",
        draw_target_plies: 16,
    },
    EndgameDrill {
        id: "mp_good_knight_vs_bad_bishop",
        title: "Good Knight vs Bad Bishop",
        category: EndgameCategory::MinorPieces,
        difficulty: "Advanced",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/3bk3/p1p1p1p1/P3P3/1P1KNP2/8/8/8 w - - 0 1",
        coach_brief: "All of Black's pawns are fixed on light squares, entombed around their own light-squared bishop, while your pawns sit safely on dark squares. Invade the weak dark squares with your king and knight to attack the fixed light-squared targets that Black's bishop cannot easily rescue.",
        key_principle: "Invade the weak color complex with your king and knight to pick off pawns fixed on the bishop's color.",
        draw_target_plies: 0,
    },
    EndgameDrill {
        id: "mp_bishop_pawn_vs_king",
        title: "Bishop + Pawn vs Lone King",
        category: EndgameCategory::MinorPieces,
        difficulty: "Beginner",
        goal: EndgameGoal::Win,
        side: "White",
        fen: "8/5k2/8/4PK2/8/3B4/8/8 w - - 0 1",
        coach_brief: "Use your bishop both to control key squares ahead of the pawn and to pass the turn with waiting moves when your king needs to gain opposition. Escort the pawn smoothly with your king, using the bishop to deny the enemy king any blockading square.",
        key_principle: "Coordinate king and bishop to control squares ahead of the pawn and use bishop waiting moves to gain tempo.",
        draw_target_plies: 0,
    },
];

/// Return all 16 curated built-in endgame drills (4 per category).
pub fn builtin_endgame_drills() -> &'static [EndgameDrill] {
    &BUILTIN_ENDGAME_DRILLS
}

/// Look up a built-in endgame drill by its stable identifier.
pub fn find_drill(id: &str) -> Option<&'static EndgameDrill> {
    builtin_endgame_drills().iter().find(|drill| drill.id == id)
}

/// Evaluate whether an endgame drill has ended in a pass or fail.
///
/// Returns `Some((passed, message))` when:
/// - the position is terminal (`Outcome::Decisive` -> passed iff `goal == Win` and `user_side` won;
///   `Outcome::Draw` -> passed iff `goal == HoldDraw`), OR
/// - `goal == EndgameGoal::HoldDraw` and `draw_target_plies > 0 && plies_played >= draw_target_plies`.
pub fn evaluate_endgame_outcome(
    pos: &Chess,
    user_side: &str,
    goal: EndgameGoal,
    plies_played: u32,
    draw_target_plies: u32,
) -> Option<(bool, String)> {
    evaluate_endgame_outcome_with_history(
        std::slice::from_ref(pos),
        user_side,
        goal,
        plies_played,
        draw_target_plies,
    )
}

/// Like [`evaluate_endgame_outcome`], but `history` (oldest first, ending at the current
/// position) also lets threefold repetition and the 50-move rule end the drill as a draw.
pub fn evaluate_endgame_outcome_with_history(
    history: &[Chess],
    user_side: &str,
    goal: EndgameGoal,
    plies_played: u32,
    draw_target_plies: u32,
) -> Option<(bool, String)> {
    let pos = history.last()?;
    let user_color = if user_side == "Black" {
        Color::Black
    } else {
        Color::White
    };

    if let Some(outcome) = pos.outcome() {
        return match outcome {
            Outcome::Decisive { winner } => {
                let user_won = winner == user_color;
                let passed = goal == EndgameGoal::Win && user_won;
                let message = if passed {
                    "Checkmate! Drill passed — clean winning technique.".to_string()
                } else if user_won {
                    "Checkmate delivered, though this drill's goal was to hold a draw.".to_string()
                } else {
                    "Checkmated — drill failed. Hit Reset to try again!".to_string()
                };
                Some((passed, message))
            }
            Outcome::Draw => {
                let reason = if pos.is_stalemate() {
                    "Stalemate"
                } else if pos.is_insufficient_material() {
                    "Insufficient material"
                } else {
                    "Draw"
                };
                let passed = goal == EndgameGoal::HoldDraw;
                let message = if passed {
                    format!("{reason} — draw secured! Drill passed.")
                } else {
                    format!("{reason} — let the win slip into a draw. Hit Reset to try again!")
                };
                Some((passed, message))
            }
        };
    }

    if let Some(rule) = crate::draw_rules::draw_by_rule(history) {
        let reason = rule.text();
        let passed = goal == EndgameGoal::HoldDraw;
        let message = if passed {
            format!("{reason} — draw secured! Drill passed.")
        } else {
            format!("{reason} — let the win slip into a draw. Hit Reset to try again!")
        };
        return Some((passed, message));
    }

    if goal == EndgameGoal::HoldDraw && draw_target_plies > 0 && plies_played >= draw_target_plies {
        return Some((
            true,
            format!("Held the draw cleanly for {plies_played} plies! Drill passed."),
        ));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::fen::Fen;
    use shakmaty::CastlingMode;
    use std::collections::HashSet;

    fn parse_pos(fen: &str) -> Chess {
        match fen
            .parse::<Fen>()
            .ok()
            .and_then(|f| f.into_position(CastlingMode::Standard).ok())
        {
            Some(pos) => pos,
            None => panic!("expected valid legal FEN: {fen}"),
        }
    }

    #[test]
    fn all_builtin_drills_are_legal_unique_and_balanced_by_category() {
        let drills = builtin_endgame_drills();
        assert_eq!(drills.len(), 16, "expected 16 curated endgame drills");

        let mut ids = HashSet::new();
        let mut cm = 0usize;
        let mut kp = 0usize;
        let mut rook = 0usize;
        let mut minor = 0usize;

        for drill in drills {
            assert!(
                ids.insert(drill.id),
                "duplicate drill id found: {}",
                drill.id
            );
            assert!(
                find_drill(drill.id) == Some(drill),
                "find_drill failed for {}",
                drill.id
            );
            assert!(
                !drill.title.trim().is_empty()
                    && !drill.coach_brief.trim().is_empty()
                    && !drill.key_principle.trim().is_empty(),
                "drill {} has empty text fields",
                drill.id
            );

            let parsed_fen: Fen = match drill.fen.parse() {
                Ok(f) => f,
                Err(e) => panic!(
                    "drill {} has unparseable FEN '{}': {e}",
                    drill.id, drill.fen
                ),
            };
            let pos: Chess = match parsed_fen.into_position(CastlingMode::Standard) {
                Ok(p) => p,
                Err(e) => panic!("drill {} has illegal FEN '{}': {e}", drill.id, drill.fen),
            };
            assert!(
                !pos.is_game_over(),
                "drill {} starts in a game-over position",
                drill.id
            );

            let expected_turn = match drill.side {
                "White" => Color::White,
                "Black" => Color::Black,
                other => panic!("drill {} has invalid side '{other}'", drill.id),
            };
            assert_eq!(
                pos.turn(),
                expected_turn,
                "drill {} FEN turn does not match side '{}'",
                drill.id,
                drill.side
            );

            match drill.goal {
                EndgameGoal::Win => assert_eq!(
                    drill.draw_target_plies, 0,
                    "Win drill {} should have draw_target_plies == 0",
                    drill.id
                ),
                EndgameGoal::HoldDraw => assert!(
                    drill.draw_target_plies > 0,
                    "HoldDraw drill {} should have draw_target_plies > 0",
                    drill.id
                ),
            }

            match drill.category {
                EndgameCategory::BasicCheckmates => cm += 1,
                EndgameCategory::KingAndPawn => kp += 1,
                EndgameCategory::RookEndgames => rook += 1,
                EndgameCategory::MinorPieces => minor += 1,
            }
        }

        assert_eq!((cm, kp, rook, minor), (4, 4, 4, 4));
        assert_eq!(EndgameCategory::BasicCheckmates.as_str(), "Checkmates");
        assert_eq!(EndgameCategory::KingAndPawn.as_str(), "King & Pawn");
        assert_eq!(EndgameCategory::RookEndgames.as_str(), "Rook");
        assert_eq!(EndgameCategory::MinorPieces.as_str(), "Minor Pieces");
        assert!(find_drill("nonexistent_drill_id").is_none());
    }

    #[test]
    fn evaluate_endgame_outcome_handles_checkmate_for_win_and_loss() {
        // White has checkmated Black: Black king on h8, White queen on g7, White king on f6.
        let white_mates = parse_pos("7k/6Q1/5K2/8/8/8/8/8 b - - 0 1");
        assert!(white_mates.is_checkmate());

        let win_pass = evaluate_endgame_outcome(&white_mates, "White", EndgameGoal::Win, 10, 0);
        assert!(matches!(win_pass, Some((true, ref msg)) if msg.contains("Checkmate")));

        let win_fail = evaluate_endgame_outcome(&white_mates, "Black", EndgameGoal::Win, 10, 0);
        assert!(matches!(win_fail, Some((false, ref msg)) if msg.contains("Checkmated")));

        let hold_fail =
            evaluate_endgame_outcome(&white_mates, "Black", EndgameGoal::HoldDraw, 10, 16);
        assert!(matches!(hold_fail, Some((false, _))));
    }

    #[test]
    fn evaluate_endgame_outcome_handles_stalemate_and_insufficient_material() {
        // Stalemate: Black king on h8, White queen on g6, White king on f6, Black to move.
        let stalemate = parse_pos("7k/8/5KQ1/8/8/8/8/8 b - - 0 1");
        assert!(stalemate.is_stalemate());

        let win_stalemate = evaluate_endgame_outcome(&stalemate, "White", EndgameGoal::Win, 8, 0);
        assert!(matches!(win_stalemate, Some((false, ref msg)) if msg.contains("Stalemate")));

        let draw_stalemate =
            evaluate_endgame_outcome(&stalemate, "Black", EndgameGoal::HoldDraw, 8, 16);
        assert!(matches!(draw_stalemate, Some((true, ref msg)) if msg.contains("Stalemate")));

        // Insufficient material: bare kings.
        let bare_kings = parse_pos("4k3/8/8/8/8/8/8/4K3 w - - 0 1");
        assert!(bare_kings.is_insufficient_material());

        let win_insuff = evaluate_endgame_outcome(&bare_kings, "White", EndgameGoal::Win, 12, 0);
        assert!(matches!(win_insuff, Some((false, ref msg)) if msg.contains("Insufficient")));

        let draw_insuff =
            evaluate_endgame_outcome(&bare_kings, "Black", EndgameGoal::HoldDraw, 12, 16);
        assert!(matches!(draw_insuff, Some((true, ref msg)) if msg.contains("Insufficient")));
    }

    #[test]
    fn repetition_and_fifty_move_draws_count_as_draws_for_both_drill_kinds() {
        use crate::draw_rules::{position_from_fen, positions_from_uci};
        let start = position_from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 0 1").unwrap();
        let cycle = ["a1a2", "e8d8", "a2a1", "d8e8"];
        let moves: Vec<String> = cycle
            .iter()
            .cycle()
            .take(8)
            .map(|s| s.to_string())
            .collect();
        let rep = positions_from_uci(&start, &moves);
        let hold =
            evaluate_endgame_outcome_with_history(&rep, "Black", EndgameGoal::HoldDraw, 8, 40)
                .unwrap();
        assert!(hold.0 && hold.1.contains("threefold repetition"));
        let win =
            evaluate_endgame_outcome_with_history(&rep, "White", EndgameGoal::Win, 8, 0).unwrap();
        assert!(!win.0 && win.1.contains("threefold repetition"));
        // Not yet a draw one ply earlier.
        assert_eq!(
            evaluate_endgame_outcome_with_history(&rep[..8], "White", EndgameGoal::Win, 7, 0),
            None
        );

        let start = position_from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 99 80").unwrap();
        let fifty = positions_from_uci(&start, &["a1a2".to_string()]);
        let hold =
            evaluate_endgame_outcome_with_history(&fifty, "Black", EndgameGoal::HoldDraw, 1, 40)
                .unwrap();
        assert!(hold.0 && hold.1.contains("50-move rule"));
        let win =
            evaluate_endgame_outcome_with_history(&fifty, "White", EndgameGoal::Win, 1, 0).unwrap();
        assert!(!win.0 && win.1.contains("50-move rule"));
    }

    #[test]
    fn evaluate_endgame_outcome_handles_hold_draw_ply_target_and_ongoing_games() {
        let ongoing = parse_pos("8/8/8/4k3/4P3/4K3/8/8 b - - 0 1");

        // Still below ply target -> None
        assert_eq!(
            evaluate_endgame_outcome(&ongoing, "Black", EndgameGoal::HoldDraw, 15, 16),
            None
        );

        // Reached ply target -> Pass!
        let reached = evaluate_endgame_outcome(&ongoing, "Black", EndgameGoal::HoldDraw, 16, 16);
        assert!(matches!(reached, Some((true, ref msg)) if msg.contains("16 plies")));

        // Win goal never passes on ply count alone
        assert_eq!(
            evaluate_endgame_outcome(&ongoing, "White", EndgameGoal::Win, 40, 0),
            None
        );
    }
}
