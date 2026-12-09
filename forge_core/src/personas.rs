//! Curated roster of themed chess bot personas with authentic opening books,
//! preferred repertoire course links, style profiles, and endgame specialties.
//!
//! Every persona provides both White and Black signature opening lines verified
//! for legality via [`shakmaty`]. [`persona_book_move`] matches the current
//! position by exact move-history prefix first and falls back to 4-field FEN
//! transposition lookup across the persona's lines.

use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{Chess, Color, EnPassantMode, Position};

use crate::bot::{weighted_pick_index, BotStyle, EndgameSpecialty};

/// High-level roster category for grouping bot personas in the Play UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotCategory {
    Beginner,
    Club,
    GambitsAndTraps,
    EndgameSpecialist,
    Grandmaster,
}

impl BotCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            BotCategory::Beginner => "beginner",
            BotCategory::Club => "club",
            BotCategory::GambitsAndTraps => "gambits",
            BotCategory::EndgameSpecialist => "endgame",
            BotCategory::Grandmaster => "grandmaster",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            BotCategory::Beginner => "Beginner",
            BotCategory::Club => "Club",
            BotCategory::GambitsAndTraps => "Gambits & Traps",
            BotCategory::EndgameSpecialist => "Endgame Specialists",
            BotCategory::Grandmaster => "Grandmasters",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "beginner" | "novice" => BotCategory::Beginner,
            "club" | "intermediate" => BotCategory::Club,
            "gambits" | "gambitsandtraps" | "gambits_and_traps" | "traps" => {
                BotCategory::GambitsAndTraps
            }
            "endgame" | "endgamespecialist" | "endgame_specialist" | "endgames" => {
                BotCategory::EndgameSpecialist
            }
            "grandmaster" | "gm" | "masters" | "legends" => BotCategory::Grandmaster,
            _ => BotCategory::Club,
        }
    }
}

/// Complete definition of a themed sparring bot persona.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BotPersona {
    pub id: &'static str,
    pub name: &'static str,
    pub title: &'static str,
    pub category: BotCategory,
    pub elo: u32,
    pub style: BotStyle,
    pub endgame_specialty: EndgameSpecialty,
    pub trap_affinity: f64,
    /// Probability weight (`0.0..=1.0`) for selecting amateur early queen attacks
    /// (Wayward Queen, Scholar's Mate, Napoleon Attack) when available in the
    /// opening book. High at 600-750 Elo, moderate at 800-900, rare at 950-1000,
    /// and `0.0` for 1050+/1100+ bots.
    pub early_queen_rate: f64,
    pub bio: &'static str,
    pub opening_tag: &'static str,
    pub preferred_course_ids: &'static [&'static str],
    pub opening_lines_uci: &'static [&'static [&'static str]],
}

impl BotPersona {
    /// Whether this persona ever plays amateur early queen attacks in the opening.
    pub fn plays_early_queen_attacks(&self) -> bool {
        self.early_queen_rate > 0.0
    }
}

// ============================================================================
// Signature opening books (White repertoire lines first, then Black lines)
// ============================================================================

const TOBY_WAYWARD_LINES: &[&[&str]] = &[
    // White (5): Wayward Queen mainline, Wayward vs g6, Scholar's Mate, Napoleon Attack, basic Italian
    &[
        "e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g7g6", "h5f3", "g8f6",
    ],
    &["e2e4", "e7e5", "d1h5", "g7g6", "h5e5", "d8e7", "e5h8"],
    &[
        "e2e4", "e7e5", "f1c4", "b8c6", "d1h5", "g7g6", "h5f3", "g8f6",
    ],
    &["e2e4", "e7e5", "d1f3", "b8c6", "f1c4", "g8f6", "g1e2"],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "d2d3", "g8f6",
    ],
    // Black (3): Early queen sortie 2...Qf6, Damiano-style beginner slip, symmetrical d4 reply
    &[
        "e2e4", "e7e5", "g1f3", "d8f6", "f1c4", "f8c5", "b1c3", "g8e7",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "f7f6", "f3e5", "d8e7", "e5f3", "d7d5",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "g1f3", "f8e7",
    ],
];

const PIP_LINES: &[&[&str]] = &[
    // White (5): Wayward Queen, Scholar's Mate / early Qf3, Napoleon Attack, Fried Liver, basic London
    &[
        "e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g7g6", "h5f3", "g8f6",
    ],
    &["e2e4", "e7e5", "f1c4", "g8f6", "d1f3", "b8c6", "g1e2"],
    &["e2e4", "e7e5", "d1f3", "b8c6", "f1c4", "g8f6", "c2c3"],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "d7d5", "e4d5", "f6d5", "g5f7",
        "e8f7", "d1f3",
    ],
    &["d2d4", "d7d5", "c1f4", "g8f6", "e2e3", "c7c5", "c2c3"],
    // Black (4): Damiano-style mistake, copycat Italian, Englund Gambit, passive d4 reply
    &[
        "e2e4", "e7e5", "g1f3", "f7f6", "f3e5", "d8e7", "e5f3", "d7d5",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "d2d3", "d7d6",
    ],
    &[
        "d2d4", "e7e5", "d4e5", "b8c6", "g1f3", "d8e7", "c1f4", "e7b4",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "c7c6", "g1f3", "g8f6", "b1c3", "e7e6",
    ],
];

const GRETA_SCHOLAR_LINES: &[&[&str]] = &[
    // White (5): Scholar's Mate vs Bc5, Scholar's Mate vs Nc6, Wayward Queen, Fried Liver, Early Qf3
    &[
        "e2e4", "e7e5", "f1c4", "f8c5", "d1h5", "d8e7", "g1f3", "g8f6",
    ],
    &[
        "e2e4", "e7e5", "f1c4", "b8c6", "d1h5", "g7g6", "h5f3", "g8f6",
    ],
    &[
        "e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g7g6", "h5f3", "g8f6",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "d7d5", "e4d5", "f6d5", "g5f7",
        "e8f7", "d1f3",
    ],
    &["e2e4", "e7e5", "f1c4", "g8f6", "d1f3", "f8c5", "b1c3"],
    // Black (3): Early Queen raid 2...Qf6, Two Knights counter, London c5 counter
    &[
        "e2e4", "e7e5", "g1f3", "d8f6", "b1c3", "c7c6", "f1c4", "f8c5",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "d2d3", "f8c5",
    ],
    &[
        "d2d4", "d7d5", "c1f4", "g8f6", "e2e3", "c7c5", "c2c3", "b8c6",
    ],
];

const BARNABY_LINES: &[&[&str]] = &[
    // White (6): Grob, Nimzo-Larsen, Bird, Dunst Nc3, Wayward Queen surprise, Fried Liver surprise
    &["g2g4", "d7d5", "f1g2", "c8g4", "c2c4", "c7c6"],
    &["b2b3", "e7e5", "c1b2", "b8c6", "e2e3", "g8f6", "f1b5"],
    &["f2f4", "d7d5", "g1f3", "g8f6", "e2e3", "g7g6"],
    &["b1c3", "d7d5", "e2e4", "d5d4", "c3e2", "e7e5"],
    &[
        "e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g7g6", "h5f3", "g8f6",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "d7d5", "e4d5", "f6d5", "g5f7",
    ],
    // Black (5): Owen's b6, St. George a6, Alekhine Nf6, Polish b5 vs d4, Englund Gambit vs d4
    &["e2e4", "b7b6", "d2d4", "c8b7", "f1d3", "e7e6"],
    &["e2e4", "a7a6", "d2d4", "b7b5", "g1f3", "c8b7"],
    &["e2e4", "g8f6", "e4e5", "f6d5", "d2d4", "d7d6"],
    &["d2d4", "b7b5", "e2e4", "c8b7", "f1d3", "g8f6"],
    &[
        "d2d4", "e7e5", "d4e5", "b8c6", "g1f3", "d8e7", "c1f4", "e7b4",
    ],
];

const ZARA_ENGLUND_LINES: &[&[&str]] = &[
    // White (4): Fried Liver Attack, occasional Wayward Queen, Scotch Gambit, aggressive Italian
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "d7d5", "e4d5", "f6d5", "g5f7",
        "e8f7", "d1f3",
    ],
    &[
        "e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g7g6", "h5f3", "g8f6",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "f1c4", "f8c5", "c2c3",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "c2c3", "g8f6", "d2d4",
    ],
    // Black (4): Englund Gambit main trap, Englund Charlick, Englund vs 3.Nc3, Blackburne-Shilling
    &[
        "d2d4", "e7e5", "d4e5", "b8c6", "g1f3", "d8e7", "c1f4", "e7b4", "f4d2", "b4b2",
    ],
    &[
        "d2d4", "e7e5", "d4e5", "d7d6", "e5d6", "f8d6", "g1f3", "g8f6",
    ],
    &[
        "d2d4", "e7e5", "d4e5", "b8c6", "b1c3", "c6e5", "e2e4", "f8b4",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "c6d4", "f3e5", "d8g5", "e5f7", "g5g2",
    ],
];

const OTTO_ROOKIE_LINES: &[&[&str]] = &[
    // White (4): Italian Game, London System, Four Knights, rare Napoleon early Queen
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "d2d3", "g8f6", "e1g1",
    ],
    &[
        "d2d4", "d7d5", "c1f4", "g8f6", "e2e3", "e7e6", "g1f3", "f8d6", "f4g3",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "b1c3", "g8f6", "f1c4", "f8c5",
    ],
    &["e2e4", "e7e5", "d1f3", "b8c6", "f1c4", "g8f6", "g1e2"],
    // Black (3): Solid Italian Defense, QGD Rookie Defense, London Mirror
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "c2c3", "g8f6",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "g1f3", "f8e7",
    ],
    &[
        "d2d4", "d7d5", "c1f4", "g8f6", "e2e3", "c8f5", "g1f3", "e7e6",
    ],
];

const CLARA_LINES: &[&[&str]] = &[
    // White (5): Italian Game, London System, Scotch Game, Fried Liver, rare Wayward Queen
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "c2c3", "g8f6", "d2d3",
    ],
    &[
        "d2d4", "d7d5", "c1f4", "g8f6", "e2e3", "e7e6", "g1f3", "f8d6",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "f3d4", "g8f6",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "d7d5", "e4d5", "c6a5", "c4b5",
    ],
    &[
        "e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g7g6", "h5f3", "g8f6",
    ],
    // Black (4): Classical e5, QGD, London counter, Englund Gambit surprise
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5a4", "g8f6",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "c1g5", "f8e7",
    ],
    &[
        "d2d4", "d7d5", "c1f4", "g8f6", "e2e3", "c7c5", "c2c3", "b8c6",
    ],
    &[
        "d2d4", "e7e5", "d4e5", "b8c6", "g1f3", "d8e7", "c1f4", "e7b4",
    ],
];

const VIKTOR_DANISH_LINES: &[&[&str]] = &[
    // White (4): Danish Gambit Accepted (double pawn sac), Danish 4.Nxc3, Goring Gambit, King's Gambit
    &[
        "e2e4", "e7e5", "d2d4", "e5d4", "c2c3", "d4c3", "f1c4", "c3b2", "c1b2", "d7d6", "g1f3",
    ],
    &[
        "e2e4", "e7e5", "d2d4", "e5d4", "c2c3", "d4c3", "b1c3", "b8c6", "f1c4", "g8f6", "g1f3",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "c2c3", "d4c3", "b1c3", "f8b4", "f1c4",
    ],
    &[
        "e2e4", "e7e5", "f2f4", "e5f4", "g1f3", "g7g5", "f1c4", "f8g7", "d2d4",
    ],
    // Black (2): Icelandic Gambit vs e4, Albin Countergambit vs d4
    &[
        "e2e4", "d7d5", "e4d5", "g8f6", "c2c4", "e7e6", "d5e6", "c8e6", "g1f3",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "e7e5", "d4e5", "d5d4", "g1f3", "b8c6",
    ],
];

