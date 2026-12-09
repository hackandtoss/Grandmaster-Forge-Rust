//! Puzzle themes (Lichess theme keys with display names and groups) and the
//! relative difficulty levels used to pick and fetch puzzles.
//!
//! Stored puzzles keep Lichess's comma-joined theme keys (`"smotheredMate,mateIn1"`);
//! everything shown to the user goes through [`theme_name`] / [`themes_display`].

/// (key, display name, group). Order inside a group is the order shown.
pub const THEMES: &[(&str, &str, &str)] = &[
    // Tactics
    ("fork", "Fork", "Tactics"),
    ("pin", "Pin", "Tactics"),
    ("skewer", "Skewer", "Tactics"),
    ("discoveredAttack", "Discovered attack", "Tactics"),
    ("discoveredCheck", "Discovered check", "Tactics"),
    ("doubleCheck", "Double check", "Tactics"),
    ("hangingPiece", "Hanging piece", "Tactics"),
    ("trappedPiece", "Trapped piece", "Tactics"),
    ("sacrifice", "Sacrifice", "Tactics"),
    ("attraction", "Attraction", "Tactics"),
    ("deflection", "Deflection", "Tactics"),
    ("capturingDefender", "Capture the defender", "Tactics"),
    ("clearance", "Clearance", "Tactics"),
    ("interference", "Interference", "Tactics"),
    ("intermezzo", "Intermezzo", "Tactics"),
    ("xRayAttack", "X-ray attack", "Tactics"),
    ("quietMove", "Quiet move", "Tactics"),
    ("defensiveMove", "Defensive move", "Tactics"),
    ("zugzwang", "Zugzwang", "Tactics"),
    ("exposedKing", "Exposed king", "Tactics"),
    ("kingsideAttack", "Kingside attack", "Tactics"),
    ("queensideAttack", "Queenside attack", "Tactics"),
    ("attackingF2F7", "Attacking f2 or f7", "Tactics"),
    ("advancedPawn", "Advanced pawn", "Tactics"),
    ("promotion", "Promotion", "Tactics"),
    ("underPromotion", "Underpromotion", "Tactics"),
    ("enPassant", "En passant", "Tactics"),
    ("castling", "Castling", "Tactics"),
    // Checkmates
    ("mate", "Checkmate", "Checkmates"),
    ("mateIn1", "Mate in 1", "Checkmates"),
    ("mateIn2", "Mate in 2", "Checkmates"),
    ("mateIn3", "Mate in 3", "Checkmates"),
    ("mateIn4", "Mate in 4", "Checkmates"),
    ("mateIn5", "Mate in 5 or more", "Checkmates"),
    ("backRankMate", "Back rank mate", "Checkmates"),
    ("smotheredMate", "Smothered mate", "Checkmates"),
    ("anastasiaMate", "Anastasia's mate", "Checkmates"),
    ("arabianMate", "Arabian mate", "Checkmates"),
    ("bodenMate", "Boden's mate", "Checkmates"),
    ("doubleBishopMate", "Double bishop mate", "Checkmates"),
    ("dovetailMate", "Dovetail mate", "Checkmates"),
    ("hookMate", "Hook mate", "Checkmates"),
    ("cornerMate", "Corner mate", "Checkmates"),
    ("epauletteMate", "Epaulette mate", "Checkmates"),
    ("operaMate", "Opera mate", "Checkmates"),
    ("pillsburysMate", "Pillsbury's mate", "Checkmates"),
    ("morphysMate", "Morphy's mate", "Checkmates"),
    ("balestraMate", "Balestra mate", "Checkmates"),
    ("blindSwineMate", "Blind swine mate", "Checkmates"),
    ("killBoxMate", "Kill box mate", "Checkmates"),
    ("swallowstailMate", "Swallow's tail mate", "Checkmates"),
    ("triangleMate", "Triangle mate", "Checkmates"),
    ("vukovicMate", "Vuković mate", "Checkmates"),
    // Endgames
    ("endgame", "Endgame", "Endgames"),
    ("pawnEndgame", "Pawn endgame", "Endgames"),
    ("rookEndgame", "Rook endgame", "Endgames"),
    ("bishopEndgame", "Bishop endgame", "Endgames"),
    ("knightEndgame", "Knight endgame", "Endgames"),
    ("queenEndgame", "Queen endgame", "Endgames"),
    ("queenRookEndgame", "Queen and rook", "Endgames"),
    // Phase, goal and length
    ("opening", "Opening", "Phase & length"),
    ("middlegame", "Middlegame", "Phase & length"),
    ("advantage", "Advantage", "Phase & length"),
    ("crushing", "Crushing", "Phase & length"),
    ("equality", "Equality", "Phase & length"),
    ("oneMove", "One-move puzzle", "Phase & length"),
    ("short", "Short puzzle", "Phase & length"),
    ("long", "Long puzzle", "Phase & length"),
    ("veryLong", "Very long puzzle", "Phase & length"),
    // Source
    ("master", "Master games", "Source"),
    ("masterVsMaster", "Master vs master", "Source"),
    ("superGM", "Super GM games", "Source"),
];