const ARIA_STAFFORD_LINES: &[&[&str]] = &[
    // White (2): Vienna Gambit, sharp Trompowsky
    &[
        "e2e4", "e7e5", "b1c3", "g8f6", "f2f4", "e5f4", "e4e5", "f6g8", "g1f3",
    ],
    &[
        "d2d4", "g8f6", "c1g5", "f6e4", "g5f4", "c7c5", "f2f3", "d8a5", "c2c3",
    ],
    // Black (4): Stafford Gambit mainline, Stafford vs 5.Nc3, Rousseau Gambit, Englund Gambit
    &[
        "e2e4", "e7e5", "g1f3", "g8f6", "f3e5", "b8c6", "e5c6", "d7c6", "d2d3", "f8c5", "f1e2",
        "h7h5",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "g8f6", "f3e5", "b8c6", "e5c6", "d7c6", "b1c3", "f8c5", "f1c4",
        "f6g4",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f7f5", "d2d3", "g8f6", "e1g1", "f8c5",
    ],
    &[
        "d2d4", "e7e5", "d4e5", "b8c6", "g1f3", "d8e7", "c1f4", "e7b4", "f4d2", "b4b2",
    ],
];

const BRAM_BLACKMAR_LINES: &[&[&str]] = &[
    // White (4): Blackmar-Diemer Teichmann, Blackmar-Diemer Ryder, Smith-Morra Gambit, BDG vs e6
    &[
        "d2d4", "d7d5", "e2e4", "d5e4", "b1c3", "g8f6", "f2f3", "e4f3", "g1f3", "c8f5", "f1c4",
    ],
    &[
        "d2d4", "d7d5", "e2e4", "d5e4", "b1c3", "g8f6", "f2f3", "e4f3", "d1f3", "d8d4", "c1e3",
    ],
    &[
        "e2e4", "c7c5", "d2d4", "c5d4", "c2c3", "d4c3", "b1c3", "b8c6", "g1f3", "d7d6", "f1c4",
    ],
    &[
        "d2d4", "d7d5", "e2e4", "e7e6", "b1c3", "g8f6", "c1g5", "f8e7", "e4e5",
    ],
    // Black (2): Albin Countergambit vs d4, Sicilian Sveshnikov/Kalashnikov counter vs e4
    &[
        "d2d4", "d7d5", "c2c4", "e7e5", "d4e5", "d5d4", "g1f3", "b8c6", "a2a3", "c8g4",
    ],
    &[
        "e2e4", "c7c5", "g1f3", "b8c6", "d2d4", "c5d4", "f3d4", "e7e5", "d4b5", "d7d6",
    ],
];

const NADIA_BENKO_LINES: &[&[&str]] = &[
    // White (2): English Wing Attack, Queen's Gambit dynamic
    &[
        "c2c4", "e7e5", "b1c3", "g8f6", "g2g3", "d7d5", "c4d5", "f6d5", "f1g2", "d5b6",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "c7c6", "g1f3", "g8f6", "b1c3", "e7e6", "e2e3",
    ],
    // Black (4): Benko Gambit Accepted, Benko Half-Accepted, Crazy Budapest Gambit, Sicilian Kan
    &[
        "d2d4", "g8f6", "c2c4", "c7c5", "d4d5", "b7b5", "c4b5", "a7a6", "b5a6", "c8a6", "b1c3",
        "d7d6",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "c7c5", "d4d5", "b7b5", "c4b5", "a7a6", "b1c3", "a6b5", "e2e4",
        "b5b4",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "e7e5", "d4e5", "f6g4", "c1f4", "b8c6", "g1f3", "f8b4", "b1d2",
        "d8e7",
    ],
    &[
        "e2e4", "c7c5", "g1f3", "e7e6", "d2d4", "c5d4", "f3d4", "a7a6", "f1d3", "g8f6", "e1g1",
        "d7d6",
    ],
];

const MARCO_LONDON_LINES: &[&[&str]] = &[
    // White (4): Classical London System, London vs KID, Jobava London, Jobava London vs Bf5
    &[
        "d2d4", "d7d5", "c1f4", "g8f6", "e2e3", "e7e6", "g1f3", "c7c5", "c2c3", "b8c6", "b1d2",
    ],
    &[
        "d2d4", "g8f6", "c1f4", "g7g6", "e2e3", "f8g7", "g1f3", "e8g8", "f1e2", "d7d6", "h2h3",
    ],
    &[
        "d2d4", "d7d5", "b1c3", "g8f6", "c1f4", "c7c5", "e2e3", "b8c6", "c3b5",
    ],
    &[
        "d2d4", "d7d5", "b1c3", "c8f5", "c1f4", "e7e6", "f2f3", "g8f6", "g2g4",
    ],
    // Black (2): Queen's Gambit Declined, Caro-Kann Classical
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "c1g5", "f8e7", "e2e3", "e8g8",
    ],
    &[
        "e2e4", "c7c6", "d2d4", "d7d5", "b1c3", "d5e4", "c3e4", "c8f5", "e4g3", "f5g6",
    ],
];

const ELENA_KID_LINES: &[&[&str]] = &[
    // White (2): Grand Prix Attack vs Sicilian, King's Indian Attack
    &[
        "e2e4", "c7c5", "b1c3", "b8c6", "f2f4", "g7g6", "g1f3", "f8g7", "f1b5", "c6d4",
    ],
    &[
        "g1f3", "d7d5", "g2g3", "g8f6", "f1g2", "e7e6", "e1g1", "f8e7", "d2d3", "e8g8",
    ],
    // Black (4): KID Mar del Plata, KID vs Saemisch, The Notorious Benoni, Accelerated Dragon
    &[
        "d2d4", "g8f6", "c2c4", "g7g6", "b1c3", "f8g7", "e2e4", "d7d6", "g1f3", "e8g8", "f1e2",
        "e7e5",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "g7g6", "b1c3", "f8g7", "e2e4", "d7d6", "f2f3", "e8g8", "c1e3",
        "c7c5",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "c7c5", "d4d5", "e7e6", "b1c3", "e6d5", "c4d5", "d7d6", "e2e4",
        "g7g6",
    ],
    &[
        "e2e4", "c7c5", "g1f3", "b8c6", "d2d4", "c5d4", "f3d4", "g7g6", "b1c3", "f8g7",
    ],
];

const BARON_VIENNA_LINES: &[&[&str]] = &[
    // White (4): Vienna Gambit Accepted, Vienna 3...d5, Vienna Bc4, Grand Prix vs Sicilian
    &[
        "e2e4", "e7e5", "b1c3", "g8f6", "f2f4", "e5f4", "e4e5", "f6g8", "g1f3",
    ],
    &[
        "e2e4", "e7e5", "b1c3", "g8f6", "f2f4", "d7d5", "f4e5", "f6e4", "g1f3",
    ],
    &[
        "e2e4", "e7e5", "b1c3", "b8c6", "f1c4", "g8f6", "d2d3", "f8c5", "f2f4",
    ],
    &[
        "e2e4", "c7c5", "b1c3", "b8c6", "f2f4", "g7g6", "g1f3", "f8g7",
    ],
    // Black (2): Vienna Counter 3...d5, King's Indian vs d4
    &[
        "e2e4", "e7e5", "b1c3", "g8f6", "f2f4", "d7d5", "f4e5", "f6e4", "d1f3", "b8c6",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "g7g6", "b1c3", "f8g7", "e2e4", "d7d6",
    ],
];

const INSPECTOR_CARO_LINES: &[&[&str]] = &[
    // White (2): Solid QGD/Slav setup, Alapin Sicilian
    &[
        "d2d4", "d7d5", "c2c4", "c7c6", "g1f3", "g8f6", "b1c3", "e7e6",
    ],
    &[
        "e2e4", "c7c5", "c2c3", "g8f6", "e4e5", "f6d5", "d2d4", "c5d4",
    ],
    // Black (4): Caro-Kann Advance, Classical, Tartakower, Exchange + Slav vs d4
    &[
        "e2e4", "c7c6", "d2d4", "d7d5", "e4e5", "c8f5", "g1f3", "e7e6", "f1e2", "c6c5",
    ],
    &[
        "e2e4", "c7c6", "d2d4", "d7d5", "b1c3", "d5e4", "c3e4", "c8f5", "e4g3", "f5g6",
    ],
    &[
        "e2e4", "c7c6", "d2d4", "d7d5", "b1c3", "d5e4", "c3e4", "g8f6", "e4f6", "e7f6",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "c7c6", "g1f3", "g8f6", "e2e3", "c8f5",
    ],
];

const CHEF_FRIED_LIVER_LINES: &[&[&str]] = &[
    // White (3): Fried Liver Attack, Polerio branch, Scotch Gambit
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "d7d5", "e4d5", "f6d5", "g5f7",
        "e8f7", "d1f3",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "d7d5", "e4d5", "c6a5", "c4b5",
        "c7c6",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "f1c4", "f8c5", "c2c3",
    ],
    // Black (3): Traxler Counterattack, Two Knights, Albin vs d4
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "f8c5", "g5f7", "c5f2", "e1f2",
        "f6e4",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "d2d3", "f8c5",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "e7e5", "d4e5", "d5d4", "g1f3", "b8c6",
    ],
];

const VALKYRIE_SCANDI_LINES: &[&[&str]] = &[
    // White (2): Center Game, aggressive Italian
    &[
        "e2e4", "e7e5", "d2d4", "e5d4", "d1d4", "b8c6", "d4e3", "g8f6",
    ],
    &[
        "e2e4", "d7d5", "e4d5", "d8d5", "b1c3", "d5a5", "d2d4", "g8f6", "g1f3",
    ],
    // Black (4): Scandinavian Qa5, Scandinavian Qd6, Modern Nf6, c5 counter vs London/d4
    &[
        "e2e4", "d7d5", "e4d5", "d8d5", "b1c3", "d5a5", "d2d4", "g8f6", "g1f3", "c8f5",
    ],
    &[
        "e2e4", "d7d5", "e4d5", "d8d5", "b1c3", "d5d6", "d2d4", "g8f6", "g1f3", "c7c6",
    ],
    &[
        "e2e4", "d7d5", "e4d5", "g8f6", "d2d4", "f6d5", "g1f3", "c8g4",
    ],
    &[
        "d2d4", "d7d5", "c1f4", "c7c5", "e2e3", "b8c6", "c2c3", "g8f6",
    ],
];

const DR_TROMPOWSKY_LINES: &[&[&str]] = &[
    // White (4): Trompowsky 2...Ne4, 2...e6, 2...d5, Jobava London
    &[
        "d2d4", "g8f6", "c1g5", "f6e4", "g5f4", "d7d5", "f2f3", "e4f6", "b1c3",
    ],
    &[
        "d2d4", "g8f6", "c1g5", "e7e6", "e2e4", "h7h6", "g5f6", "d8f6", "g1f3",
    ],
    &[
        "d2d4", "g8f6", "c1g5", "d7d5", "e2e3", "c7c5", "g5f6", "g7f6",
    ],
    &[
        "d2d4", "d7d5", "b1c3", "g8f6", "c1f4", "c7c5", "e2e3", "b8c6", "c3b5",
    ],
    // Black (2): French Winawer, Grunfeld
    &[
        "e2e4", "e7e6", "d2d4", "d7d5", "b1c3", "f8b4", "e4e5", "c7c5",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "g7g6", "b1c3", "d7d5", "c4d5", "f6d5",
    ],
];

const MERRY_AND_PIPPIN_LINES: &[&[&str]] = &[
    // White (4): Evans Gambit, King's Gambit, Fried Liver, Smith-Morra Gambit
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "b2b4", "c5b4", "c2c3", "b4a5", "d2d4",
    ],
    &[
        "e2e4", "e7e5", "f2f4", "e5f4", "g1f3", "g7g5", "f1c4", "g5g4", "e1g1",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "d7d5", "e4d5", "f6d5", "g5f7",
    ],
    &[
        "e2e4", "c7c5", "d2d4", "c5d4", "c2c3", "d4c3", "b1c3", "b8c6", "g1f3",
    ],
    // Black (4): Englund Gambit, Stafford Gambit, Budapest Gambit, Traxler Counterattack
    &[
        "d2d4", "e7e5", "d4e5", "b8c6", "g1f3", "d8e7", "c1f4", "e7b4", "f4d2", "b4b2",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "g8f6", "f3e5", "b8c6", "e5c6", "d7c6", "d2d3", "f8c5",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "e7e5", "d4e5", "f6g4", "c1f4", "b8c6", "g1f3", "f8b4",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "f3g5", "f8c5", "g5f7", "c5f2",
    ],
];

const ZORP_ALIEN_LINES: &[&[&str]] = &[
    // White (5): Alien Gambit mainline, Alien 5...Bf5, Alien vs 4...Nd7, Martian Fantasy, Martian Wing/Jerome
    &[
        "e2e4", "c7c6", "d2d4", "d7d5", "b1c3", "d5e4", "c3e4", "g8f6", "e4g5", "h7h6", "g5f7",
        "e8f7", "g1f3",
    ],
    &[
        "e2e4", "c7c6", "d2d4", "d7d5", "b1c3", "d5e4", "c3e4", "g8f6", "e4g5", "c8f5", "f1c4",
        "e7e6",
    ],
    &[
        "e2e4", "c7c6", "d2d4", "d7d5", "b1c3", "d5e4", "c3e4", "b8d7", "e4g5", "g8f6", "f1d3",
    ],
    &[
        "e2e4", "c7c5", "b2b4", "c5b4", "a2a3", "d7d5", "e4d5", "d8d5",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "c4f7", "e8f7", "f3e5", "c6e5", "d1h5",
    ],
    // Black (2): Icelandic/Portuguese Gambit vs e4, Benko Gambit vs d4
    &[
        "e2e4", "d7d5", "e4d5", "g8f6", "c2c4", "e7e6", "d5e6", "c8e6",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "c7c5", "d4d5", "b7b5", "c4b5", "a7a6",
    ],
];

const SGT_ICBM_LINES: &[&[&str]] = &[
    // White (5): ICBM/Tennison mainline, ICBM via 1.e4 d5 2.Nf3, ICBM vs Bf5, ICBM vs Qd5, Goring Gambit
    &[
        "g1f3", "d7d5", "e2e4", "d5e4", "f3g5", "g8f6", "d2d3", "e4d3", "f1d3", "h7h6", "g5f7",
        "e8f7", "d3g6", "f7g6", "d1d8",
    ],
    &[
        "e2e4", "d7d5", "g1f3", "d5e4", "f3g5", "g8f6", "d2d3", "e4d3", "f1d3", "h7h6", "g5f7",
        "e8f7", "d3g6", "f7g6", "d1d8",
    ],
    &[
        "g1f3", "d7d5", "e2e4", "d5e4", "f3g5", "c8f5", "b1c3", "g8f6", "d1e2", "d8d4", "e2b5",
    ],
    &[
        "g1f3", "d7d5", "e2e4", "d5e4", "f3g5", "d8d5", "d2d3", "e4d3", "b1c3", "d5e5", "c1e3",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "c2c3", "d4c3", "f1c4",
    ],
    // Black (2): Blackburne-Shilling trap vs e4, Albin Lasker Trap vs d4
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "c6d4", "f3e5", "d8g5", "e5f7", "g5g2",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "e7e5", "d4e5", "d5d4", "e2e3", "f8b4", "c1d2", "d4e3",
    ],
];

const HEADLESS_HORSEMAN_LINES: &[&[&str]] = &[
    // White (4): Halloween Gambit mainline, Halloween 5...Nc6, Halloween 4...Qe7/d6, Cochrane Gambit
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "b1c3", "g8f6", "f3e5", "c6e5", "d2d4", "e5g6", "e4e5",
        "f6g8", "f1c4",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "b1c3", "g8f6", "f3e5", "c6e5", "d2d4", "e5c6", "d4d5",
        "c6e5", "f2f4",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "b1c3", "g8f6", "f3e5", "c6e5", "d2d4", "d7d6", "d4e5",
        "d6e5", "d1d8",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "g8f6", "f3e5", "d7d6", "e5f7", "e8f7", "d2d4",
    ],
    // Black (2): Latvian Gambit vs e4, Budapest Fajarowicz vs d4
    &[
        "e2e4", "e7e5", "g1f3", "f7f5", "f3e5", "d8f6", "d2d4", "d7d6",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "e7e5", "d4e5", "f6e4", "g1f3", "b8c6",
    ],
];

const WARDEN_ROOK_LINES: &[&[&str]] = &[
    // White (2): QGD Exchange, Catalan
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "c4d5", "e6d5", "c1g5", "c7c6",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "e7e6", "g2g3", "d7d5", "f1g2", "f8e7", "g1f3",
    ],
    // Black (2): Petroff simplifying, QGD
    &[
        "e2e4", "e7e5", "g1f3", "g8f6", "f3e5", "d7d6", "e5f3", "f6e4", "d2d4", "d6d5",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "g1f3", "f8e7", "c1f4",
    ],
];

const DUCHESS_PAWNS_LINES: &[&[&str]] = &[
    // White (2): English Positional, Exchange French
    &[
        "c2c4", "e7e5", "b1c3", "g8f6", "g1f3", "b8c6", "g2g3", "d7d5", "c4d5", "f6d5",
    ],
    &[
        "e2e4", "e7e6", "d2d4", "d7d5", "e4d5", "e6d5", "g1f3", "g8f6", "f1d3", "f8d6",
    ],
    // Black (2): Caro-Kann Classical, QGA Solid
    &[
        "e2e4", "c7c6", "d2d4", "d7d5", "b1c3", "d5e4", "c3e4", "c8f5", "e4g3", "f5g6", "h2h4",
        "h7h6",
    ],
    &[
        "d2d4", "d7d5", "c2c4", "d5c4", "g1f3", "g8f6", "e2e3", "e7e6", "f1c4", "c7c5",
    ],
];

const SIR_KNIGHTS_LINES: &[&[&str]] = &[
    // White (2): Four Knights Spanish, Closed Sicilian
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "b1c3", "g8f6", "f1b5", "f8b4", "e1g1", "e8g8",
    ],
    &[
        "e2e4", "c7c5", "b1c3", "b8c6", "g2g3", "g7g6", "f1g2", "f8g7", "d2d3", "d7d6",
    ],
    // Black (2): Sicilian Four Knights, Nimzo-Indian
    &[
        "e2e4", "c7c5", "g1f3", "e7e6", "d2d4", "c5d4", "f3d4", "g8f6", "b1c3", "b8c6",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "e7e6", "b1c3", "f8b4", "e2e3", "e8g8", "g1e2",
    ],
];

const SENTINEL_BACKRANK_LINES: &[&[&str]] = &[
    // White (2): Alapin Sicilian, Moscow Sicilian
    &[
        "e2e4", "c7c5", "c2c3", "d7d5", "e4d5", "d8d5", "d2d4", "g8f6", "g1f3", "e7e6",
    ],
    &[
        "e2e4", "c7c5", "g1f3", "d7d6", "f1b5", "c8d7", "b5d7", "d8d7", "e1g1", "b8c6",
    ],
    // Black (2): Tarrasch Defense, Scotch Classical
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "c7c5", "c4d5", "e6d5", "g1f3", "b8c6",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "f3d4", "f8c5", "c1e3", "d8f6",
    ],
];

const GM_TAL_LINES: &[&[&str]] = &[
    // White (2): Open Sicilian 6.Bg5, Ruy Lopez Mainline
    &[
        "e2e4", "c7c5", "g1f3", "d7d6", "d2d4", "c5d4", "f3d4", "g8f6", "b1c3", "a7a6", "c1g5",
        "e7e6", "f2f4",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5a4", "g8f6", "e1g1", "f8e7", "f1e1",
        "b7b5", "a4b3", "d7d6", "c2c3", "e8g8",
    ],
    // Black (2): Modern Benoni, Sicilian Scheveningen/Kan
    &[
        "d2d4", "g8f6", "c2c4", "c7c5", "d4d5", "e7e6", "b1c3", "e6d5", "c4d5", "d7d6", "e2e4",
        "g7g6",
    ],
    &[
        "e2e4", "c7c5", "g1f3", "e7e6", "d2d4", "c5d4", "f3d4", "a7a6", "b1c3", "d8c7",
    ],
];

const GM_FISCHER_LINES: &[&[&str]] = &[
    // White (2): Fischer-Sozin Sicilian, Ruy Lopez Exchange
    &[
        "e2e4", "c7c5", "g1f3", "d7d6", "d2d4", "c5d4", "f3d4", "g8f6", "b1c3", "b8c6", "f1c4",
        "e7e6", "c1e3",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5c6", "d7c6", "e1g1", "f7f6", "d2d4",
    ],
    // Black (2): Sicilian Najdorf, King's Indian Defense
    &[
        "e2e4", "c7c5", "g1f3", "d7d6", "d2d4", "c5d4", "f3d4", "g8f6", "b1c3", "a7a6", "f1e2",
        "e7e5",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "g7g6", "b1c3", "f8g7", "e2e4", "d7d6", "g1f3", "e8g8", "f1e2",
        "e7e5",
    ],
];

const GM_CAPABLANCA_LINES: &[&[&str]] = &[
    // White (2): QGD Orthodox, Ruy Lopez Classical
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "c1g5", "f8e7", "e2e3", "b8d7", "g1f3",
        "e8g8", "a1c1",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5a4", "g8f6", "e1g1", "f8e7", "f1e1",
        "b7b5", "a4b3", "d7d6", "c2c3",
    ],
    // Black (2): QGD Capablanca, Classical Ruy Lopez Defense
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "c1g5", "b8d7", "e2e3", "f8e7", "g1f3",
        "e8g8",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5a4", "g8f6", "e1g1", "f8e7", "f1e1",
        "b7b5", "a4b3", "e8g8",
    ],
];

const GM_KASPAROV_LINES: &[&[&str]] = &[
    // White (2): Kasparov Scotch Game, QGD Dynamic
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "f3d4", "g8f6", "d4c6", "b7c6", "e4e5",
        "d8e7", "d1e2",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "e7e6", "g1f3", "d7d5", "b1c3", "f8e7", "c1g5", "e8g8", "e2e3",
    ],
    // Black (2): Grunfeld Defense, Sicilian Najdorf
    &[
        "d2d4", "g8f6", "c2c4", "g7g6", "b1c3", "d7d5", "c4d5", "f6d5", "e2e4", "d5c3", "b2c3",
        "f8g7",
    ],
    &[
        "e2e4", "c7c5", "g1f3", "d7d6", "d2d4", "c5d4", "f3d4", "g8f6", "b1c3", "a7a6", "c1e3",
        "e7e5", "d4b3",
    ],
];

const GM_CARLSEN_LINES: &[&[&str]] = &[
    // White (2): Catalan, Ruy Lopez Anti-Marshall d3
    &[
        "d2d4", "g8f6", "c2c4", "e7e6", "g2g3", "d7d5", "f1g2", "f8e7", "g1f3", "e8g8", "e1g1",
        "d5c4",
    ],
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5a4", "g8f6", "e1g1", "f8e7", "d2d3",
        "b7b5", "a4b3", "d7d6",
    ],
    // Black (2): Sicilian Sveshnikov, Nimzo-Indian
    &[
        "e2e4", "c7c5", "g1f3", "b8c6", "d2d4", "c5d4", "f3d4", "g8f6", "b1c3", "e7e5", "d4b5",
        "d7d6",
    ],
    &[
        "d2d4", "g8f6", "c2c4", "e7e6", "b1c3", "f8b4", "d1c2", "e8g8", "a2a3", "b4c3", "c2c3",
    ],
];