/// Display name for a theme key; unknown keys are split from camelCase.
pub fn theme_name(key: &str) -> String {
    let key = key.trim();
    if let Some((_, name, _)) = THEMES.iter().find(|(k, _, _)| k.eq_ignore_ascii_case(key)) {
        return (*name).to_string();
    }
    let mut out = String::new();
    for (i, ch) in key.chars().enumerate() {
        if ch == '_' {
            out.push(' ');
        } else if ch.is_ascii_uppercase() && i > 0 {
            out.push(' ');
            out.push(ch.to_ascii_lowercase());
        } else if i == 0 {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// "smotheredMate,mateIn1" -> "Smothered mate, Mate in 1".
pub fn themes_display(csv: &str) -> String {
    csv.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(theme_name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The most telling theme of a puzzle, for titles: a named mate, then a tactic,
/// then "Mate in N", then an endgame type; tags such as "long" or "crushing" only
/// when nothing else is there. None for an empty list.
pub fn primary_theme(csv: &str) -> Option<String> {
    primary_theme_key(csv).map(theme_name)
}

/// Like [`primary_theme`] but returns the raw theme key (e.g. `"smotheredMate"`).
pub fn primary_theme_key(csv: &str) -> Option<&str> {
    let rank = |key: &str| -> u8 {
        let group = THEMES
            .iter()
            .find(|(k, _, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, _, g)| *g);
        let lower = key.to_ascii_lowercase();
        match group {
            Some("Checkmates") if lower.starts_with("matein") => 2,
            Some("Checkmates") if lower == "mate" => 3,
            Some("Checkmates") => 0,
            Some("Tactics") => 1,
            Some("Endgames") if lower != "endgame" => 4,
            Some("Endgames") => 5,
            None => 6,
            Some(_) => 7,
        }
    };
    csv.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .enumerate()
        .min_by_key(|(i, t)| (rank(t), *i))
        .map(|(_, t)| t)
}

/// Whole-token, case-insensitive: "mateIn1" matches "mate,mateIn1" but "mateIn" does not.
pub fn has_theme(csv: &str, key: &str) -> bool {
    let key = key.trim();
    !key.is_empty() && csv.split(',').any(|t| t.trim().eq_ignore_ascii_case(key))
}

/// Puzzle levels, relative to the puzzle rating like Lichess's difficulty setting.
/// (key, label, rating offset, Lichess `difficulty` parameter)
pub const LEVELS: &[(&str, &str, i32, &str)] = &[
    ("easiest", "Easiest", -600, "easiest"),
    ("easier", "Easier", -300, "easier"),
    ("normal", "Normal", 0, "normal"),
    ("harder", "Harder", 300, "harder"),
    ("hardest", "Hardest", 600, "hardest"),
];

pub const DEFAULT_LEVEL: &str = "normal";

fn level(key: &str) -> &'static (&'static str, &'static str, i32, &'static str) {
    LEVELS
        .iter()
        .find(|(k, _, _, _)| k.eq_ignore_ascii_case(key.trim()))
        .unwrap_or(&LEVELS[2])
}

/// The puzzle rating a level aims at (clamped to the stored 400..=3200 range).
pub fn level_target(rating: i32, level_key: &str) -> i32 {
    (rating + level(level_key).2).clamp(400, 3200)
}

pub fn level_label(level_key: &str) -> &'static str {
    level(level_key).1
}

/// Lichess `difficulty` query value for a level (unknown keys -> "normal").
pub fn lichess_difficulty(level_key: &str) -> &'static str {
    level(level_key).3
}

/// Count of stored puzzles per theme key, most common first (ties by name).
pub fn theme_counts<'a>(themes: impl IntoIterator<Item = &'a str>) -> Vec<(String, u32)> {
    theme_counts_weighted(themes.into_iter().map(|t| (t, 1)))
}

/// [`theme_counts`] over (themes csv, how many puzzles have exactly that csv).
pub fn theme_counts_weighted<'a>(
    themes: impl IntoIterator<Item = (&'a str, u32)>,
) -> Vec<(String, u32)> {
    let mut counts: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    for (csv, n) in themes {
        for t in csv.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            // Fold case variants onto the catalogue key.
            let key = THEMES
                .iter()
                .find(|(k, _, _)| k.eq_ignore_ascii_case(t))
                .map_or_else(|| t.to_string(), |(k, _, _)| (*k).to_string());
            *counts.entry(key).or_default() += n;
        }
    }
    let mut out: Vec<(String, u32)> = counts.into_iter().collect();
    out.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| theme_name(&a.0).cmp(&theme_name(&b.0)))
    });
    out
}