/// Split point in `opening_lines_uci` between White lines (`..n`) and Black lines (`n..`).
fn white_line_count(persona_id: &str) -> usize {
    match persona_id {
        "toby_wayward" => 5,
        "pip_the_squire" => 5,
        "greta_scholar" => 5,
        "barnaby_weird" => 6,
        "zara_englund" => 4,
        "otto_rookie" => 4,
        "clara_club" => 5,
        "chef_fried_liver" => 3,
        "marco_london" => 4,
        "baron_vienna" => 4,
        "valkyrie_scandi" => 2,
        "inspector_caro" => 2,
        "dr_trompowsky" => 4,
        "elena_kid" => 2,
        "viktor_danish" => 4,
        "aria_stafford" => 2,
        "bram_blackmar" => 4,
        "nadia_benko" => 2,
        "merry_and_pippin" => 4,
        "sgt_icbm" => 5,
        "zorp_alien" => 5,
        "headless_horseman" => 4,
        "warden_rook" => 2,
        "duchess_pawns" => 2,
        "sir_knights" => 2,
        "sentinel_backrank" => 2,
        "tomas_ladder" => 2,
        "ivy_opposition" => 2,
        "gareth_skewer" => 2,
        "lyra_bishop" => 2,
        "cedric_fork" => 2,
        "gm_tal" => 2,
        "gm_fischer" => 2,
        "gm_capablanca" => 2,
        "gm_kasparov" => 2,
        "gm_carlsen" => 2,
        _ => 0,
    }
}

// ============================================================================
// Lower-Level Endgame Specialist Opening Lines (750-1450 Elo)
// ============================================================================

const TOMAS_LADDER_LINES: &[&[&str]] = &[
    // White: Exchange Ruy Lopez (early trades toward rook endgames)
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5c6", "d7c6",
    ],
    // White: Scotch Exchange (quick trades toward heavy-piece endings)
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "f3d4", "c6d4", "d1d4",
    ],
    // Black: Exchange French (symmetrical open e-file for rooks)
    &["e2e4", "e7e6", "d2d4", "d7d5", "e4d5", "e6d5"],
    // Black: Petroff Symmetrical (open e-file toward rook checkmates)
    &[
        "e2e4", "e7e5", "g1f3", "g8f6", "f3e5", "d7d6", "e5f3", "f6e4",
    ],
];

const IVY_OPPOSITION_LINES: &[&[&str]] = &[
    // White: Scotch Classical (clear center toward pawn endgames)
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "d2d4", "e5d4", "f3d4", "f8c5",
    ],
    // White: Four Knights Symmetrical (clean simplifications for king activity)
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "b1c3", "g8f6", "f1b5", "f8b4",
    ],
    // Black: Caro-Kann Exchange (symmetrical pawn structure)
    &["e2e4", "c7c6", "d2d4", "d7d5", "e4d5", "c6d5"],
    // Black: QGD Exchange (structured pawn endgame transitions)
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "c4d5", "e6d5",
    ],
];

const GARETH_SKEWER_LINES: &[&[&str]] = &[
    // White: QGD Exchange (half-open c-file rook activity)
    &[
        "d2d4", "d7d5", "c2c4", "e7e6", "b1c3", "g8f6", "c4d5", "e6d5",
    ],
    // White: London Setup (solid structure transitioning into rook files)
    &[
        "d2d4", "d7d5", "c1f4", "g8f6", "e2e3", "c7c5", "c2c3", "b8c6",
    ],
    // Black: Slav Exchange (open c-file skewers)
    &["d2d4", "d7d5", "c2c4", "c7c6", "c4d5", "c6d5"],
    // Black: Scandinavian Open Files (early central clearance for rooks)
    &[
        "e2e4", "d7d5", "e4d5", "d8d5", "b1c3", "d5a5", "d2d4", "g8f6",
    ],
];

const LYRA_BISHOP_LINES: &[&[&str]] = &[
    // White: Giuoco Pianissimo (preserving bishop pair on open diagonals)
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "c2c3", "g8f6",
    ],
    // White: Catalan Long Diagonal (fianchetto bishop endgame pressure)
    &[
        "d2d4", "g8f6", "c2c4", "e7e6", "g2g3", "d7d5", "f1g2", "f8e7",
    ],
    // Black: French Steinitz (color-complex bishop maneuvering)
    &[
        "e2e4", "e7e6", "d2d4", "d7d5", "b1c3", "g8f6", "e4e5", "f6d7",
    ],
    // Black: Nimzo-Indian (structural dark-square bishop imbalances)
    &[
        "d2d4", "g8f6", "c2c4", "e7e6", "b1c3", "f8b4", "e2e3", "e8g8",
    ],
];

const CEDRIC_FORK_LINES: &[&[&str]] = &[
    // White: Open Sicilian (central knight outposts)
    &[
        "e2e4", "c7c5", "g1f3", "d7d6", "d2d4", "c5d4", "f3d4", "g8f6",
    ],
    // White: Two Knights Game (knight tactics and outpost control)
    &[
        "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "b1c3", "f8c5",
    ],
    // Black: Berlin Defence (queenless knight endings)
    &["e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "g8f6"],
    // Black: Alekhine Defence (nimble knight jumps toward fork endings)
    &[
        "e2e4", "g8f6", "e4e5", "f6d5", "d2d4", "d7d6", "g1f3", "c8g4",
    ],
];

const PERSONAS: &[BotPersona] = &[
    // --- Beginner (600-900 Elo) ---
    BotPersona {
        id: "toby_wayward",
        name: "Toby the Wayward",
        title: "Novice",
        category: BotCategory::Beginner,
        elo: 600,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.20,
        early_queen_rate: 0.80,
        bio: "Overeager rookie who charges straight down the board with 2.Qh5, Scholar's Mate, and the Napoleon Attack. Perfect for drilling how to punish premature queen raids.",
        opening_tag: "Wayward Queen, Scholar's & Napoleon",
        preferred_course_ids: &[
            "chessreps-beginners-mistake-hvkkxgh",
            "chessreps-how-to-crush-the-early-queen-attacks-urywwsy",
            "chessreps-responding-to-weird-moves-7v3rr3i",
        ],
        opening_lines_uci: TOBY_WAYWARD_LINES,
    },
    BotPersona {
        id: "pip_the_squire",
        name: "Pip the Squire",
        title: "Novice",
        category: BotCategory::Beginner,
        elo: 650,
        style: BotStyle::Balanced,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.25,
        early_queen_rate: 0.72,
        bio: "Eager young squire who loves Scholar's Mate attempts, early queen sorties, Fried Liver raids, and cheeky Englund traps. Great for practicing punishing beginner tricks.",
        opening_tag: "Wayward Queen, Fried Liver & Beginner Traps",
        preferred_course_ids: &[
            "chessreps-beginners-mistake-hvkkxgh",
            "chessreps-how-to-crush-the-early-queen-attacks-urywwsy",
            "chessreps-fried-liver-attack",
            "chessreps-englund-gambit",
            "mistakes-white",
        ],
        opening_lines_uci: PIP_LINES,
    },
    BotPersona {
        id: "greta_scholar",
        name: "Greta Campfire",
        title: "Novice",
        category: BotCategory::Beginner,
        elo: 700,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.30,
        early_queen_rate: 0.65,
        bio: "Bold campfire adventurer who lights up f7 with Scholar's Mate, Wayward Queen sorties, and scorching Fried Liver attacks straight out of the opening.",
        opening_tag: "Scholar's Mate, Fried Liver & Early Queen",
        preferred_course_ids: &[
            "chessreps-beginners-mistake-hvkkxgh",
            "chessreps-fried-liver-attack",
            "chessreps-how-to-crush-the-early-queen-attacks-urywwsy",
        ],
        opening_lines_uci: GRETA_SCHOLAR_LINES,
    },
    BotPersona {
        id: "barnaby_weird",
        name: "Barnaby the Eccentric",
        title: "Offbeat",
        category: BotCategory::Beginner,
        elo: 800,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.35,
        early_queen_rate: 0.42,
        bio: "Refuses to read opening manuals. Mixes flank pawns, hypermodern knights, Englund traps, and surprise early queen sorties to test your opening principles.",
        opening_tag: "Weird Flanks, Englund & Offbeat Traps",
        preferred_course_ids: &[
            "chessreps-responding-to-weird-moves-7v3rr3i",
            "chessreps-nimzo-larsen-attack-u2c3b1k",
            "chessreps-alekhine-defense-7oqz7la",
            "chessreps-englund-gambit",
            "chessreps-how-to-crush-the-early-queen-attacks-urywwsy",
        ],
        opening_lines_uci: BARNABY_LINES,
    },
    BotPersona {
        id: "zara_englund",
        name: "Zara the Trickster",
        title: "Novice",
        category: BotCategory::Beginner,
        elo: 850,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.55,
        early_queen_rate: 0.35,
        bio: "Hooded street trickster who ambushes 1.d4 players with the Englund Gambit and springs Fried Liver and occasional Wayward Queen traps as White.",
        opening_tag: "Englund Gambit, Fried Liver & Street Traps",
        preferred_course_ids: &[
            "chessreps-englund-gambit",
            "chessreps-beginners-mistake-hvkkxgh",
            "mistakes-white",
            "chessreps-fried-liver-attack",
        ],
        opening_lines_uci: ZARA_ENGLUND_LINES,
    },
    BotPersona {
        id: "otto_rookie",
        name: "Otto the Town Guard",
        title: "Novice",
        category: BotCategory::Beginner,
        elo: 900,
        style: BotStyle::Balanced,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.15,
        early_queen_rate: 0.25,
        bio: "Friendly rookie guard learning sound Italian and London fundamentals—though he still occasionally gets impatient and launches an early queen raid.",
        opening_tag: "Italian, London & Rookie Fundamentals",
        preferred_course_ids: &[
            "chessreps-beginners-mistake-hvkkxgh",
            "mistakes-white",
            "chessreps-italian-game",
            "chessreps-london",
        ],
        opening_lines_uci: OTTO_ROOKIE_LINES,
    },
    // --- Club (950-1650 Elo) ---
    BotPersona {
        id: "clara_club",
        name: "Clara the Club Regular",
        title: "Club",
        category: BotCategory::Club,
        elo: 950,
        style: BotStyle::Balanced,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.20,
        early_queen_rate: 0.12,
        bio: "Your dependable Friday-night club rival. Plays principled Italian, London, and Scotch setups with occasional Fried Liver or Englund surprises—and only rarely tests an early Queen.",
        opening_tag: "Italian, London & Club Fundamentals",
        preferred_course_ids: &[
            "mistakes-white",
            "chessreps-italian-game",
            "chessreps-london",
            "chessreps-the-italian-game-oy2wyx0",
            "chessreps-fried-liver-attack",
            "chessreps-englund-gambit",
        ],
        opening_lines_uci: CLARA_LINES,
    },
    BotPersona {
        id: "chef_fried_liver",
        name: "Chef Lorenzo",
        title: "Club",
        category: BotCategory::Club,
        elo: 1300,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.55,
        early_queen_rate: 0.0,
        bio: "Serves sizzling f7 sacrifices straight from the pan. Loves the Fried Liver Attack as White and the razor-sharp Traxler Counterattack as Black.",
        opening_tag: "Fried Liver & Traxler",
        preferred_course_ids: &[
            "chessreps-fried-liver-attack",
            "chessreps-traxler-counterattack",
            "chessreps-max-lange-attack-k6gd51e",
            "chessreps-italian-game",
        ],
        opening_lines_uci: CHEF_FRIED_LIVER_LINES,
    },
    BotPersona {
        id: "marco_london",
        name: "Marco of London",
        title: "Club",
        category: BotCategory::Club,
        elo: 1300,
        style: BotStyle::Solid,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.20,
        early_queen_rate: 0.0,
        bio: "Dapper London fog strategist who builds rock-solid Bf4 pyramids, strikes suddenly with the Jobava London, and defends 1.d4 with the classical Queen's Gambit Declined.",
        opening_tag: "London System, Jobava & QGD",
        preferred_course_ids: &[
            "chessreps-london",
            "chessreps-jobava-london",
            "chessreps-queen-s-gambit-declined-2p2gmlm",
            "chessreps-counter-the-london-okmpc64",
        ],
        opening_lines_uci: MARCO_LONDON_LINES,
    },
    BotPersona {
        id: "baron_vienna",
        name: "Baron von Vienna",
        title: "Club",
        category: BotCategory::Club,
        elo: 1400,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.45,
        early_queen_rate: 0.0,
        bio: "Aristocratic tactician who wields the f4 lever with surgical flair. Punishes careless 1...e5 setups with the Vienna Gambit and Grand Prix attacks.",
        opening_tag: "Vienna Gambit & Grand Prix",
        preferred_course_ids: &[
            "chessreps-vienna-gambit",
            "chessreps-vienna-game",
            "chessreps-vienna-gambit-counter",
            "chessreps-king-s-gambit-clq5ljk",
        ],
        opening_lines_uci: BARON_VIENNA_LINES,
    },
    BotPersona {
        id: "valkyrie_scandi",
        name: "Freya the Valkyrie",
        title: "Club",
        category: BotCategory::Club,
        elo: 1450,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.30,
        early_queen_rate: 0.0,
        bio: "Fearless Nordic fighter who immediately challenges the center with 1...d5 and raids down the d-file with Qa5, Qd6, and rapid queenside castling.",
        opening_tag: "Scandinavian & Center Strikes",
        preferred_course_ids: &[
            "chessreps-scandinavian-defense",
            "chessreps-scandinavian-mieses-kotroc-lgu43ae",
            "chessreps-counter-the-scandinavian-main-lines-k6t92wr",
            "chessreps-center-game-g0iq3oh",
        ],
        opening_lines_uci: VALKYRIE_SCANDI_LINES,
    },
    BotPersona {
        id: "inspector_caro",
        name: "Inspector Caro",
        title: "Club",
        category: BotCategory::Club,
        elo: 1550,
        style: BotStyle::Solid,
        endgame_specialty: EndgameSpecialty::PawnEndgames,
        trap_affinity: 0.15,
        early_queen_rate: 0.0,
        bio: "Methodical detective who dismantles premature attacks with rock-solid pawn chains. Loves the Caro-Kann and steering into clean endgame structures.",
        opening_tag: "Caro-Kann & Solid Structures",
        preferred_course_ids: &[
            "chessreps-caro-kann",
            "chessreps-the-caro-kann-b0475m8",
            "chessreps-counter-the-caro-kann-qrhk82i",
            "chessreps-french-defense",
        ],
        opening_lines_uci: INSPECTOR_CARO_LINES,
    },
    BotPersona {
        id: "dr_trompowsky",
        name: "Dr. Trompowsky",
        title: "Club",
        category: BotCategory::Club,
        elo: 1650,
        style: BotStyle::Positional,
        endgame_specialty: EndgameSpecialty::BishopPair,
        trap_affinity: 0.30,
        early_queen_rate: 0.0,
        bio: "Cunning opening theorist who sidesteps heavy 1.d4 theory with 2.Bg5, doubling pawns and crafting asymmetrical dark-squared battlefields.",
        opening_tag: "Trompowsky & Jobava London",
        preferred_course_ids: &[
            "chessreps-trompowsky-attack-3oqin55",
            "chessreps-jobava-london",
            "chessreps-zukertort-p2xytmj",
            "chessreps-r-ti-w8mitdg",
        ],
        opening_lines_uci: DR_TROMPOWSKY_LINES,
    },
    BotPersona {
        id: "elena_kid",
        name: "Elena Dragonfire",
        title: "Club",
        category: BotCategory::Club,
        elo: 1650,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::BishopPair,
        trap_affinity: 0.45,
        early_queen_rate: 0.0,
        bio: "Fiery dark-gold strategist who coils a fianchetto dragon bishop on g7 before unleashing kingside storms in the King's Indian, Benoni, and Grand Prix Attack.",
        opening_tag: "King's Indian, Benoni & Grand Prix",
        preferred_course_ids: &[
            "chessreps-kings-indian-defense",
            "chessreps-king-s-indian-defence-a-practical-repertoire-for-black-pbfavmd",
            "chessreps-the-notorious-benoni-pqtfao2",
            "chessreps-grand-prix-against-the-sicilian-for-white-yqa6mnx",
        ],
        opening_lines_uci: ELENA_KID_LINES,
    },
    // --- Gambits & Traps (1050-1550 Elo) ---
    BotPersona {
        id: "viktor_danish",
        name: "Captain Viktor",
        title: "Gambit",
        category: BotCategory::GambitsAndTraps,
        elo: 1050,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.85,
        early_queen_rate: 0.0,
        bio: "Fearless Norse sea captain who hurls two pawns overboard in the Danish Gambit to unleash twin bishop broadsides alongside the Goring and King's Gambits.",
        opening_tag: "Danish, Goring & King's Gambits",
        preferred_course_ids: &[
            "chessreps-g-ring-gambit-4esye5e",
            "chessreps-king-s-gambit-clq5ljk",
            "chessreps-center-game-g0iq3oh",
            "chessreps-scotch-gambit",
        ],
        opening_lines_uci: VIKTOR_DANISH_LINES,
    },
    BotPersona {
        id: "aria_stafford",
        name: "Aria Nightblade",
        title: "Gambit",
        category: BotCategory::GambitsAndTraps,
        elo: 1100,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.92,
        early_queen_rate: 0.0,
        bio: "Shadow-cloaked assassin who lures greedy knights to c6 in the venomous Stafford Gambit, backed up by the Englund and Rousseau Gambits.",
        opening_tag: "Stafford, Englund & Rousseau Gambits",
        preferred_course_ids: &[
            "chessreps-englund-gambit",
            "chessreps-petroff-black-dox49b3",
            "chessreps-counter-1-e4-with-1-e5-f5b9r1s",
            "chessreps-traxler-counterattack",
        ],
        opening_lines_uci: ARIA_STAFFORD_LINES,
    },
    BotPersona {
        id: "bram_blackmar",
        name: "Bram Ironspark",
        title: "Gambit",
        category: BotCategory::GambitsAndTraps,
        elo: 1150,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.88,
        early_queen_rate: 0.0,
        bio: "Steampunk brass cannonier who blasts open the f-file with the Blackmar-Diemer Gambit, fires Smith-Morra salvos vs the Sicilian, and answers 1.d4 with the Albin.",
        opening_tag: "Blackmar-Diemer, Smith-Morra & Albin",
        preferred_course_ids: &[
            "chessreps-smith-morra-gambit-uslq0jk",
            "chessreps-albin-countergambit",
            "chessreps-1-d4-sa99p9n",
            "chessreps-center-game-g0iq3oh",
        ],
        opening_lines_uci: BRAM_BLACKMAR_LINES,
    },
    BotPersona {
        id: "nadia_benko",
        name: "Nadia Windraider",
        title: "Gambit",
        category: BotCategory::GambitsAndTraps,
        elo: 1200,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.85,
        early_queen_rate: 0.0,
        bio: "Swift desert wing-raider who sacrifices the b-pawn for relentless a- and b-file pressure in the Benko Gambit, paired with the Crazy Budapest and Sicilian Kan.",
        opening_tag: "Benko, Budapest & Sicilian Kan",
        preferred_course_ids: &[
            "chessreps-crazy-budapest-gambit-77jml9r",
            "chessreps-sicilian-kan-pq1h9rk",
            "chessreps-benoni-9k22in4",
            "chessreps-the-notorious-benoni-pqtfao2",
        ],
        opening_lines_uci: NADIA_BENKO_LINES,
    },
    BotPersona {
        id: "merry_and_pippin",
        name: "Merry & Pippin",
        title: "Tricksters",
        category: BotCategory::GambitsAndTraps,
        elo: 1350,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.95,
        early_queen_rate: 0.0,
        bio: "Two mischievous halflings who never met a gambit they wouldn't play — and definitely expect second breakfast! Englund, Stafford, Budapest, Evans, and Traxler fireworks.",
        opening_tag: "Englund, Stafford, Budapest & Evans",
        preferred_course_ids: &[
            "chessreps-englund-gambit",
            "chessreps-crazy-budapest-gambit-77jml9r",
            "chessreps-evans-gambit-5vc5wf5",
            "chessreps-king-s-gambit-clq5ljk",
            "chessreps-traxler-counterattack",
            "chessreps-smith-morra-gambit-uslq0jk",
        ],
        opening_lines_uci: MERRY_AND_PIPPIN_LINES,
    },
    BotPersona {
        id: "sgt_icbm",
        name: "Sgt. ICBM",
        title: "Gambit",
        category: BotCategory::GambitsAndTraps,
        elo: 1450,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.95,
        early_queen_rate: 0.0,
        bio: "Locks onto enemy queens with Intercontinental Ballistic Missile precision! Masters the infamous Tennison / ICBM Gambit trap and sharp tactical launches.",
        opening_tag: "ICBM / Tennison & Goring Gambits",
        preferred_course_ids: &[
            "chessreps-interconentional-ballistic-missile-icbm-tennison-gambitit-o6zdr0w",
            "chessreps-g-ring-gambit-4esye5e",
            "chessreps-counter-the-scandinavian-r2kdra7",
        ],
        opening_lines_uci: SGT_ICBM_LINES,
    },
    BotPersona {
        id: "zorp_alien",
        name: "Commander Zorp",
        title: "Gambit",
        category: BotCategory::GambitsAndTraps,
        elo: 1500,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.95,
        early_queen_rate: 0.0,
        bio: "Extraterrestrial tactician famous for beaming knights straight onto f7! Specializes in the Alien Gambit against the Caro-Kann and cosmic Martian pawn storms.",
        opening_tag: "Alien Gambit & Martian Attacks",
        preferred_course_ids: &[
            "chessreps-alien-gambit-qphvz12",
            "chessreps-counter-the-caro-kann-qrhk82i",
            "chessreps-grand-prix-against-the-sicilian-for-white-yqa6mnx",
        ],
        opening_lines_uci: ZORP_ALIEN_LINES,
    },
    BotPersona {
        id: "headless_horseman",
        name: "The Headless Horseman",
        title: "Gambit",
        category: BotCategory::GambitsAndTraps,
        elo: 1550,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.90,
        early_queen_rate: 0.0,
        bio: "Gallops straight through the center by sacrificing a whole knight on move 4! Rides the terrifying Halloween Gambit and relentless pawn steamrollers.",
        opening_tag: "Halloween Gambit & Spectral Sacs",
        preferred_course_ids: &[
            "chessreps-four-knights-4-a3-wdfinhr",
            "chessreps-spanish-four-knights-essentials-and-tricks-id7nbvs",
            "chessreps-scotch-gambit",
            "chessreps-crazy-budapest-gambit-77jml9r",
        ],
        opening_lines_uci: HEADLESS_HORSEMAN_LINES,
    },
    // --- Endgame Specialists (750-1900 Elo) ---
    BotPersona {
        id: "tomas_ladder",
        name: "Tomas the Ladder Mason",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 750,
        style: BotStyle::Solid,
        endgame_specialty: EndgameSpecialty::RookActivity,
        trap_affinity: 0.10,
        early_queen_rate: 0.0,
        bio: "A patient beginner who has read exactly one book, and it was about rooks. Tomas swaps on open files, trades queens early, and loves two-rook ladder mates.",
        opening_tag: "Rook Ladders & Exchange Lines",
        preferred_course_ids: &[
            "chessreps-ruy-lopez",
            "chessreps-french-defense",
            "chessreps-beginners-mistake-hvkkxgh",
        ],
        opening_lines_uci: TOMAS_LADDER_LINES,
    },
    BotPersona {
        id: "ivy_opposition",
        name: "Ivy the Pawn Shepherd",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 950,
        style: BotStyle::Positional,
        endgame_specialty: EndgameSpecialty::PawnEndgames,
        trap_affinity: 0.10,
        early_queen_rate: 0.0,
        bio: "A junior coach who believes every game is secretly a pawn ending. Ivy steers into symmetrical structures, counts tempi, and marches passed pawns forward.",
        opening_tag: "Pawn Races & King Opposition",
        preferred_course_ids: &[
            "chessreps-scotch-game",
            "chessreps-caro-kann",
            "chessreps-beginners-mistake-hvkkxgh",
        ],
        opening_lines_uci: IVY_OPPOSITION_LINES,
    },
    BotPersona {
        id: "gareth_skewer",
        name: "Gareth the Rook Runner",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 1150,
        style: BotStyle::Balanced,
        endgame_specialty: EndgameSpecialty::RookActivity,
        trap_affinity: 0.25,
        early_queen_rate: 0.0,
        bio: "An ex-club player who trusts rooks more than people. Gareth opens the c-file early and hunts rook skewers and passed-pawn cutoffs in simplified endings.",
        opening_tag: "Half-Open Files & Rook Skewers",
        preferred_course_ids: &[
            "chessreps-queen-s-gambit-declined-2p2gmlm",
            "chessreps-1-d4-sa99p9n",
            "chessreps-london",
        ],
        opening_lines_uci: GARETH_SKEWER_LINES,
    },
    BotPersona {
        id: "lyra_bishop",
        name: "Lyra the Diagonal Archer",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 1300,
        style: BotStyle::Positional,
        endgame_specialty: EndgameSpecialty::BishopPair,
        trap_affinity: 0.20,
        early_queen_rate: 0.0,
        bio: "A positional archer who refuses to give up a bishop without a fight. Lyra preserves both bishops into the ending and slices across open long diagonals.",
        opening_tag: "Bishop Pair & Long Diagonals",
        preferred_course_ids: &[
            "chessreps-italian-game",
            "chessreps-french-defense",
            "chessreps-catalan-ykunmhb",
        ],
        opening_lines_uci: LYRA_BISHOP_LINES,
    },
    BotPersona {
        id: "cedric_fork",
        name: "Cedric the Silver Spur",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 1450,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::KnightForks,
        trap_affinity: 0.35,
        early_queen_rate: 0.0,
        bio: "A tactician who truly wakes up when a knight reaches the fifth rank. Cedric centralises his cavalry early and steers toward tricky knight-fork endgames.",
        opening_tag: "Open Sicilian, Berlin & Knight Forks",
        preferred_course_ids: &[
            "chessreps-ruy-lopez",
            "chessreps-sicilian-four-knights-s12taou",
            "chessreps-spanish-four-knights-essentials-and-tricks-id7nbvs",
        ],
        opening_lines_uci: CEDRIC_FORK_LINES,
    },
    BotPersona {
        id: "warden_rook",
        name: "Warden Rook",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 1750,
        style: BotStyle::Positional,
        endgame_specialty: EndgameSpecialty::RookActivity,
        trap_affinity: 0.10,
        early_queen_rate: 0.0,
        bio: "Master of Lucena bridges, Philidor holds, and active rooks on the 7th rank. Trades smoothly toward rook endgames where he plays far above his rating.",
        opening_tag: "Rook Endgames & 7th Rank",
        preferred_course_ids: &[
            "chessreps-queen-s-gambit-declined-2p2gmlm",
            "chessreps-petroff-black-dox49b3",
            "chessreps-catalan-ykunmhb",
        ],
        opening_lines_uci: WARDEN_ROOK_LINES,
    },
    BotPersona {
        id: "duchess_pawns",
        name: "Duchess Isolani",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 1800,
        style: BotStyle::Positional,
        endgame_specialty: EndgameSpecialty::PawnEndgames,
        trap_affinity: 0.10,
        early_queen_rate: 0.0,
        bio: "Calculates opposition, key squares, and outside passed pawns with crystal precision. Relentlessly simplifies into king-and-pawn endgames.",
        opening_tag: "Pawn Endgames & Opposition",
        preferred_course_ids: &[
            "chessreps-queen-s-gambit-accepted-49rc591",
            "chessreps-caro-kann",
            "chessreps-english-botvinnik-e4mibq0",
        ],
        opening_lines_uci: DUCHESS_PAWNS_LINES,
    },
    BotPersona {
        id: "sir_knights",
        name: "Sir Gallant",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 1850,
        style: BotStyle::Balanced,
        endgame_specialty: EndgameSpecialty::KnightForks,
        trap_affinity: 0.35,
        early_queen_rate: 0.0,
        bio: "Builds monstrous protected knight outposts on d5 and f5, springing deadly royal forks in closed minor-piece endgames.",
        opening_tag: "Knight Outposts & Fork Tactics",
        preferred_course_ids: &[
            "chessreps-spanish-four-knights-mastery-xowyvnj",
            "chessreps-sicilian-four-knights-s12taou",
            "chessreps-counter-the-french-6k7q6nz",
        ],
        opening_lines_uci: SIR_KNIGHTS_LINES,
    },
    BotPersona {
        id: "sentinel_backrank",
        name: "The Back-Rank Sentinel",
        title: "Endgame",
        category: BotCategory::EndgameSpecialist,
        elo: 1900,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::BackRankAndQueens,
        trap_affinity: 0.40,
        early_queen_rate: 0.0,
        bio: "Punishes every missing luft square with ruthless back-rank invasions and surgical queen-endgame checking geometry.",
        opening_tag: "Queen Endgames & Back-Rank Mates",
        preferred_course_ids: &[
            "chessreps-moscow-variation-5f6uvx4",
            "chessreps-alapin-sicilian",
            "chessreps-tarrasch-defense-29n4h5t",
        ],
        opening_lines_uci: SENTINEL_BACKRANK_LINES,
    },
    // --- Grandmasters (2400-2600 Elo) ---
    BotPersona {
        id: "gm_tal",
        name: "Mikhail Tal",
        title: "GM",
        category: BotCategory::Grandmaster,
        elo: 2400,
        style: BotStyle::Tricky,
        endgame_specialty: EndgameSpecialty::None,
        trap_affinity: 0.90,
        early_queen_rate: 0.0,
        bio: "The Magician from Riga. Conjures intuitive piece sacrifices, open-file king hunts, and chaotic tactical labyrinths where only the fearless survive.",
        opening_tag: "Sicilian Sacrifices & Modern Benoni",
        preferred_course_ids: &[
            "chessreps-the-notorious-benoni-pqtfao2",
            "chessreps-benoni-9k22in4",
            "chessreps-king-s-gambit-clq5ljk",
            "chessreps-ruy-lopez",
        ],
        opening_lines_uci: GM_TAL_LINES,
    },
    BotPersona {
        id: "gm_capablanca",
        name: "Jose Raul Capablanca",
        title: "GM",
        category: BotCategory::Grandmaster,
        elo: 2450,
        style: BotStyle::Positional,
        endgame_specialty: EndgameSpecialty::RookActivity,
        trap_affinity: 0.10,
        early_queen_rate: 0.0,
        bio: "The Human Chess Machine. Effortless clarity, harmonious piece coordination, and textbook rook-and-pawn endgame technique.",
        opening_tag: "QGD, Ruy Lopez & Crystal Endgames",
        preferred_course_ids: &[
            "chessreps-queen-s-gambit-declined-2p2gmlm",
            "chessreps-ruy-lopez",
            "chessreps-catalan-ykunmhb",
        ],
        opening_lines_uci: GM_CAPABLANCA_LINES,
    },
    BotPersona {
        id: "gm_fischer",
        name: "Bobby Fischer",
        title: "GM",
        category: BotCategory::Grandmaster,
        elo: 2500,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::BishopPair,
        trap_affinity: 0.45,
        early_queen_rate: 0.0,
        bio: "Best by test: 1.e4! Uncompromising tactical clarity, lethal Sozin and Ruy Lopez attacks as White, and razor-sharp Najdorf and King's Indian counterattacks as Black.",
        opening_tag: "1.e4, Najdorf & King's Indian",
        preferred_course_ids: &[
            "chessreps-ruy-lopez",
            "chessreps-kings-indian-defense",
            "chessreps-king-s-indian-defence-a-practical-repertoire-for-black-pbfavmd",
        ],
        opening_lines_uci: GM_FISCHER_LINES,
    },
    BotPersona {
        id: "gm_kasparov",
        name: "Garry Kasparov",
        title: "GM",
        category: BotCategory::Grandmaster,
        elo: 2550,
        style: BotStyle::Aggressive,
        endgame_specialty: EndgameSpecialty::BackRankAndQueens,
        trap_affinity: 0.60,
        early_queen_rate: 0.0,
        bio: "Relentless dynamic energy and deep opening preparation. Champions the Scotch, Grunfeld, and Najdorf, fighting for the initiative on every move.",
        opening_tag: "Scotch, Grunfeld & Najdorf",
        preferred_course_ids: &[
            "chessreps-scotch-game",
            "chessreps-grunfeld-defence-for-black-56bwc8z",
            "chessreps-kings-indian-defense",
            "chessreps-english-botvinnik-e4mibq0",
        ],
        opening_lines_uci: GM_KASPAROV_LINES,
    },
    BotPersona {
        id: "gm_carlsen",
        name: "Magnus Carlsen",
        title: "GM",
        category: BotCategory::Grandmaster,
        elo: 2600,
        style: BotStyle::Positional,
        endgame_specialty: EndgameSpecialty::PawnEndgames,
        trap_affinity: 0.25,
        early_queen_rate: 0.0,
        bio: "Universal modern world champion who sidesteps sterile draws, builds subtle long-term pressure in any structure, and grinds technical endgames to perfection.",
        opening_tag: "Catalan, Anti-Marshall & Sveshnikov",
        preferred_course_ids: &[
            "chessreps-catalan-ykunmhb",
            "chessreps-ruy-lopez",
            "chessreps-sicilian-kan-pq1h9rk",
            "chessreps-r-ti-w8mitdg",
        ],
        opening_lines_uci: GM_CARLSEN_LINES,
    },
];

/// Return the full static catalog of all 31 themed bot personas.
pub fn all_personas() -> &'static [BotPersona] {
    PERSONAS
}