/// Elo-style puzzle rating update: solving a hard puzzle gains more, failing an
/// easy one costs more. K is 32 for the first 30 rated attempts, then 16.
/// Returns (new rating, change).
pub fn rated_update(
    rating: i32,
    puzzle_rating: i32,
    solved: bool,
    prior_attempts: usize,
) -> (i32, i32) {
    let k = if prior_attempts < 30 { 32.0 } else { 16.0 };
    let expected = 1.0 / (1.0 + 10f64.powf(f64::from(puzzle_rating - rating) / 400.0));
    let score = if solved { 1.0 } else { 0.0 };
    let new = (f64::from(rating) + k * (score - expected)).round() as i32;
    let new = new.clamp(400, 3200);
    (new, new - rating)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_display() {
        assert_eq!(theme_name("smotheredMate"), "Smothered mate");
        assert_eq!(theme_name("SMOTHEREDMATE"), "Smothered mate");
        assert_eq!(theme_name("someNewTheme"), "Some new theme");
        assert_eq!(
            themes_display("smotheredMate, mateIn1,"),
            "Smothered mate, Mate in 1"
        );
    }

    #[test]
    fn primary_theme_prefers_named_mates_then_tactics() {
        assert_eq!(
            primary_theme("veryLong,middlegame,attraction,sacrifice,mateIn4,anastasiaMate")
                .as_deref(),
            Some("Anastasia's mate")
        );
        assert_eq!(
            primary_theme("short,advantage,fork,opening").as_deref(),
            Some("Fork")
        );
        assert_eq!(primary_theme("mate,mateIn1").as_deref(), Some("Mate in 1"));
        assert_eq!(primary_theme("mate").as_deref(), Some("Checkmate"));
        assert_eq!(
            primary_theme("endgame,rookEndgame,long").as_deref(),
            Some("Rook endgame")
        );
        assert_eq!(primary_theme("crushing,long").as_deref(), Some("Crushing"));
        assert_eq!(primary_theme(""), None);
    }

    #[test]
    fn whole_token_theme_match() {
        assert!(has_theme("mate,mateIn1", "mateIn1"));
        assert!(has_theme("mate,mateIn1", "MATEIN1"));
        assert!(!has_theme("mate,mateIn1", "mateIn"));
        assert!(!has_theme("fork", ""));
    }

    #[test]
    fn levels_shift_the_target() {
        assert_eq!(level_target(1500, "normal"), 1500);
        assert_eq!(level_target(1500, "hardest"), 2100);
        assert_eq!(level_target(600, "easiest"), 400);
        assert_eq!(level_target(1500, "bogus"), 1500);
        assert_eq!(lichess_difficulty("easier"), "easier");
        assert_eq!(level_label("harder"), "Harder");
    }

    #[test]
    fn counts_fold_case_and_sort() {
        let c = theme_counts(["fork,mateIn1", "Fork", "pin"]);
        assert_eq!(c[0], ("fork".to_string(), 2));
        assert_eq!(c.len(), 3);
    }

    #[test]
    fn rated_update_rewards_upsets() {
        assert_eq!(rated_update(1500, 1500, true, 0), (1516, 16));
        assert_eq!(rated_update(1500, 1500, false, 0), (1484, -16));
        // Beating a much harder puzzle gains a lot; failing it costs little.
        assert!(rated_update(1500, 2100, true, 0).1 >= 30);
        assert!(rated_update(1500, 2100, false, 0).1 >= -1);
        // Settled rating moves half as fast.
        assert_eq!(rated_update(1500, 1500, true, 50), (1508, 8));
        assert_eq!(rated_update(3195, 3200, true, 0).0, 3200);
    }
}