/// Look up a bot persona by its stable identifier (case-insensitive, trimmed).
pub fn find_persona(id: &str) -> Option<&'static BotPersona> {
    let needle = id.trim();
    if needle.is_empty() {
        return None;
    }
    PERSONAS.iter().find(|p| p.id.eq_ignore_ascii_case(needle))
}

/// Normalize a `Chess` position to its 4-field FEN key (board, turn, castling, ep).
fn position_key_4(pos: &Chess) -> String {
    let fen = Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string();
    fen.split_whitespace().take(4).collect::<Vec<_>>().join(" ")
}

/// Collect legal next UCI moves from `lines` matching `moves_uci` by exact prefix.
fn collect_prefix_matches(
    lines: &[&[&'static str]],
    pos: &Chess,
    moves_uci: &[String],
) -> Vec<(&'static str, f64)> {
    let ply = moves_uci.len();
    let mut counts: Vec<(&'static str, f64)> = Vec::new();

    for &line in lines {
        if line.len() <= ply {
            continue;
        }
        let prefix_matches = line[..ply]
            .iter()
            .zip(moves_uci.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b.trim()));
        if !prefix_matches {
            continue;
        }
        let next_uci = line[ply];
        let Ok(parsed) = next_uci.parse::<Uci>() else {
            continue;
        };
        if parsed.to_move(pos).is_err() {
            continue;
        }
        if let Some((_, weight)) = counts.iter_mut().find(|(u, _)| *u == next_uci) {
            *weight += 1.0;
        } else {
            counts.push((next_uci, 1.0));
        }
    }

    counts
}

/// Collect legal next UCI moves from `lines` reaching the same 4-field FEN position as `pos`
/// (handles transpositions such as `1.e4 d5 2.Nf3` vs `1.Nf3 d5 2.e4`).
fn collect_transposition_matches(
    lines: &[&[&'static str]],
    pos: &Chess,
) -> Vec<(&'static str, f64)> {
    let target_key = position_key_4(pos);
    let mut counts: Vec<(&'static str, f64)> = Vec::new();

    for &line in lines {
        let mut cursor = Chess::default();
        for (idx, &uci_str) in line.iter().enumerate() {
            if position_key_4(&cursor) == target_key {
                if let Ok(parsed) = uci_str.parse::<Uci>() {
                    if parsed.to_move(pos).is_ok() {
                        if let Some((_, weight)) = counts.iter_mut().find(|(u, _)| *u == uci_str) {
                            *weight += 1.0;
                        } else {
                            counts.push((uci_str, 1.0));
                        }
                    }
                }
                break;
            }
            if idx + 1 >= line.len() {
                break;
            }
            let Ok(parsed) = uci_str.parse::<Uci>() else {
                break;
            };
            let Ok(mv) = parsed.to_move(&cursor) else {
                break;
            };
            cursor.play_unchecked(&mv);
        }
    }

    counts
}

/// Returns `true` if `uci_str` represents an amateur early queen attack move
/// (Wayward Queen, Scholar's Mate, Napoleon Attack, or premature queen sortie
/// within the first 6 plies).
pub fn is_early_queen_attack_move(pos: &Chess, uci_str: &str, ply: usize) -> bool {
    if ply > 6 {
        return false;
    }
    let u = uci_str.trim();
    matches!(
        (pos.turn(), u),
        (
            Color::White,
            "d1h5" | "d1f3" | "d1g4" | "h5f3" | "h5e5" | "h5f7" | "f3f7"
        ) | (Color::Black, "d8h4" | "d8f6" | "d8g5")
    )
}

/// Select a legal signature opening book move for `persona` at `pos`, matching `moves_uci`
/// by exact prefix first and falling back to 4-field FEN transposition matching.
///
/// Prioritizes the persona's White lines when it is White's turn and Black lines when it
/// is Black's turn so opening move 1 always reflects the persona's true color repertoire.
/// Weights amateur early queen sorties according to `persona.early_queen_rate`.
pub fn persona_book_move(
    persona: &BotPersona,
    pos: &Chess,
    moves_uci: &[String],
    seed: u64,
) -> Option<String> {
    let all_lines = persona.opening_lines_uci;
    if all_lines.is_empty() {
        return None;
    }

    let split = white_line_count(persona.id).min(all_lines.len());
    let primary_lines: &[&[&str]] = if split > 0 && split < all_lines.len() {
        match pos.turn() {
            Color::White => &all_lines[..split],
            Color::Black => &all_lines[split..],
        }
    } else {
        all_lines
    };

    // 1. Exact prefix match in side-specific repertoire.
    let mut candidates = collect_prefix_matches(primary_lines, pos, moves_uci);

    // 2. Transposition match in side-specific repertoire.
    if candidates.is_empty() {
        candidates = collect_transposition_matches(primary_lines, pos);
    }

    // 3. Deeper in the opening (>= 2 plies), allow cross-side transposition fallback
    //    without polluting ply-0/ply-1 first-move choices.
    if candidates.is_empty() && moves_uci.len() >= 2 && primary_lines.len() < all_lines.len() {
        candidates = collect_prefix_matches(all_lines, pos, moves_uci);
        if candidates.is_empty() {
            candidates = collect_transposition_matches(all_lines, pos);
        }
    }

    if candidates.is_empty() {
        return None;
    }

    // Scale amateur early queen sortie weights by `persona.early_queen_rate`.
    let ply = moves_uci.len();
    let rate = persona.early_queen_rate.clamp(0.0, 1.0);
    let has_early_queen = candidates
        .iter()
        .any(|(uci, _)| is_early_queen_attack_move(pos, uci, ply));
    let has_non_queen = candidates
        .iter()
        .any(|(uci, _)| !is_early_queen_attack_move(pos, uci, ply));

    if has_early_queen && has_non_queen {
        if rate <= 0.0 {
            candidates.retain(|(uci, _)| !is_early_queen_attack_move(pos, uci, ply));
        } else {
            let eq_sum: f64 = candidates
                .iter()
                .filter(|(uci, _)| is_early_queen_attack_move(pos, uci, ply))
                .map(|(_, w)| *w)
                .sum();
            let non_sum: f64 = candidates
                .iter()
                .filter(|(uci, _)| !is_early_queen_attack_move(pos, uci, ply))
                .map(|(_, w)| *w)
                .sum();
            if eq_sum > 0.0 && non_sum > 0.0 {
                for (uci, w) in &mut candidates {
                    if is_early_queen_attack_move(pos, uci, ply) {
                        *w = (*w / eq_sum) * rate;
                    } else {
                        *w = (*w / non_sum) * (1.0 - rate);
                    }
                }
            }
        }
    } else if has_early_queen && !has_non_queen && rate <= 0.0 {
        return None;
    }

    if candidates.is_empty() {
        return None;
    }

    let weights: Vec<f64> = candidates.iter().map(|(_, w)| *w).collect();
    let idx = weighted_pick_index(&weights, seed)?;
    candidates.get(idx).map(|(uci, _)| (*uci).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replay_moves(moves: &[&str]) -> (Chess, Vec<String>) {
        let mut pos = Chess::default();
        let mut hist = Vec::with_capacity(moves.len());
        for &uci_str in moves {
            let mv = uci_str
                .parse::<Uci>()
                .unwrap_or_else(|e| panic!("invalid UCI syntax {uci_str:?}: {e}"))
                .to_move(&pos)
                .unwrap_or_else(|e| panic!("illegal move {uci_str:?} after {hist:?}: {e}"));
            pos.play_unchecked(&mv);
            hist.push(uci_str.to_string());
        }
        (pos, hist)
    }

    #[test]
    fn find_persona_resolves_all_31_ids() {
        let expected_ids = [
            "toby_wayward",
            "pip_the_squire",
            "greta_scholar",
            "barnaby_weird",
            "zara_englund",
            "otto_rookie",
            "clara_club",
            "chef_fried_liver",
            "marco_london",
            "baron_vienna",
            "valkyrie_scandi",
            "inspector_caro",
            "dr_trompowsky",
            "elena_kid",
            "viktor_danish",
            "aria_stafford",
            "bram_blackmar",
            "nadia_benko",
            "merry_and_pippin",
            "sgt_icbm",
            "zorp_alien",
            "headless_horseman",
            "tomas_ladder",
            "ivy_opposition",
            "gareth_skewer",
            "lyra_bishop",
            "cedric_fork",
            "warden_rook",
            "duchess_pawns",
            "sir_knights",
            "sentinel_backrank",
            "gm_tal",
            "gm_capablanca",
            "gm_fischer",
            "gm_kasparov",
            "gm_carlsen",
        ];

        assert_eq!(all_personas().len(), 36);
        assert_eq!(expected_ids.len(), 36);

        for id in expected_ids {
            let p = find_persona(id).unwrap_or_else(|| panic!("missing persona {id}"));
            assert_eq!(p.id, id);
            assert!(!p.name.is_empty());
            assert!(!p.title.is_empty());
            assert!(!p.bio.is_empty());
            assert!(!p.opening_tag.is_empty());
            assert!(!p.preferred_course_ids.is_empty());
            assert!(
                (0.0..=1.0).contains(&p.trap_affinity),
                "{id} trap_affinity out of 0..=1"
            );
            assert!(
                (0.0..=1.0).contains(&p.early_queen_rate),
                "{id} early_queen_rate out of 0..=1"
            );
            assert!(
                (600..=2600).contains(&p.elo),
                "{id} elo {} out of 600..=2600",
                p.elo
            );
            // Case-insensitive lookup works too.
            assert_eq!(find_persona(&id.to_uppercase()).map(|x| x.id), Some(id));
        }

        assert!(find_persona("nonexistent_bot").is_none());
        assert!(find_persona("   ").is_none());
    }

    #[test]
    fn early_queen_rates_strictly_decrease_from_600_to_1000_plus() {
        let ladder = [
            ("toby_wayward", 600u32),
            ("pip_the_squire", 650),
            ("greta_scholar", 700),
            ("barnaby_weird", 800),
            ("zara_englund", 850),
            ("otto_rookie", 900),
            ("clara_club", 950),
        ];

        let mut prev_rate = 1.1f64;
        for (id, expected_elo) in ladder {
            let p = find_persona(id).unwrap_or_else(|| panic!("missing {id}"));
            assert_eq!(p.elo, expected_elo, "{id} expected elo {expected_elo}");
            assert!(
                p.early_queen_rate > 0.0 && p.early_queen_rate < prev_rate,
                "{id} (elo {}) early_queen_rate {} should be strictly less than previous {}",
                p.elo,
                p.early_queen_rate,
                prev_rate
            );
            assert!(p.plays_early_queen_attacks());
            prev_rate = p.early_queen_rate;
        }

        // 600-750 frequent (>= 0.60), 800-900 moderate (0.20..0.55), 950 rare (<= 0.15)
        assert!(find_persona("toby_wayward").unwrap().early_queen_rate >= 0.70);
        assert!(find_persona("greta_scholar").unwrap().early_queen_rate >= 0.60);
        assert!(find_persona("clara_club").unwrap().early_queen_rate <= 0.15);

        // Every bot rated 1050+ / 1100+ must have early_queen_rate == 0.0
        for p in all_personas() {
            if p.elo >= 1050 {
                assert_eq!(
                    p.early_queen_rate, 0.0,
                    "{} (elo {}) must not play amateur early queen attacks",
                    p.id, p.elo
                );
                assert!(!p.plays_early_queen_attacks());
            }
        }

        // Empirical sampling at 1.e4 e5: Toby (600) launches early queen far more often than Clara (950)
        let (pos, hist) = replay_moves(&["e2e4", "e7e5"]);
        let toby = find_persona("toby_wayward").unwrap();
        let clara = find_persona("clara_club").unwrap();
        let mut toby_eq = 0usize;
        let mut clara_eq = 0usize;
        for seed in 1..=200u64 {
            if let Some(mv) = persona_book_move(toby, &pos, &hist, seed) {
                if is_early_queen_attack_move(&pos, &mv, hist.len()) {
                    toby_eq += 1;
                }
            }
            if let Some(mv) = persona_book_move(clara, &pos, &hist, seed) {
                if is_early_queen_attack_move(&pos, &mv, hist.len()) {
                    clara_eq += 1;
                }
            }
        }
        assert!(
            toby_eq > clara_eq * 3,
            "expected Toby early-queen frequency ({toby_eq}/200) >> Clara ({clara_eq}/200)"
        );
    }

    #[test]
    fn new_roster_bots_play_authentic_signature_openings() {
        // Viktor Danish: 1.e4 e5 2.d4 exd4 -> 3.c3 (Danish Gambit)
        let viktor = find_persona("viktor_danish").expect("viktor_danish");
        let (pos, hist) = replay_moves(&["e2e4", "e7e5", "d2d4", "e5d4"]);
        assert_eq!(
            persona_book_move(viktor, &pos, &hist, 1).as_deref(),
            Some("c2c3")
        );

        // Aria Stafford: 1.e4 e5 2.Nf3 Nf6 3.Nxe5 -> 3...Nc6 (Stafford Gambit)
        let aria = find_persona("aria_stafford").expect("aria_stafford");
        let (pos, hist) = replay_moves(&["e2e4", "e7e5", "g1f3", "g8f6", "f3e5"]);
        assert_eq!(
            persona_book_move(aria, &pos, &hist, 1).as_deref(),
            Some("b8c6")
        );

        // Bram Blackmar: 1.d4 d5 2.e4 dxe4 3.Nc3 Nf6 -> 4.f3 (Blackmar-Diemer Gambit)
        let bram = find_persona("bram_blackmar").expect("bram_blackmar");
        let (pos, hist) = replay_moves(&["d2d4", "d7d5", "e2e4", "d5e4", "b1c3", "g8f6"]);
        assert_eq!(
            persona_book_move(bram, &pos, &hist, 1).as_deref(),
            Some("f2f3")
        );

        // Nadia Benko: 1.d4 Nf6 2.c4 c5 3.d5 -> 3...b5 (Benko Gambit)
        let nadia = find_persona("nadia_benko").expect("nadia_benko");
        let (pos, hist) = replay_moves(&["d2d4", "g8f6", "c2c4", "c7c5", "d4d5"]);
        assert_eq!(
            persona_book_move(nadia, &pos, &hist, 1).as_deref(),
            Some("b7b5")
        );

        // Marco London: 1.d4 d5 -> 2.Bf4 or 2.Nc3 (London / Jobava London)
        let marco = find_persona("marco_london").expect("marco_london");
        let (pos, hist) = replay_moves(&["d2d4", "d7d5"]);
        let mv = persona_book_move(marco, &pos, &hist, 1).expect("Marco reply");
        assert!(matches!(mv.as_str(), "c1f4" | "b1c3"));

        // Elena KID: 1.d4 Nf6 2.c4 g6 3.Nc3 -> 3...Bg7 (King's Indian Defense)
        let elena = find_persona("elena_kid").expect("elena_kid");
        let (pos, hist) = replay_moves(&["d2d4", "g8f6", "c2c4", "g7g6", "b1c3"]);
        assert_eq!(
            persona_book_move(elena, &pos, &hist, 1).as_deref(),
            Some("f8g7")
        );

        // Zara Englund: 1.d4 -> 1...e5 (Englund Gambit)
        let zara = find_persona("zara_englund").expect("zara_englund");
        let (pos, hist) = replay_moves(&["d2d4"]);
        assert_eq!(
            persona_book_move(zara, &pos, &hist, 1).as_deref(),
            Some("e7e5")
        );
    }

    #[test]
    fn every_uci_move_in_every_persona_opening_line_is_legal() {
        for persona in all_personas() {
            assert!(
                persona.opening_lines_uci.len() >= 4,
                "{} should have multiple opening lines",
                persona.id
            );
            let split = white_line_count(persona.id);
            assert!(
                split > 0 && split < persona.opening_lines_uci.len(),
                "{} must define both White and Black repertoire lines (split={split}, total={})",
                persona.id,
                persona.opening_lines_uci.len()
            );

            for (line_idx, &line) in persona.opening_lines_uci.iter().enumerate() {
                assert!(
                    line.len() >= 4,
                    "{} line #{line_idx} is too short",
                    persona.id
                );
                let mut pos = Chess::default();
                for (ply, &uci_str) in line.iter().enumerate() {
                    let parsed = uci_str.parse::<Uci>().unwrap_or_else(|e| {
                        panic!(
                            "{} line #{line_idx} ply {ply} invalid UCI {uci_str:?}: {e}",
                            persona.id
                        )
                    });
                    let mv = parsed.to_move(&pos).unwrap_or_else(|e| {
                        panic!(
                            "{} line #{line_idx} ply {ply} illegal move {uci_str:?} (prefix {:?}): {e}",
                            persona.id,
                            &line[..ply]
                        )
                    });
                    pos.play_unchecked(&mv);
                }
            }
        }
    }

    #[test]
    fn alien_gambit_signature_sequence_triggers_for_zorp() {
        let zorp = find_persona("zorp_alien").expect("zorp_alien");
        // 1.e4 c6 2.d4 d5 3.Nc3 dxe4 4.Nxe4 Nf6 5.Ng5 h6 -> 6.Nxf7!!
        let (pos, hist) = replay_moves(&[
            "e2e4", "c7c6", "d2d4", "d7d5", "b1c3", "d5e4", "c3e4", "g8f6", "e4g5", "h7h6",
        ]);
        let mv = persona_book_move(zorp, &pos, &hist, 42).expect("Alien Gambit sac");
        assert_eq!(mv, "g5f7");
    }

    #[test]
    fn icbm_gambit_signature_sequence_and_transposition_trigger_for_sgt_icbm() {
        let icbm = find_persona("sgt_icbm").expect("sgt_icbm");
        // Mainline: 1.Nf3 d5 2.e4 dxe4 3.Ng5 Nf6 4.d3 exd3 5.Bxd3 h6 -> 6.Nxf7!!
        let (pos, hist) = replay_moves(&[
            "g1f3", "d7d5", "e2e4", "d5e4", "f3g5", "g8f6", "d2d3", "e4d3", "f1d3", "h7h6",
        ]);
        let mv = persona_book_move(icbm, &pos, &hist, 7).expect("ICBM Qxf7 sac");
        assert_eq!(mv, "g5f7");

        // Follow-up: 6...Kxf7 7.Bg6+ Kxg6 -> 8.Qxd8!
        let (pos2, hist2) = replay_moves(&[
            "g1f3", "d7d5", "e2e4", "d5e4", "f3g5", "g8f6", "d2d3", "e4d3", "f1d3", "h7h6", "g5f7",
            "e8f7", "d3g6", "f7g6",
        ]);
        let mv2 = persona_book_move(icbm, &pos2, &hist2, 11).expect("ICBM queen capture");
        assert_eq!(mv2, "d1d8");
    }

    #[test]
    fn halloween_gambit_triggers_for_headless_horseman() {
        let hh = find_persona("headless_horseman").expect("headless_horseman");
        // 1.e4 e5 2.Nf3 Nc6 3.Nc3 Nf6 -> 4.Nxe5!!
        let (pos, hist) = replay_moves(&["e2e4", "e7e5", "g1f3", "b8c6", "b1c3", "g8f6"]);
        let mv = persona_book_move(hh, &pos, &hist, 19).expect("Halloween Gambit");
        assert_eq!(mv, "f3e5");
    }

    #[test]
    fn merry_and_pippin_play_signature_gambits_as_white_and_black() {
        let mp = find_persona("merry_and_pippin").expect("merry_and_pippin");

        // As White in Italian: 1.e4 e5 2.Nf3 Nc6 3.Bc4 Bc5 -> 4.b4!! (Evans Gambit)
        let (pos_w, hist_w) = replay_moves(&["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5"]);
        let mv_w = persona_book_move(mp, &pos_w, &hist_w, 5).expect("Evans Gambit");
        assert_eq!(mv_w, "b2b4");

        // As Black vs 1.d4: Englund (1...e5) or Budapest prep (1...Nf6)
        let (pos_b, hist_b) = replay_moves(&["d2d4"]);
        let mv_b = persona_book_move(mp, &pos_b, &hist_b, 5).expect("Black gambit vs d4");
        assert!(
            matches!(mv_b.as_str(), "e7e5" | "g8f6"),
            "expected Englund or Budapest vs 1.d4, got {mv_b}"
        );

        // As Black in Petrov: 1.e4 e5 2.Nf3 Nf6 3.Nxe5 -> 3...Nc6 (Stafford Gambit)
        let (pos_st, hist_st) = replay_moves(&["e2e4", "e7e5", "g1f3", "g8f6", "f3e5"]);
        let mv_st = persona_book_move(mp, &pos_st, &hist_st, 9).expect("Stafford Gambit");
        assert_eq!(mv_st, "b8c6");
    }

    #[test]
    fn beginner_club_endgame_and_gm_personas_return_authentic_signature_moves() {
        // Beginner: Pip plays Wayward Queen, Napoleon, Scholar's, or Fried Liver after 1.e4 e5
        let pip = find_persona("pip_the_squire").expect("pip");
        let (pos, hist) = replay_moves(&["e2e4", "e7e5"]);
        let mv = persona_book_move(pip, &pos, &hist, 1).expect("Pip reply");
        assert!(matches!(mv.as_str(), "d1h5" | "d1f3" | "f1c4" | "g1f3"));

        // Club: Inspector Caro ALWAYS answers 1.e4 with 1...c6
        let caro = find_persona("inspector_caro").expect("caro");
        let (pos_e4, hist_e4) = replay_moves(&["e2e4"]);
        for seed in 1..=20 {
            assert_eq!(
                persona_book_move(caro, &pos_e4, &hist_e4, seed).as_deref(),
                Some("c7c6")
            );
        }

        // Club: Valkyrie Scandi ALWAYS answers 1.e4 with 1...d5
        let scandi = find_persona("valkyrie_scandi").expect("scandi");
        for seed in 1..=20 {
            assert_eq!(
                persona_book_move(scandi, &pos_e4, &hist_e4, seed).as_deref(),
                Some("d7d5")
            );
        }

        // Club: Dr. Trompowsky opens 1.d4 and plays 2.Bg5 vs 1...Nf6
        let tromp = find_persona("dr_trompowsky").expect("tromp");
        let (pos_d4nf6, hist_d4nf6) = replay_moves(&["d2d4", "g8f6"]);
        assert_eq!(
            persona_book_move(tromp, &pos_d4nf6, &hist_d4nf6, 3).as_deref(),
            Some("c1g5")
        );

        // Endgame Specialist: Warden Rook has RookActivity and returns legal book move from start
        let warden = find_persona("warden_rook").expect("warden");
        assert_eq!(warden.category, BotCategory::EndgameSpecialist);
        assert_eq!(warden.endgame_specialty, EndgameSpecialty::RookActivity);
        assert_eq!(
            persona_book_move(warden, &Chess::default(), &[], 1).as_deref(),
            Some("d2d4")
        );

        // Grandmaster: Fischer opens 1.e4 as White and plays Sicilian Najdorf (1...c5) as Black vs 1.e4
        let fischer = find_persona("gm_fischer").expect("fischer");
        assert_eq!(fischer.category, BotCategory::Grandmaster);
        assert_eq!(
            persona_book_move(fischer, &Chess::default(), &[], 1).as_deref(),
            Some("e2e4")
        );
        assert_eq!(
            persona_book_move(fischer, &pos_e4, &hist_e4, 1).as_deref(),
            Some("c7c5")
        );

        // Grandmaster: Kasparov plays Grunfeld (3...d5) as Black
        let kasparov = find_persona("gm_kasparov").expect("kasparov");
        let (pos_grun, hist_grun) = replay_moves(&["d2d4", "g8f6", "c2c4", "g7g6", "b1c3"]);
        assert_eq!(
            persona_book_move(kasparov, &pos_grun, &hist_grun, 1).as_deref(),
            Some("d7d5")
        );

        // Grandmaster: Carlsen plays Catalan (3.g3) as White
        let carlsen = find_persona("gm_carlsen").expect("carlsen");
        let (pos_cat, hist_cat) = replay_moves(&["d2d4", "g8f6", "c2c4", "e7e6"]);
        assert_eq!(
            persona_book_move(carlsen, &pos_cat, &hist_cat, 1).as_deref(),
            Some("g2g3")
        );
    }

    #[test]
    fn category_round_trips() {
        for cat in [
            BotCategory::Beginner,
            BotCategory::Club,
            BotCategory::GambitsAndTraps,
            BotCategory::EndgameSpecialist,
            BotCategory::Grandmaster,
        ] {
            assert_eq!(BotCategory::from_str_lossy(cat.as_str()), cat);
            assert!(!cat.display_name().is_empty());
        }
    }
}
