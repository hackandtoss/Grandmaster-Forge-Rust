//! Human-like chess bot modeling and repertoire-book sampling.
//!
//! Supports three complementary play modes:
//! - [`BotMode::FocusedPrep`]: drills the user's own repertoire (optionally scoped
//!   to a single course) using line-count-weighted opponent replies, then hands off
//!   seamlessly to the human-calibrated MultiPV engine once out of book.
//! - [`BotMode::NaturalHuman`]: opens from real Lichess rating-bracket games (with
//!   an offline Elo-tiered opening book fallback), then samples Stockfish MultiPV
//!   candidates through a human-plausibility model calibrated to Chess.com/Lichess
//!   ACPL and blunder distributions.
//! - [`BotMode::SparWeaknesses`]: adaptively steers opening lines toward the user's
//!   recorded book/game deviations and nudges comparable middlegame candidates toward
//!   the user's top tactical weakness motifs without hanging material.

use std::collections::{HashMap, HashSet};

use db_manager::RepertoireMoveRecord;
use engine_controller::{Score, Variation};
use lichess_client::explorer::ExplorerResponse;
use shakmaty::attacks::{between, bishop_attacks, king_attacks, queen_attacks, rook_attacks};
use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{Bitboard, Chess, Color, EnPassantMode, File, Move, Position, Rank, Role, Square};

/// How the Play-vs-Bot opponent selects opening moves and transitions to middlegame play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotMode {
    /// Play opponent lines from the user's repertoire (all courses weighted by line
    /// coverage, or scoped to one selected course), then continue with human-like Elo play.
    FocusedPrep,
    /// Play openings typical of real human players at the target Elo (Lichess rating-bracket
    /// explorer with offline Elo book fallback), then continue with human-like Elo play.
    NaturalHuman,
    /// Adaptively target the user's known opening deviations and recurring tactical weakness
    /// motifs while preserving realistic Elo-calibrated play.
    SparWeaknesses,
}

impl BotMode {
    pub fn as_str(self) -> &'static str {
        match self {
            BotMode::FocusedPrep => "focused",
            BotMode::NaturalHuman => "human",
            BotMode::SparWeaknesses => "spar",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "human" | "natural" | "natural_human" | "elo" => BotMode::NaturalHuman,
            "spar" | "weaknesses" | "spar_weaknesses" | "adaptive" => BotMode::SparWeaknesses,
            _ => BotMode::FocusedPrep,
        }
    }
}

/// Adaptive sparring targets derived from the user's analyzed games and repertoire deviations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WeaknessSparProfile {
    /// Top tactical weakness motifs from `weakness.rs` (lowercase, e.g. "fork", "pin", "back_rank_weakness", "hanging_piece").
    pub target_motifs: Vec<String>,
    /// Normalized 4-field or 6-field position keys where the user previously deviated in book/games.
    pub user_deviation_keys: HashSet<String>,
    /// Opponent UCI moves that directly punished or preceded user deviations, keyed by 4-field position key.
    pub target_opponent_ucis: HashMap<String, Vec<String>>,
}

/// Endgame technical specialty applied when a bot reaches an endgame position.
///
/// Specialists play with tighter precision (~45% lower temperature and blunder rate)
/// in endgames and favor moves matching their signature endgame themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EndgameSpecialty {
    #[default]
    None,
    RookActivity,
    PawnEndgames,
    KnightForks,
    BackRankAndQueens,
    BishopPair,
}

impl EndgameSpecialty {
    pub fn as_str(self) -> &'static str {
        match self {
            EndgameSpecialty::None => "None",
            EndgameSpecialty::RookActivity => "RookActivity",
            EndgameSpecialty::PawnEndgames => "PawnEndgames",
            EndgameSpecialty::KnightForks => "KnightForks",
            EndgameSpecialty::BackRankAndQueens => "BackRankAndQueens",
            EndgameSpecialty::BishopPair => "BishopPair",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "rook" | "rook_activity" | "rookactivity" | "rooks" => EndgameSpecialty::RookActivity,
            "pawn" | "pawn_endgames" | "pawnendgames" | "pawns" => EndgameSpecialty::PawnEndgames,
            "knight" | "knight_forks" | "knightforks" | "knights" => EndgameSpecialty::KnightForks,
            "backrank" | "back_rank" | "back_rank_and_queens" | "backrankandqueens" | "queens" => {
                EndgameSpecialty::BackRankAndQueens
            }
            "bishop" | "bishop_pair" | "bishoppair" | "bishops" => EndgameSpecialty::BishopPair,
            _ => EndgameSpecialty::None,
        }
    }
}

/// Optional modifiers controlling human-like move selection (time pressure, weakness steering,
/// endgame specialization, trap affinity, and obvious recapture detection).
#[derive(Debug, Clone, Default)]
pub struct BotSelectionOptions<'a> {
    pub last_opp_capture_sq: Option<Square>,
    pub time_pressure_elo_penalty: u32,
    pub weakness_profile: Option<&'a WeaknessSparProfile>,
    pub endgame_specialty: EndgameSpecialty,
    pub trap_affinity: f64,
}

/// Positional/tactical flavor applied when ranking plausible MultiPV candidate moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotStyle {
    Balanced,
    Aggressive,
    Solid,
    /// Gambit- and trap-loving style that favors tactical complications, sacrifices, checks, and sharp lines.
    Tricky,
    /// Clean pawn structure, piece harmony, and endgame-steering style.
    Positional,
}

impl BotStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            BotStyle::Balanced => "Balanced",
            BotStyle::Aggressive => "Aggressive",
            BotStyle::Solid => "Solid",
            BotStyle::Tricky => "Tricky",
            BotStyle::Positional => "Positional",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "aggressive" | "tactical" | "sharp" => BotStyle::Aggressive,
            "tricky" | "gambit" | "trap" | "wild" | "chaotic" => BotStyle::Tricky,
            "positional" | "strategic" | "endgame" => BotStyle::Positional,
            "solid" | "quiet" | "defensive" => BotStyle::Solid,
            _ => BotStyle::Balanced,
        }
    }
}

/// Calibrated behavioral parameters for a target human rating (`600..=2600`).
#[derive(Debug, Clone, PartialEq)]
pub struct EloProfile {
    pub elo: u32,
    /// Rating buckets passed to `explorer.lichess.ovh/lichess?ratings=...`.
    pub lichess_brackets: &'static [u32],
    /// Maximum ply depth for consulting the human opening explorer in `NaturalHuman` mode.
    pub opening_book_max_plies: usize,
    /// Stockfish search depth for MultiPV candidate generation.
    pub search_depth: u32,
    /// Number of candidate PVs evaluated per move.
    pub multipv: u32,
    /// Approximate target ACPL (informational & calibration reference).
    pub target_acpl_cp: f64,
    /// Softmax temperature in centipawns (higher = more inaccuracies).
    pub temperature_cp: f64,
    /// Upper cap on centipawn loss in quiet positions so the bot doesn't play random nonsense.
    pub max_acceptable_loss_cp: i32,
    /// Probability of overlooking the unique tactical refutation in a sharp position
    /// (where PV1 exceeds PV2 by >= 150 cp and PV1 is neither mate-in-1 nor a recapture).
    pub sharp_tactical_miss_prob: f64,
    /// Probability of spotting an immediate mate-in-1.
    pub mate_in_one_find_prob: f64,
    /// Probability of playing an obvious recapture on the square just captured on.
    pub obvious_recapture_prob: f64,
}

impl EloProfile {
    pub fn for_elo(raw_elo: u32) -> Self {
        let elo = raw_elo.clamp(600, 2600);
        let t = (elo as f64 - 600.0) / 2000.0; // 0.0 at 600, 1.0 at 2600

        let lichess_brackets: &'static [u32] = match elo {
            ..=1050 => &[400, 1000],
            1051..=1250 => &[1000, 1200],
            1251..=1450 => &[1200, 1400],
            1451..=1650 => &[1400, 1600],
            1651..=1850 => &[1600, 1800],
            1851..=2050 => &[1800, 2000],
            2051..=2250 => &[2000, 2200],
            _ => &[2200, 2500],
        };

        let opening_book_max_plies = match elo {
            ..=900 => 6,
            901..=1100 => 8,
            1101..=1350 => 10,
            1351..=1600 => 12,
            1601..=1850 => 14,
            1851..=2100 => 16,
            _ => 18,
        };

        let search_depth = match elo {
            ..=950 => 6,
            951..=1150 => 8,
            1151..=1400 => 9,
            1401..=1650 => 10,
            1651..=1900 => 12,
            1901..=2200 => 13,
            _ => 14,
        };

        let multipv = match elo {
            ..=1600 => 6,
            1601..=1900 => 5,
            1901..=2200 => 4,
            _ => 3,
        };

        // Calibrated to empirical Chess.com / Lichess ACPL curves:
        // ~95cp @ 800, ~72cp @ 1000, ~56cp @ 1200, ~42cp @ 1500, ~31cp @ 1800, ~22cp @ 2100.
        let target_acpl_cp = 120.0 * (-1.9 * t).exp() + 10.0;

        // Softmax temperature in centipawns:
        // ~112 @ 800, ~80 @ 1000, ~57 @ 1200, ~36 @ 1500, ~21 @ 1800, ~12 @ 2100, ~6 @ 2500.
        let temperature_cp = (155.0 * (-3.1 * t).exp()).clamp(4.0, 160.0);

        // Quiet-position centipawn loss cap:
        // ~520 @ 800, ~375 @ 1000, ~270 @ 1200, ~170 @ 1500, ~105 @ 1800, ~60 @ 2100, ~30 @ 2500.
        let max_acceptable_loss_cp = (680.0 * (-2.85 * t).exp()).round().clamp(25.0, 700.0) as i32;

        // Probability of missing a sharp tactical refutation (PV1 - PV2 >= 150 cp):
        // ~0.46 @ 800, ~0.34 @ 1000, ~0.24 @ 1200, ~0.14 @ 1500, ~0.07 @ 1800, ~0.03 @ 2100.
        let sharp_tactical_miss_prob = (0.62 * (-3.25 * t).exp()).clamp(0.005, 0.60);

        let mate_in_one_find_prob = if elo < 900 {
            0.88
        } else if elo < 1100 {
            0.94
        } else {
            0.995
        };

        let obvious_recapture_prob = if elo < 900 {
            0.88
        } else if elo < 1200 {
            0.95
        } else {
            0.99
        };

        Self {
            elo,
            lichess_brackets,
            opening_book_max_plies,
            search_depth,
            multipv,
            target_acpl_cp,
            temperature_cp,
            max_acceptable_loss_cp,
            sharp_tactical_miss_prob,
            mate_in_one_find_prob,
            obvious_recapture_prob,
        }
    }
}

/// SplitMix64 step returning a uniform float in `[0.0, 1.0)`.
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn rand_unit(seed: u64) -> f64 {
    let bits = splitmix64(seed) >> 11;
    (bits as f64) * (1.0 / ((1u64 << 53) as f64))
}

/// Create a fresh non-deterministic entropy seed from system time mixed with a salt.
pub fn runtime_seed(salt: u64) -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let lo = nanos as u64;
    let hi = (nanos >> 64) as u64;
    splitmix64(lo ^ hi.rotate_left(17) ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// Sample an index proportional to non-negative `weights` using deterministic `seed`.
pub fn weighted_pick_index(weights: &[f64], seed: u64) -> Option<usize> {
    if weights.is_empty() {
        return None;
    }
    let total: f64 = weights
        .iter()
        .copied()
        .filter(|w| w.is_finite() && *w > 0.0)
        .sum();
    if total <= 0.0 {
        return Some(0);
    }
    let target = rand_unit(seed) * total;
    let mut acc = 0.0;
    let mut last_positive = 0usize;
    for (idx, &w) in weights.iter().enumerate() {
        if w.is_finite() && w > 0.0 {
            last_positive = idx;
            acc += w;
            if target < acc {
                return Some(idx);
            }
        }
    }
    Some(last_positive)
}

/// Pick an opponent book move weighted by line-coverage count.
/// Uses `weight^0.9` dampening so heavily studied mainlines appear most often
/// while smaller sidelines still get tested periodically.
pub fn select_weighted_book_move(
    moves: &[(RepertoireMoveRecord, u32)],
    seed: u64,
) -> Option<&RepertoireMoveRecord> {
    if moves.is_empty() {
        return None;
    }
    let weights: Vec<f64> = moves
        .iter()
        .map(|(_, w)| ((*w).max(1) as f64).powf(0.9))
        .collect();
    let idx = weighted_pick_index(&weights, seed)?;
    moves.get(idx).map(|(rec, _)| rec)
}

/// Normalize any 4-field or 6-field FEN string to its 4-field position key.
fn normalize_fen_key_4(fen: &str) -> String {
    fen.split_whitespace().take(4).collect::<Vec<_>>().join(" ")
}

/// Pick an opponent book move weighted toward positions and moves that test the user's
/// historical opening deviations from `profile`.
pub fn select_weakness_book_move<'a>(
    moves: &'a [(RepertoireMoveRecord, u32)],
    pos: &Chess,
    profile: &WeaknessSparProfile,
    seed: u64,
) -> Option<&'a RepertoireMoveRecord> {
    if moves.is_empty() {
        return None;
    }

    let cur_key = position_key_4(pos);
    let normalized_deviations: HashSet<String> = profile
        .user_deviation_keys
        .iter()
        .map(|k| normalize_fen_key_4(k))
        .collect();

    let mut targeted_ucis: HashSet<String> = HashSet::new();
    for (k, ucis) in &profile.target_opponent_ucis {
        if *k == cur_key || normalize_fen_key_4(k) == cur_key {
            for u in ucis {
                targeted_ucis.insert(u.trim().to_ascii_lowercase());
            }
        }
    }

    let mut weights: Vec<f64> = Vec::with_capacity(moves.len());
    for (rec, weight) in moves {
        let mut w = ((*weight).max(1) as f64).powf(0.85);
        if targeted_ucis.contains(&rec.uci.trim().to_ascii_lowercase()) {
            w *= 6.0;
        }
        if !normalized_deviations.is_empty() {
            if let Ok(uci) = rec.uci.parse::<Uci>() {
                if let Ok(mv) = uci.to_move(pos) {
                    let mut next = pos.clone();
                    next.play_unchecked(&mv);
                    let next_key = position_key_4(&next);
                    if normalized_deviations.contains(&next_key) {
                        w *= 5.0;
                    }
                }
            }
        }
        weights.push(w);
    }

    let idx = weighted_pick_index(&weights, seed)?;
    moves.get(idx).map(|(rec, _)| rec)
}

/// Select a Maia policy move that steers toward known weakness positions without leaving
/// Maia's plausible policy set. Steering candidates are sampled in proportion to policy.
pub fn select_weakness_maia_move(
    candidates: &[engine_controller::maia::MaiaCandidate],
    pos: &Chess,
    profile: &WeaknessSparProfile,
    seed: u64,
) -> Option<String> {
    let mut legal = Vec::new();
    for candidate in candidates {
        if !candidate.probability.is_finite() || !(0.0..=1.0).contains(&candidate.probability) {
            continue;
        }
        let Ok(uci) = candidate.uci.parse::<Uci>() else {
            continue;
        };
        if uci.to_move(pos).is_ok() {
            legal.push(candidate);
        }
    }
    let top = legal
        .iter()
        .map(|candidate| candidate.probability)
        .fold(0.0_f64, f64::max);
    if legal.is_empty() || top <= 0.0 {
        return None;
    }

    let plausible_floor = 0.05_f64.max(top * 0.5);
    let cur_key = position_key_4(pos);
    let normalized_deviations: HashSet<String> = profile
        .user_deviation_keys
        .iter()
        .map(|key| normalize_fen_key_4(key))
        .collect();
    let targeted_ucis: HashSet<String> = profile
        .target_opponent_ucis
        .iter()
        .filter(|(key, _)| **key == cur_key || normalize_fen_key_4(key) == cur_key)
        .flat_map(|(_, ucis)| ucis.iter().map(|uci| uci.trim().to_ascii_lowercase()))
        .collect();

    let mut steering = Vec::new();
    for candidate in legal
        .iter()
        .copied()
        .filter(|c| c.probability >= plausible_floor)
    {
        let uci_text = candidate.uci.trim().to_ascii_lowercase();
        let targets_uci = targeted_ucis.contains(&uci_text);
        let reaches_deviation = if normalized_deviations.is_empty() {
            false
        } else {
            candidate
                .uci
                .parse::<Uci>()
                .ok()
                .and_then(|uci| uci.to_move(pos).ok())
                .is_some_and(|mv| {
                    let mut next = pos.clone();
                    next.play_unchecked(&mv);
                    normalized_deviations.contains(&position_key_4(&next))
                })
        };
        if targets_uci || reaches_deviation {
            steering.push(candidate);
        }
    }

    if steering.is_empty() {
        return legal
            .iter()
            .find(|candidate| candidate.probability == top)
            .map(|candidate| candidate.uci.clone());
    }
    let weights: Vec<f64> = steering
        .iter()
        .map(|candidate| candidate.probability)
        .collect();
    let index = weighted_pick_index(&weights, seed)?;
    steering.get(index).map(|candidate| candidate.uci.clone())
}

/// Sample a legal opening move from a Lichess rating-bracket Explorer response.
/// Returns `(uci, san)` when at least one legal candidate is present.
pub fn sample_lichess_explorer_move(
    resp: &ExplorerResponse,
    pos: &Chess,
    seed: u64,
) -> Option<(String, String)> {
    let mut candidates: Vec<(String, String, i64)> = Vec::new();
    for m in &resp.moves {
        let total = m.white.saturating_add(m.draws).saturating_add(m.black);
        if total <= 0 {
            continue;
        }
        let Ok(uci) = m.uci.parse::<Uci>() else {
            continue;
        };
        if uci.to_move(pos).is_err() {
            continue;
        }
        candidates.push((m.uci.clone(), m.san.clone(), total));
    }
    if candidates.is_empty() {
        return None;
    }
    // Prefer moves with at least 20 games in the rating bucket so rare mouse-slips are filtered out.
    let frequent: Vec<(String, String, i64)> = candidates
        .iter()
        .filter(|(_, _, total)| *total >= 20)
        .cloned()
        .collect();
    let pool = if frequent.is_empty() {
        &candidates
    } else {
        &frequent
    };
    let weights: Vec<f64> = pool
        .iter()
        .map(|(_, _, total)| (*total as f64).powf(0.85))
        .collect();
    let idx = weighted_pick_index(&weights, seed)?;
    pool.get(idx)
        .map(|(uci, san, _)| (uci.clone(), san.clone()))
}

/// Normalize a `Chess` position to its 4-field FEN key (piece placement, turn, castling, ep).
fn position_key_4(pos: &Chess) -> String {
    let fen = Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string();
    fen.split_whitespace().take(4).collect::<Vec<_>>().join(" ")
}

/// Built-in offline Elo-tiered opening book used when Lichess Explorer is unreachable
/// or offline. Reflects real Chess.com/Lichess opening frequency shifts by Elo bracket.
pub fn offline_elo_book_move(pos: &Chess, elo: u32, seed: u64) -> Option<String> {
    let key = position_key_4(pos);
    // Tier 0: <1150 (beginner/club-novice)
    // Tier 1: 1150..=1550 (intermediate)
    // Tier 2: >1550 (club/advanced)
    let tier: usize = if elo < 1150 {
        0
    } else if elo <= 1550 {
        1
    } else {
        2
    };

    let entries: &[(&str, f64)] = match (key.as_str(), tier) {
        // Starting position (White move 1)
        ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq -", 0) => &[
            ("e2e4", 60.0),
            ("d2d4", 26.0),
            ("g1f3", 7.0),
            ("c2c4", 4.0),
            ("b1c3", 3.0),
        ],
        ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq -", 1) => {
            &[("e2e4", 56.0), ("d2d4", 31.0), ("c2c4", 7.0), ("g1f3", 6.0)]
        }
        ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq -", 2) => &[
            ("e2e4", 48.0),
            ("d2d4", 34.0),
            ("c2c4", 10.0),
            ("g1f3", 8.0),
        ],

        // After 1. e4 (Black move 1)
        ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq -", 0) => &[
            ("e7e5", 58.0),
            ("d7d5", 16.0), // Scandinavian very common at 800-1100
            ("c7c5", 11.0),
            ("e7e6", 8.0),
            ("c7c6", 7.0),
        ],
        ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq -", 1) => &[
            ("e7e5", 42.0),
            ("c7c5", 24.0),
            ("c7c6", 14.0),
            ("e7e6", 12.0),
            ("d7d5", 8.0),
        ],
        ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq -", 2) => &[
            ("c7c5", 40.0),
            ("e7e5", 28.0),
            ("e7e6", 14.0),
            ("c7c6", 13.0),
            ("d7d6", 5.0),
        ],

        // After 1. d4 (Black move 1)
        ("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR b KQkq -", 0) => &[
            ("d7d5", 64.0),
            ("g8f6", 18.0),
            ("e7e6", 10.0),
            ("d7d6", 8.0),
        ],
        ("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR b KQkq -", 1) => {
            &[("d7d5", 50.0), ("g8f6", 34.0), ("e7e6", 9.0), ("f7f5", 7.0)]
        }
        ("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR b KQkq -", 2) => {
            &[("g8f6", 48.0), ("d7d5", 40.0), ("e7e6", 8.0), ("f7f5", 4.0)]
        }

        // After 1. e4 e5 (White move 2)
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", 0) => &[
            ("g1f3", 62.0),
            ("f1c4", 16.0),
            ("d1h5", 10.0), // Wayward Queen attack at low Elo
            ("b1c3", 7.0),
            ("d2d4", 5.0),
        ],
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", 1) => &[
            ("g1f3", 72.0),
            ("b1c3", 12.0), // Vienna popular at intermediate Elo
            ("f1c4", 9.0),
            ("d2d4", 4.0),
            ("f2f4", 3.0),
        ],
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", 2) => {
            &[("g1f3", 82.0), ("b1c3", 9.0), ("f1c4", 5.0), ("f2f4", 4.0)]
        }

        // After 1. e4 e5 2. Nf3 (Black move 2)
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq -", 0) => &[
            ("b8c6", 62.0),
            ("d7d6", 18.0),
            ("g8f6", 14.0),
            ("f8d6", 6.0),
        ],
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq -", 1) => {
            &[("b8c6", 74.0), ("g8f6", 16.0), ("d7d6", 10.0)]
        }
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq -", 2) => {
            &[("b8c6", 78.0), ("g8f6", 17.0), ("d7d6", 5.0)]
        }

        // After 1. e4 e5 2. Nc3 (Vienna — Black move 2)
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/2N5/PPPP1PPP/R1BQKBNR b KQkq -", 0) => &[
            ("b8c6", 48.0),
            ("g8f6", 34.0),
            ("f8c5", 12.0),
            ("d7d6", 6.0),
        ],
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/2N5/PPPP1PPP/R1BQKBNR b KQkq -", 1) => {
            &[("g8f6", 50.0), ("b8c6", 38.0), ("f8c5", 8.0), ("f8b4", 4.0)]
        }
        ("rnbqkbnr/pppp1ppp/8/4p3/4P3/2N5/PPPP1PPP/R1BQKBNR b KQkq -", 2) => {
            &[("g8f6", 62.0), ("b8c6", 30.0), ("f8b4", 5.0), ("f8c5", 3.0)]
        }

        // After 1. e4 e5 2. Nf3 Nc6 (White move 3)
        ("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq -", 0) => &[
            ("f1c4", 58.0),
            ("b1c3", 20.0),
            ("f1b5", 14.0),
            ("d2d4", 8.0),
        ],
        ("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq -", 1) => &[
            ("f1c4", 48.0),
            ("f1b5", 24.0),
            ("d2d4", 16.0),
            ("b1c3", 12.0),
        ],
        ("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq -", 2) => &[
            ("f1b5", 46.0),
            ("f1c4", 34.0),
            ("d2d4", 14.0),
            ("b1c3", 6.0),
        ],

        // After 1. e4 c5 (Sicilian — White move 2)
        ("rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", 0) => &[
            ("g1f3", 45.0),
            ("f1c4", 24.0),
            ("b1c3", 19.0),
            ("c2c3", 12.0),
        ],
        ("rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", 1) => &[
            ("g1f3", 52.0),
            ("b1c3", 22.0),
            ("c2c3", 18.0),
            ("f1c4", 8.0),
        ],
        ("rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", 2) => &[
            ("g1f3", 64.0),
            ("b1c3", 18.0),
            ("c2c3", 14.0),
            ("d2d4", 4.0),
        ],

        // After 1. e4 c6 (Caro-Kann — White move 2)
        ("rnbqkbnr/pp1ppppp/2p5/8/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", 0) => {
            &[("d2d4", 60.0), ("b1c3", 22.0), ("g1f3", 18.0)]
        }
        ("rnbqkbnr/pp1ppppp/2p5/8/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", 1 | 2) => {
            &[("d2d4", 78.0), ("b1c3", 14.0), ("g1f3", 8.0)]
        }

        // After 1. e4 e6 (French — White move 2)
        ("rnbqkbnr/pppp1ppp/4p3/8/4P3/8/PPPP1PPP/RNBQKBNR w KQkq -", _) => {
            &[("d2d4", 82.0), ("g1f3", 10.0), ("b1c3", 8.0)]
        }

        // After 1. d4 d5 (White move 2)
        ("rnbqkbnr/ppp1pppp/8/3p4/3P4/8/PPP1PPPP/RNBQKBNR w KQkq -", 0) => &[
            ("c1f4", 48.0), // London System dominates low Elo
            ("c2c4", 24.0),
            ("g1f3", 18.0),
            ("b1c3", 10.0),
        ],
        ("rnbqkbnr/ppp1pppp/8/3p4/3P4/8/PPP1PPPP/RNBQKBNR w KQkq -", 1) => {
            &[("c2c4", 44.0), ("c1f4", 38.0), ("g1f3", 18.0)]
        }
        ("rnbqkbnr/ppp1pppp/8/3p4/3P4/8/PPP1PPPP/RNBQKBNR w KQkq -", 2) => {
            &[("c2c4", 60.0), ("g1f3", 22.0), ("c1f4", 18.0)]
        }

        // After 1. d4 Nf6 (White move 2)
        ("rnbqkb1r/pppppppp/5n2/8/3P4/8/PPP1PPPP/RNBQKBNR w KQkq -", 0) => &[
            ("c1f4", 42.0),
            ("g1f3", 30.0),
            ("c2c4", 18.0),
            ("b1c3", 10.0),
        ],
        ("rnbqkb1r/pppppppp/5n2/8/3P4/8/PPP1PPPP/RNBQKBNR w KQkq -", 1) => {
            &[("c2c4", 44.0), ("c1f4", 32.0), ("g1f3", 24.0)]
        }
        ("rnbqkb1r/pppppppp/5n2/8/3P4/8/PPP1PPPP/RNBQKBNR w KQkq -", 2) => {
            &[("c2c4", 62.0), ("g1f3", 22.0), ("c1f4", 16.0)]
        }

        // After 1. d4 d5 2. c4 (Queen's Gambit — Black move 2)
        ("rnbqkbnr/ppp1pppp/8/3p4/2PP4/8/PP2PPPP/RNBQKBNR b KQkq -", 0) => &[
            ("e7e6", 38.0),
            ("d5c4", 36.0),
            ("c7c6", 16.0),
            ("g8f6", 10.0),
        ],
        ("rnbqkbnr/ppp1pppp/8/3p4/2PP4/8/PP2PPPP/RNBQKBNR b KQkq -", 1) => &[
            ("e7e6", 46.0),
            ("c7c6", 30.0),
            ("d5c4", 18.0),
            ("g8f6", 6.0),
        ],
        ("rnbqkbnr/ppp1pppp/8/3p4/2PP4/8/PP2PPPP/RNBQKBNR b KQkq -", 2) => {
            &[("e7e6", 52.0), ("c7c6", 34.0), ("d5c4", 14.0)]
        }

        // After 1. d4 d5 2. Bf4 (London — Black move 2)
        ("rnbqkbnr/ppp1pppp/8/3p4/3P1B2/8/PPP1PPPP/RN1QKBNR b KQkq -", 0) => &[
            ("g8f6", 44.0),
            ("b8c6", 24.0),
            ("c8f5", 20.0),
            ("e7e6", 12.0),
        ],
        ("rnbqkbnr/ppp1pppp/8/3p4/3P1B2/8/PPP1PPPP/RN1QKBNR b KQkq -", 1 | 2) => &[
            ("g8f6", 46.0),
            ("c7c5", 26.0),
            ("c8f5", 16.0),
            ("e7e6", 12.0),
        ],

        _ => return None,
    };

    let mut legal_entries: Vec<(&str, f64)> = Vec::new();
    for &(uci_str, w) in entries {
        if let Ok(uci) = uci_str.parse::<Uci>() {
            if uci.to_move(pos).is_ok() {
                legal_entries.push((uci_str, w));
            }
        }
    }
    if legal_entries.is_empty() {
        return None;
    }
    let weights: Vec<f64> = legal_entries.iter().map(|(_, w)| *w).collect();
    let idx = weighted_pick_index(&weights, seed)?;
    legal_entries.get(idx).map(|(uci, _)| (*uci).to_string())
}

/// Return whether `pos` has entered an endgame (`<= 14` non-pawn pieces or `<= 12` total pieces).
pub fn is_endgame_position(pos: &Chess) -> bool {
    let board = pos.board();
    let total_pieces = board.occupied().count();
    let non_pawn_pieces = (board.occupied() & !board.pawns()).count();
    non_pawn_pieces <= 14 || total_pieces <= 12
}

/// Whether `mv` is a pawn thrust advancing near the opponent's king.
fn is_pawn_thrust_near_enemy_king(pos: &Chess, mv: &Move) -> bool {
    if mv.role() != Role::Pawn {
        return false;
    }
    let mover = pos.turn();
    let Some(enemy_king) = pos.board().king_of(!mover) else {
        return false;
    };
    let to_sq = mv.to();
    let file_dist = (to_sq.file() as i32 - enemy_king.file() as i32).abs();
    if file_dist > 2 {
        return false;
    }
    match mover {
        Color::White => (to_sq.rank() as i32) >= 3, // 4th rank or further
        Color::Black => (to_sq.rank() as i32) <= 4, // 5th rank or further
    }
}

/// Human-naturalness & style adjustment in centipawns (positive = more appealing to a human).
fn human_move_bias_cp(pos: &Chess, m: &Move, style: BotStyle) -> f64 {
    let mut bonus = 0.0;
    let is_opening = pos.fullmoves().get() <= 10;

    if m.is_castle() {
        bonus += match style {
            BotStyle::Solid => 24.0,
            BotStyle::Positional => 22.0,
            BotStyle::Balanced => 16.0,
            BotStyle::Aggressive => 8.0,
            BotStyle::Tricky => 6.0,
        };
    }

    // Encourage normal minor piece development in the opening.
    if is_opening {
        let role = m.role();
        if matches!(role, Role::Knight | Role::Bishop) {
            if let Some(from) = m.from() {
                let home_rank = if pos.turn() == Color::White {
                    Rank::First
                } else {
                    Rank::Eighth
                };
                if from.rank() == home_rank {
                    bonus += 10.0;
                }
            }
        }
        // Discourage unprovoked edge-pawn pushes (a3/a4/h3/h4/a5/h5) unless the engine
        // genuinely ranks them clearly above alternatives.
        if role == Role::Pawn && !m.is_capture() {
            let file = m.to().file();
            if matches!(file, shakmaty::File::A | shakmaty::File::H) {
                bonus -= match style {
                    BotStyle::Positional => 22.0,
                    BotStyle::Tricky => 8.0,
                    _ => 18.0,
                };
            }
        }
    }

    let mut next = pos.clone();
    next.play_unchecked(m);
    let gives_check = next.is_check();

    match style {
        BotStyle::Aggressive => {
            if gives_check {
                bonus += 22.0;
            }
            if m.is_capture() {
                bonus += 14.0;
            }
            // Forward moves toward enemy half.
            let forward = match pos.turn() {
                Color::White => m.to().rank() as i32 >= 4,
                Color::Black => (m.to().rank() as i32) <= 3,
            };
            if forward && m.role() != Role::King {
                bonus += 8.0;
            }
        }
        BotStyle::Tricky => {
            if gives_check {
                bonus += 26.0;
            }
            if m.is_capture() {
                bonus += 18.0;
            }
            if is_pawn_thrust_near_enemy_king(pos, m) {
                bonus += 14.0;
            }
            let forward = match pos.turn() {
                Color::White => m.to().rank() as i32 >= 4,
                Color::Black => (m.to().rank() as i32) <= 3,
            };
            if forward && m.role() != Role::King {
                bonus += 10.0;
            }
        }
        BotStyle::Solid => {
            if !gives_check && !m.is_capture() && !m.is_castle() {
                bonus += 8.0;
            }
            if m.role() == Role::Queen && is_opening && !m.is_capture() {
                bonus -= 14.0;
            }
        }
        BotStyle::Positional => {
            if !gives_check && !m.is_capture() && !m.is_castle() {
                bonus += 8.0;
            }
            if m.role() == Role::Queen && is_opening && !m.is_capture() {
                bonus -= 14.0;
            }
            // Reward clean central control and endgame-friendly queen exchanges.
            let to_file = m.to().file();
            if matches!(to_file, File::C | File::D | File::E | File::F)
                && matches!(m.role(), Role::Knight | Role::Bishop | Role::Rook)
            {
                bonus += 8.0;
            }
            if m.role() == Role::Queen && m.capture() == Some(Role::Queen) {
                bonus += 12.0;
            }
        }
        BotStyle::Balanced => {
            if gives_check {
                bonus += 4.0;
            }
        }
    }

    bonus
}

/// Bounded centipawn bias (`0.0..=26.0`) favoring sharp forcing moves (captures, checks,
/// enemy king-zone threats, and pawn thrusts near the enemy king) scaled by `trap_affinity`.
fn trap_affinity_bias_cp(pos: &Chess, mv: &Move, trap_affinity: f64) -> f64 {
    let affinity = if trap_affinity.is_finite() {
        trap_affinity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if affinity <= 0.0 {
        return 0.0;
    }

    let mover = pos.turn();
    let opp = !mover;
    let mut next = pos.clone();
    next.play_unchecked(mv);
    let gives_check = next.is_check();
    let board = next.board();
    let landing = moved_landing_square(mv, mover);
    let attacks = board.attacks_from(landing);

    let mut raw: f64 = 0.0;
    if gives_check {
        raw += 18.0;
    }
    if mv.is_capture() {
        raw += 14.0;
    }
    if is_pawn_thrust_near_enemy_king(pos, mv) {
        raw += 15.0;
    }
    if let Some(enemy_king) = board.king_of(opp) {
        let king_zone = king_attacks(enemy_king) | Bitboard::from_square(enemy_king);
        if !(attacks & king_zone).is_empty() {
            raw += 10.0;
        }
    }

    (raw * affinity).clamp(0.0, 26.0)
}

/// Return true if a pawn on `sq` belonging to `mover` has no enemy pawns ahead on its file
/// or adjacent files.
fn is_passed_pawn_after(pos_after: &Chess, sq: Square, mover: Color) -> bool {
    let enemy_pawns = pos_after.board().pawns() & pos_after.board().by_color(!mover);
    if enemy_pawns.is_empty() {
        return true;
    }
    let file_idx = sq.file() as i32;
    let rank_idx = sq.rank() as i32;
    for ep_sq in enemy_pawns {
        let ep_file = ep_sq.file() as i32;
        let ep_rank = ep_sq.rank() as i32;
        if (ep_file - file_idx).abs() <= 1 {
            let ahead = match mover {
                Color::White => ep_rank > rank_idx,
                Color::Black => ep_rank < rank_idx,
            };
            if ahead {
                return false;
            }
        }
    }
    true
}

/// Center Manhattan distance (smaller = closer to d4/d5/e4/e5).
fn center_distance(sq: Square) -> i32 {
    let f = sq.file() as i32;
    let r = sq.rank() as i32;
    let df = (f - 3).abs().min((f - 4).abs());
    let dr = (r - 3).abs().min((r - 4).abs());
    df + dr
}

/// Bounded centipawn bias (`-12.0..=26.0`) awarded in endgames to moves matching `specialty`.
fn endgame_specialty_bias_cp(pos: &Chess, mv: &Move, specialty: EndgameSpecialty) -> f64 {
    if specialty == EndgameSpecialty::None {
        return 0.0;
    }

    let mover = pos.turn();
    let opp = !mover;
    let mut next = pos.clone();
    next.play_unchecked(mv);
    let board = next.board();
    let landing = moved_landing_square(mv, mover);
    let moved_role = board.role_at(landing).unwrap_or_else(|| mv.role());
    let gives_check = next.is_check();

    let bonus: f64 = match specialty {
        EndgameSpecialty::None => 0.0,
        EndgameSpecialty::RookActivity => {
            if moved_role != Role::Rook {
                0.0
            } else {
                let mut b: f64 = 0.0;
                let seventh_rank = match mover {
                    Color::White => Rank::Seventh,
                    Color::Black => Rank::Second,
                };
                if landing.rank() == seventh_rank {
                    b += 22.0;
                }
                let file_bb = Bitboard::from_file(landing.file());
                let all_pawns_on_file = board.pawns() & file_bb;
                let own_pawns_on_file = all_pawns_on_file & board.by_color(mover);
                if all_pawns_on_file.is_empty() {
                    b += 14.0;
                } else if own_pawns_on_file.is_empty() {
                    b += 8.0;
                }
                if gives_check {
                    b += 8.0;
                }
                b
            }
        }
        EndgameSpecialty::PawnEndgames => {
            let mut b: f64 = 0.0;
            if mv.promotion().is_some() {
                b += 24.0;
            } else if mv.role() == Role::Pawn {
                if is_passed_pawn_after(&next, landing, mover) {
                    b += 20.0;
                    let deep = match mover {
                        Color::White => landing.rank() >= Rank::Sixth,
                        Color::Black => landing.rank() <= Rank::Third,
                    };
                    if deep {
                        b += 6.0;
                    }
                } else {
                    b += 6.0;
                }
            } else if moved_role == Role::King {
                if let Some(from_sq) = mv.from() {
                    if center_distance(landing) < center_distance(from_sq) {
                        b += 16.0;
                    } else {
                        let advancing = match mover {
                            Color::White => landing.rank() > from_sq.rank(),
                            Color::Black => landing.rank() < from_sq.rank(),
                        };
                        if advancing {
                            b += 10.0;
                        }
                    }
                }
            }
            b
        }
        EndgameSpecialty::KnightForks => {
            if moved_role != Role::Knight {
                0.0
            } else {
                let mut b: f64 = 0.0;
                let attacks = board.attacks_from(landing);
                let opp_non_pawns = (attacks & board.by_color(opp) & !board.pawns()).count();
                if opp_non_pawns >= 2 {
                    b += 24.0;
                }
                if gives_check {
                    b += 14.0;
                }
                // Reward strong central knight outposts.
                if center_distance(landing) <= 1 {
                    b += 12.0;
                }
                b
            }
        }
        EndgameSpecialty::BackRankAndQueens => {
            let mut b: f64 = 0.0;
            let opp_back_rank = match opp {
                Color::White => Rank::First,
                Color::Black => Rank::Eighth,
            };
            if matches!(moved_role, Role::Queen | Role::Rook) {
                if landing.rank() == opp_back_rank {
                    b += 20.0;
                }
                if gives_check {
                    b += 16.0;
                }
            } else if mv.promotion() == Some(Role::Queen) {
                b += 22.0;
            }
            b
        }
        EndgameSpecialty::BishopPair => {
            let own_bishops_before = (pos.board().bishops() & pos.board().by_color(mover)).count();
            if moved_role == Role::Bishop {
                let mut b: f64 = 0.0;
                // Slightly discourage giving up the bishop pair for a knight when options are close.
                if own_bishops_before >= 2 && mv.capture() == Some(Role::Knight) {
                    b -= 10.0;
                } else {
                    let attacks = board.attacks_from(landing);
                    let active_targets = (attacks & board.by_color(opp)).count();
                    if center_distance(landing) <= 1 {
                        b += 12.0;
                    }
                    if active_targets >= 1 {
                        b += 10.0;
                    }
                    if gives_check {
                        b += 8.0;
                    }
                }
                b
            } else {
                0.0
            }
        }
    };

    bonus.clamp(-12.0, 26.0)
}

/// Landing square of the primary active piece after `mv` is played.
/// For castling, returns the rook's landing square (`f1`/`d1`/`f8`/`d8`).
fn moved_landing_square(mv: &Move, mover: Color) -> Square {
    match *mv {
        Move::Castle { king, rook } => {
            let rank = match mover {
                Color::White => Rank::First,
                Color::Black => Rank::Eighth,
            };
            let rook_file = if rook.file() > king.file() {
                File::F
            } else {
                File::D
            };
            Square::from_coords(rook_file, rank)
        }
        _ => mv.to(),
    }
}

fn slider_attacks(role: Role, sq: Square, occupied: Bitboard) -> Bitboard {
    match role {
        Role::Bishop => bishop_attacks(sq, occupied),
        Role::Rook => rook_attacks(sq, occupied),
        Role::Queen => queen_attacks(sq, occupied),
        _ => Bitboard::EMPTY,
    }
}

/// Bounded centipawn bias (`0.0..=32.0`) nudging comparable candidate moves toward
/// positions that test the user's recurring tactical weakness motifs.
fn weakness_motif_bias_cp(pos: &Chess, mv: &Move, target_motifs: &[String]) -> f64 {
    if target_motifs.is_empty() {
        return 0.0;
    }

    let mut want_fork = false;
    let mut want_pin_skewer = false;
    let mut want_back_rank = false;
    let mut want_hanging = false;
    let mut want_discovered_check = false;

    for raw in target_motifs {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fork" | "knight_fork" | "double_attack" => want_fork = true,
            "pin" | "skewer" => want_pin_skewer = true,
            "back_rank" | "back_rank_weakness" => want_back_rank = true,
            "hanging" | "hanging_piece" | "undefended" | "overloaded_defender" => {
                want_hanging = true;
            }
            "discovered"
            | "discovered_attack"
            | "check"
            | "missed_mate"
            | "missed_forcing_move" => {
                want_discovered_check = true;
            }
            _ => {}
        }
    }

    if !(want_fork || want_pin_skewer || want_back_rank || want_hanging || want_discovered_check) {
        return 0.0;
    }

    let mover = pos.turn();
    let opp = !mover;
    let mut next = pos.clone();
    next.play_unchecked(mv);
    let board = next.board();
    let occ = board.occupied();
    let opp_pieces = board.by_color(opp);
    let mover_pieces = board.by_color(mover);
    let opp_king_sq = board.king_of(opp);
    let gives_check = next.is_check();

    let landing = moved_landing_square(mv, mover);
    let moved_role = board.role_at(landing).unwrap_or_else(|| mv.role());
    let attacks = board.attacks_from(landing);

    let mut bonus = 0.0;

    // 1. Fork / double attack: moved piece attacks 2+ enemy non-pawn pieces (including king).
    if want_fork {
        let non_pawn_targets = (attacks & opp_pieces & !board.pawns()).count();
        if non_pawn_targets >= 2 {
            bonus += if moved_role == Role::Knight || gives_check {
                28.0
            } else {
                24.0
            };
        }
    }

    // 2. Pin / skewer: sliding piece aligns on a ray with the enemy King or Queen.
    if want_pin_skewer && matches!(moved_role, Role::Bishop | Role::Rook | Role::Queen) {
        let empty_rays = slider_attacks(moved_role, landing, Bitboard::EMPTY);
        let royals = opp_pieces & (board.kings() | board.queens());
        let aligned_royals = empty_rays & royals;
        if !aligned_royals.is_empty() {
            let mut best_pin_bonus: f64 = 0.0;
            for royal_sq in aligned_royals {
                let blockers = between(landing, royal_sq) & occ;
                let ray_bonus = if blockers.is_empty()
                    || (blockers.count() == 1 && !(blockers & opp_pieces).is_empty())
                {
                    26.0
                } else if (blockers & mover_pieces).is_empty() {
                    18.0
                } else {
                    10.0
                };
                best_pin_bonus = best_pin_bonus.max(ray_bonus);
            }
            bonus += best_pin_bonus;
        }
    }

    // 3. Back-rank weakness: rook/queen check or push toward opponent's back rank when king is there.
    if want_back_rank && matches!(moved_role, Role::Rook | Role::Queen) {
        let opp_back_rank = match opp {
            Color::White => Rank::First,
            Color::Black => Rank::Eighth,
        };
        if opp_king_sq.is_some_and(|k| k.rank() == opp_back_rank) {
            let mut br_bonus: f64 = 0.0;
            if gives_check && landing.rank() == opp_back_rank {
                br_bonus = br_bonus.max(30.0);
            } else if gives_check || landing.rank() == opp_back_rank {
                br_bonus = br_bonus.max(24.0);
            }
            let back_rank_bb = Bitboard::from_rank(opp_back_rank);
            if !(attacks & back_rank_bb).is_empty() {
                br_bonus = br_bonus.max(18.0);
            }
            if let Some(from_sq) = mv.from() {
                let advancing = match mover {
                    Color::White => landing.rank() > from_sq.rank(),
                    Color::Black => landing.rank() < from_sq.rank(),
                };
                if advancing {
                    br_bonus = br_bonus.max(14.0);
                }
            }
            bonus += br_bonus;
        }
    }

    // 4. Hanging piece / undefended / capture tension.
    if want_hanging {
        let mut hang_bonus: f64 = if mv.is_capture() { 12.0 } else { 0.0 };
        for sq in attacks & opp_pieces {
            let Some(role) = board.role_at(sq) else {
                continue;
            };
            if role == Role::King {
                continue;
            }
            let undefended = board.attacks_to(sq, opp, occ).is_empty();
            if undefended && role != Role::Pawn {
                hang_bonus = hang_bonus.max(24.0);
            } else if undefended {
                hang_bonus = hang_bonus.max(14.0);
            } else if role != Role::Pawn {
                hang_bonus = hang_bonus.max(10.0);
            }
        }
        bonus += hang_bonus;
    }

    // 5. Discovered attack / forcing check / attacks near enemy king.
    if want_discovered_check {
        let mut dc_bonus: f64 = 0.0;
        if gives_check {
            let direct_check = opp_king_sq.is_some_and(|k| attacks.contains(k));
            dc_bonus = dc_bonus.max(if direct_check { 20.0 } else { 28.0 });
        }
        if let Some(k_sq) = opp_king_sq {
            let king_zone = king_attacks(k_sq) | Bitboard::from_square(k_sq);
            if !(attacks & king_zone).is_empty() {
                dc_bonus = dc_bonus.max(14.0);
            }
        }
        if let Some(from_sq) = mv.from() {
            let before_board = pos.board();
            let before_occ = before_board.occupied();
            let sliders_behind = before_board.attacks_to(from_sq, mover, before_occ)
                & (before_board.bishops() | before_board.rooks() | before_board.queens());
            for slider_sq in sliders_behind {
                if slider_sq == from_sq || slider_sq == landing {
                    continue;
                }
                let newly_attacked = (board.attacks_from(slider_sq)
                    & !before_board.attacks_from(slider_sq))
                    & opp_pieces
                    & !board.pawns();
                if !newly_attacked.is_empty() {
                    dc_bonus = dc_bonus.max(22.0);
                    break;
                }
            }
        }
        bonus += dc_bonus;
    }

    bonus.clamp(0.0, 32.0)
}

/// Select a human-like move from Stockfish MultiPV `variations`.
///
/// Models realistic human play across `600..=2600` Elo:
/// - Spots immediate mate-in-1 and obvious recaptures reliably.
/// - Avoids nonsensical self-mates or absurd blunders in quiet positions.
/// - Produces realistic inaccuracies in quiet positions and complexity-triggered
///   tactical oversights in sharp positions (large gap between PV1 and PV2).
/// - Applies [`BotStyle`] preferences (`Balanced`, `Aggressive`, `Solid`).
pub fn select_human_move(
    pos: &Chess,
    variations: &[Variation],
    elo: u32,
    style: BotStyle,
    last_opp_capture_sq: Option<Square>,
    seed: u64,
) -> Option<String> {
    select_human_move_with_options(
        pos,
        variations,
        elo,
        style,
        &BotSelectionOptions {
            last_opp_capture_sq,
            ..Default::default()
        },
        seed,
    )
}

/// Select a human-like move from Stockfish MultiPV `variations` with optional time-pressure
/// Elo degradation and adaptive weakness-motif steering.
pub fn select_human_move_with_options(
    pos: &Chess,
    variations: &[Variation],
    elo: u32,
    style: BotStyle,
    opts: &BotSelectionOptions<'_>,
    seed: u64,
) -> Option<String> {
    let effective_elo = elo
        .saturating_sub(opts.time_pressure_elo_penalty)
        .clamp(600, 2600);
    let profile = EloProfile::for_elo(effective_elo);

    // Extract legal unique candidate moves in MultiPV order.
    let mut candidates: Vec<(String, Move, Score, i32)> = Vec::new();
    for var in variations {
        let Some(first_uci) = var.pv.first() else {
            continue;
        };
        if candidates.iter().any(|(u, _, _, _)| u == first_uci) {
            continue;
        }
        let Ok(uci) = first_uci.parse::<Uci>() else {
            continue;
        };
        let Ok(mv) = uci.to_move(pos) else {
            continue;
        };
        candidates.push((
            first_uci.clone(),
            mv,
            var.score,
            var.score.to_cp_side_to_move(),
        ));
    }

    if candidates.is_empty() {
        return None;
    }
    if candidates.len() == 1 {
        return Some(candidates[0].0.clone());
    }

    // Ensure sorted best-first by centipawn score.
    candidates.sort_by_key(|b| std::cmp::Reverse(b.3));

    let best = &candidates[0];
    let best_cp = best.3;

    // 1. Mate-in-1 recognition: humans almost never miss an immediate checkmate.
    if matches!(best.2, Score::Mate(1))
        && rand_unit(seed ^ 0x1111_2222) < profile.mate_in_one_find_prob
    {
        return Some(best.0.clone());
    }

    // 2. Obvious recapture recognition: if opponent just captured on `sq` and PV1 recaptures
    // on `sq`, humans play the recapture automatically at a very high rate.
    if let Some(cap_sq) = opts.last_opp_capture_sq {
        if best.1.is_capture()
            && best.1.to() == cap_sq
            && rand_unit(seed ^ 0x3333_4444) < profile.obvious_recapture_prob
        {
            return Some(best.0.clone());
        }
    }

    // 3. Filter out walking into forced mate when a non-mated move exists (except very low Elo).
    let best_is_getting_mated = matches!(best.2, Score::Mate(m) if m <= 0);
    let safe_pool: Vec<(String, Move, Score, i32)> =
        if !best_is_getting_mated && profile.elo >= 1000 {
            let non_mate: Vec<_> = candidates
                .iter()
                .filter(|(_, _, sc, _)| !matches!(sc, Score::Mate(m) if *m <= 0))
                .cloned()
                .collect();
            if non_mate.is_empty() {
                candidates
            } else {
                non_mate
            }
        } else {
            candidates
        };

    if safe_pool.len() == 1 {
        return Some(safe_pool[0].0.clone());
    }

    // 4. Complexity / sharpness check:
    // If PV1 is uniquely strong (PV1 - PV2 >= 150 cp) and not an obvious recapture / mate-in-1,
    // a human at this Elo may miss the tactical shot with probability `sharp_tactical_miss_prob`
    // and instead choose among PV2..PVk (the "natural non-tactical" continuations).
    let endgame_specialist_active =
        opts.endgame_specialty != EndgameSpecialty::None && is_endgame_position(pos);
    let endgame_tighten = if endgame_specialist_active { 0.55 } else { 1.0 };

    let second_cp = safe_pool[1].3;
    let pv1_gap = best_cp.saturating_sub(second_cp);
    let effective_sharp_miss_prob = profile.sharp_tactical_miss_prob * endgame_tighten;
    let sharp_miss_triggered =
        pv1_gap >= 150 && rand_unit(seed ^ 0x5555_6666) < effective_sharp_miss_prob;

    let style_loss_scale = match style {
        BotStyle::Solid => 0.80,
        BotStyle::Positional => 0.85,
        BotStyle::Balanced => 1.00,
        BotStyle::Aggressive => 1.15,
        BotStyle::Tricky => 1.20,
    };
    let loss_cap = ((profile.max_acceptable_loss_cp as f64) * style_loss_scale * endgame_tighten)
        .round()
        .max(15.0) as i32;
    let effective_temp = (profile.temperature_cp * style_loss_scale * endgame_tighten).max(3.0);

    // If a tactical miss triggered, anchor losses against PV2 instead of PV1 so we pick
    // the most human-looking non-refutation move rather than a totally random blunder.
    let (working_pool, anchor_cp): (&[(String, Move, Score, i32)], i32) = if sharp_miss_triggered {
        (&safe_pool[1..], second_cp)
    } else {
        (&safe_pool[..], best_cp)
    };

    let target_motifs: &[String] = opts
        .weakness_profile
        .map(|wp| wp.target_motifs.as_slice())
        .unwrap_or(&[]);

    let mut adjusted_scores: Vec<Option<f64>> = Vec::with_capacity(working_pool.len());
    let mut max_adjusted = f64::NEG_INFINITY;
    for (idx, (_, mv, _, cp)) in working_pool.iter().enumerate() {
        let raw_loss = anchor_cp.saturating_sub(*cp).max(0);
        // Always keep index 0 in the working pool; prune candidates whose loss exceeds the Elo cap.
        if idx > 0 && raw_loss > loss_cap {
            adjusted_scores.push(None);
            continue;
        }
        let motif_bias = if target_motifs.is_empty() {
            0.0
        } else {
            weakness_motif_bias_cp(pos, mv, target_motifs)
        };
        let endgame_bias = if endgame_specialist_active {
            endgame_specialty_bias_cp(pos, mv, opts.endgame_specialty)
        } else {
            0.0
        };
        let trap_bias = if opts.trap_affinity > 0.0 {
            trap_affinity_bias_cp(pos, mv, opts.trap_affinity)
        } else {
            0.0
        };
        // Cap bias so style, endgame specialty, trap affinity, and weakness steering nudge
        // comparable moves without overriding major blunders.
        let bias = (human_move_bias_cp(pos, mv, style) + motif_bias + endgame_bias + trap_bias)
            .clamp(-28.0, 48.0);
        let adj = -(raw_loss as f64) + bias;
        if adj > max_adjusted {
            max_adjusted = adj;
        }
        adjusted_scores.push(Some(adj));
    }

    let weights: Vec<f64> = adjusted_scores
        .into_iter()
        .map(|opt_adj| match opt_adj {
            Some(adj) => ((adj - max_adjusted) / effective_temp).exp(),
            None => 0.0,
        })
        .collect();

    let picked_idx = weighted_pick_index(&weights, seed ^ 0x7777_8888)?;
    working_pool
        .get(picked_idx)
        .map(|(uci, _, _, _)| uci.clone())
}

/// Extract the destination square if `last_uci` played on `pos_before` was a capture.
pub fn last_move_capture_square(pos_before: &Chess, last_uci: &str) -> Option<Square> {
    let uci = last_uci.parse::<Uci>().ok()?;
    let m = uci.to_move(pos_before).ok()?;
    if m.is_capture() {
        Some(m.to())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::fen::Fen;
    use shakmaty::CastlingMode;

    fn chess_from_fen(fen: &str) -> Chess {
        fen.parse::<Fen>()
            .expect("valid fen")
            .into_position(CastlingMode::Standard)
            .expect("valid position")
    }

    fn var(multipv: u32, score: Score, uci: &str) -> Variation {
        Variation {
            multipv,
            depth: 10,
            score,
            pv: vec![uci.to_string()],
        }
    }

    #[test]
    fn elo_profile_scales_monotonically() {
        let p800 = EloProfile::for_elo(800);
        let p1200 = EloProfile::for_elo(1200);
        let p1500 = EloProfile::for_elo(1500);
        let p2000 = EloProfile::for_elo(2000);

        assert!(p800.temperature_cp > p1200.temperature_cp);
        assert!(p1200.temperature_cp > p1500.temperature_cp);
        assert!(p1500.temperature_cp > p2000.temperature_cp);

        assert!(p800.max_acceptable_loss_cp > p1500.max_acceptable_loss_cp);
        assert!(p1500.max_acceptable_loss_cp > p2000.max_acceptable_loss_cp);

        assert!(p800.sharp_tactical_miss_prob > p1500.sharp_tactical_miss_prob);
        assert!(p1500.sharp_tactical_miss_prob > p2000.sharp_tactical_miss_prob);

        assert!(p800.search_depth <= p1500.search_depth);
        assert!(p1500.search_depth <= p2000.search_depth);
        assert_eq!(p1500.lichess_brackets, &[1400, 1600]);
    }

    #[test]
    fn spots_mate_in_one_reliably() {
        // White to move: Qxf7# (Scholar's mate)
        let pos =
            chess_from_fen("r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4");
        let vars = vec![
            var(1, Score::Mate(1), "h5f7"),
            var(2, Score::Centipawns(20), "g1f3"),
            var(3, Score::Centipawns(0), "d2d3"),
        ];
        let mut mate_picks = 0;
        for seed in 1..=200 {
            let chosen = select_human_move(&pos, &vars, 1500, BotStyle::Balanced, None, seed)
                .expect("should pick move");
            if chosen == "h5f7" {
                mate_picks += 1;
            }
        }
        assert!(
            mate_picks >= 195,
            "1500 Elo bot should spot mate-in-1 nearly every time, got {mate_picks}/200"
        );
    }

    #[test]
    fn preserves_obvious_recapture() {
        // After 1. e4 d5 2. exd5, Black's Qxd5 recaptures on d5.
        let pos = chess_from_fen("rnbqkbnr/ppp1pppp/8/3P4/8/8/PPPP1PPP/RNBQKBNR b KQkq - 0 2");
        let vars = vec![
            var(1, Score::Centipawns(0), "d8d5"),
            var(2, Score::Centipawns(-20), "g8f6"),
            var(3, Score::Centipawns(-120), "c7c6"),
        ];
        let mut recaptures = 0;
        for seed in 1..=200 {
            let chosen = select_human_move(
                &pos,
                &vars,
                1400,
                BotStyle::Balanced,
                Some(Square::D5),
                seed,
            )
            .expect("should pick move");
            if chosen == "d8d5" {
                recaptures += 1;
            }
        }
        assert!(
            recaptures >= 190,
            "1400 Elo bot should almost always recapture on d5, got {recaptures}/200"
        );
    }

    #[test]
    fn quiet_position_respects_blunder_cap_at_1500() {
        let pos = Chess::default();
        let vars = vec![
            var(1, Score::Centipawns(30), "e2e4"),
            var(2, Score::Centipawns(20), "d2d4"),
            var(3, Score::Centipawns(-400), "f2f3"),
        ];
        for seed in 1..=200 {
            let chosen = select_human_move(&pos, &vars, 1500, BotStyle::Balanced, None, seed)
                .expect("should pick move");
            assert_ne!(
                chosen, "f2f3",
                "1500 Elo bot must not play a -400cp blunder in a quiet position"
            );
        }
    }

    #[test]
    fn lower_elo_misses_sharp_tactic_more_often_than_higher_elo() {
        let pos = Chess::default();
        // Sharp position: PV1 wins a piece (+320), PV2/PV3 are quiet (+0 / -15).
        let vars = vec![
            var(1, Score::Centipawns(320), "e2e4"),
            var(2, Score::Centipawns(0), "d2d4"),
            var(3, Score::Centipawns(-15), "g1f3"),
        ];
        let mut misses_1000 = 0;
        let mut misses_2100 = 0;
        for seed in 1..=500 {
            if select_human_move(&pos, &vars, 1000, BotStyle::Balanced, None, seed).as_deref()
                != Some("e2e4")
            {
                misses_1000 += 1;
            }
            if select_human_move(&pos, &vars, 2100, BotStyle::Balanced, None, seed).as_deref()
                != Some("e2e4")
            {
                misses_2100 += 1;
            }
        }
        assert!(
            misses_1000 > misses_2100 * 3,
            "1000 Elo ({misses_1000}/500) should miss sharp tactic much more than 2100 ({misses_2100}/500)"
        );
    }

    #[test]
    fn aggressive_style_prefers_checks_and_captures_over_solid() {
        // Position where checking/capturing move and quiet castling are equally evaluated.
        let pos =
            chess_from_fen("r1bqk2r/pppp1ppp/2n2n2/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4");
        let vars = vec![
            var(1, Score::Centipawns(10), "e1g1"), // quiet castle
            var(2, Score::Centipawns(5), "c4f7"),  // aggressive check+capture
        ];
        let mut agg_checks = 0;
        let mut solid_checks = 0;
        for seed in 1..=300 {
            if select_human_move(&pos, &vars, 1400, BotStyle::Aggressive, None, seed).as_deref()
                == Some("c4f7")
            {
                agg_checks += 1;
            }
            if select_human_move(&pos, &vars, 1400, BotStyle::Solid, None, seed).as_deref()
                == Some("c4f7")
            {
                solid_checks += 1;
            }
        }
        assert!(
            agg_checks > solid_checks,
            "Aggressive ({agg_checks}) should pick c4f7+ more often than Solid ({solid_checks})"
        );
    }

    #[test]
    fn offline_elo_book_returns_legal_moves_and_varies_by_rating() {
        // After 1. e4, low Elo plays 1...e5/d5 much more while high Elo plays 1...c5 frequently.
        let pos = chess_from_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1");
        let mut sicilian_low = 0;
        let mut sicilian_high = 0;
        for seed in 1..=400 {
            let m_low = offline_elo_book_move(&pos, 900, seed).expect("low book hit");
            assert!(m_low.parse::<Uci>().unwrap().to_move(&pos).is_ok());
            if m_low == "c7c5" {
                sicilian_low += 1;
            }
            let m_high = offline_elo_book_move(&pos, 1900, seed).expect("high book hit");
            assert!(m_high.parse::<Uci>().unwrap().to_move(&pos).is_ok());
            if m_high == "c7c5" {
                sicilian_high += 1;
            }
        }
        assert!(
            sicilian_high > sicilian_low * 2,
            "1900 Elo ({sicilian_high}/400) should play Sicilian much more than 900 Elo ({sicilian_low}/400)"
        );
    }

    #[test]
    fn weighted_book_move_favors_higher_line_count() {
        let mk = |id: i64, uci: &str| RepertoireMoveRecord {
            id,
            parent_id: 1,
            child_id: id + 10,
            uci: uci.to_string(),
            san: uci.to_string(),
            is_my_move: false,
            source: "manual".to_string(),
            comment: None,
            srs_interval: 1.0,
            srs_ease: 2.5,
            srs_reps: 0,
            srs_due_date: String::new(),
            fsrs_stability: None,
            fsrs_difficulty: None,
            fsrs_last_review: None,
            parent_fen: String::new(),
        };
        let moves = vec![(mk(1, "e7e5"), 200), (mk(2, "a7a6"), 1)];
        let mut e5_count = 0;
        for seed in 1..=200 {
            if select_weighted_book_move(&moves, seed).map(|m| m.uci.as_str()) == Some("e7e5") {
                e5_count += 1;
            }
        }
        assert!(
            e5_count >= 185,
            "heavily weighted mainline e7e5 should dominate over 1-line sideline, got {e5_count}/200"
        );
    }

    #[test]
    fn live_stockfish_human_move_selection_plays_sensible_vienna_reply() {
        let sf = crate::service::find_stockfish_path();
        if sf.contains("mock-stockfish") {
            return;
        }
        let Ok(mut eng) = engine_controller::StockfishEngine::new(&sf) else {
            return;
        };
        // Position after 1. e4 e5 2. Nc3 Nf6 3. f4 d5 4. fxe5 Nxe4 (Vienna Gambit mainline)
        let moves = vec![
            "e2e4".to_string(),
            "e7e5".to_string(),
            "b1c3".to_string(),
            "g8f6".to_string(),
            "f2f4".to_string(),
            "d7d5".to_string(),
            "f4e5".to_string(),
            "f6e4".to_string(),
        ];
        let mut pos = Chess::default();
        for u in &moves {
            let m = u.parse::<Uci>().unwrap().to_move(&pos).unwrap();
            pos.play_unchecked(&m);
        }
        let profile = EloProfile::for_elo(1500);
        let res = eng
            .analyze_moves(
                &moves,
                engine_controller::AnalysisConfig {
                    depth: profile.search_depth,
                    multipv: profile.multipv,
                },
            )
            .expect("Stockfish MultiPV analysis should succeed");
        assert!(
            res.variations.len() >= 3,
            "expected MultiPV variations from real Stockfish, got {}",
            res.variations.len()
        );
        let chosen = select_human_move(&pos, &res.variations, 1500, BotStyle::Balanced, None, 42)
            .expect("should choose legal move");
        assert!(
            chosen.parse::<Uci>().unwrap().to_move(&pos).is_ok(),
            "chosen move {chosen} must be legal"
        );
        // Should pick one of the top real theoretical moves (Nf3, Qf3, d3, d4, Bb5+, Nxe4), not a3/h3/a4!
        assert!(
            !matches!(chosen.as_str(), "a2a3" | "a2a4" | "h2h3" | "h2h4"),
            "1500 Human Elo bot picked nonsensical edge pawn move {chosen}"
        );
    }

    #[test]
    fn bot_mode_parses_spar_weaknesses_aliases() {
        assert_eq!(BotMode::from_str_lossy("spar"), BotMode::SparWeaknesses);
        assert_eq!(
            BotMode::from_str_lossy("  Weaknesses "),
            BotMode::SparWeaknesses
        );
        assert_eq!(
            BotMode::from_str_lossy("spar_weaknesses"),
            BotMode::SparWeaknesses
        );
        assert_eq!(BotMode::from_str_lossy("adaptive"), BotMode::SparWeaknesses);
        assert_eq!(BotMode::SparWeaknesses.as_str(), "spar");
    }

    #[test]
    fn weakness_book_move_heavily_favors_user_deviation_target() {
        let pos = chess_from_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1");
        let mk = |id: i64, uci: &str| RepertoireMoveRecord {
            id,
            parent_id: 1,
            child_id: id + 10,
            uci: uci.to_string(),
            san: uci.to_string(),
            is_my_move: false,
            source: "manual".to_string(),
            comment: None,
            srs_interval: 1.0,
            srs_ease: 2.5,
            srs_reps: 0,
            srs_due_date: String::new(),
            fsrs_stability: None,
            fsrs_difficulty: None,
            fsrs_last_review: None,
            parent_fen: String::new(),
        };

        // Two equally-weighted opponent replies after 1. e4: 1...e5 vs 1...c5.
        let moves = vec![(mk(1, "e7e5"), 20), (mk(2, "c7c5"), 20)];
        // Store full 6-field FEN after 1. e4 c5 to verify 4-field normalization works too.
        let mut after_c5 = pos.clone();
        let c5_mv = "c7c5".parse::<Uci>().unwrap().to_move(&pos).unwrap();
        after_c5.play_unchecked(&c5_mv);
        let c5_fen_6 = Fen::from_position(after_c5, EnPassantMode::Legal).to_string();

        let mut profile = WeaknessSparProfile::default();
        profile.user_deviation_keys.insert(c5_fen_6);

        let mut c5_picks = 0;
        for seed in 1..=300 {
            if select_weakness_book_move(&moves, &pos, &profile, seed).map(|m| m.uci.as_str())
                == Some("c7c5")
            {
                c5_picks += 1;
            }
        }
        // With 5x weight boost on equal base weights, expected share is ~83% (~250/300).
        assert!(
            c5_picks >= 215,
            "deviation-targeting move c7c5 should heavily dominate, got {c5_picks}/300"
        );
    }

    #[test]
    fn time_pressure_elo_penalty_increases_non_pv1_picks() {
        let pos = Chess::default();
        let vars = vec![
            var(1, Score::Centipawns(25), "e2e4"),
            var(2, Score::Centipawns(-20), "d2d4"),
            var(3, Score::Centipawns(-45), "c2c4"),
        ];
        let calm_opts = BotSelectionOptions {
            time_pressure_elo_penalty: 0,
            ..Default::default()
        };
        let panic_opts = BotSelectionOptions {
            time_pressure_elo_penalty: 800,
            ..Default::default()
        };

        let mut calm_non_pv1 = 0;
        let mut panic_non_pv1 = 0;
        for seed in 1..=400 {
            if select_human_move_with_options(
                &pos,
                &vars,
                1900,
                BotStyle::Balanced,
                &calm_opts,
                seed,
            )
            .as_deref()
                != Some("e2e4")
            {
                calm_non_pv1 += 1;
            }
            if select_human_move_with_options(
                &pos,
                &vars,
                1900,
                BotStyle::Balanced,
                &panic_opts,
                seed,
            )
            .as_deref()
                != Some("e2e4")
            {
                panic_non_pv1 += 1;
            }
        }
        assert!(
            panic_non_pv1 > calm_non_pv1 + 60,
            "time-pressure penalty should noticeably raise non-PV1 rate: panic={panic_non_pv1}/400 vs calm={calm_non_pv1}/400"
        );
    }

    #[test]
    fn maia_spar_selects_plausible_weakness_target_deterministically() {
        let pos = chess_from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1");
        let candidates = vec![
            engine_controller::maia::MaiaCandidate {
                uci: "e2e4".into(),
                probability: 0.60,
            },
            engine_controller::maia::MaiaCandidate {
                uci: "d2d4".into(),
                probability: 0.35,
            },
            engine_controller::maia::MaiaCandidate {
                uci: "g1f3".into(),
                probability: 0.05,
            },
        ];
        let mut profile = WeaknessSparProfile::default();
        profile
            .target_opponent_ucis
            .insert(position_key_4(&pos), vec!["d2d4".into()]);
        let first = select_weakness_maia_move(&candidates, &pos, &profile, 47)
            .expect("candidate should be chosen");
        let second = select_weakness_maia_move(&candidates, &pos, &profile, 47)
            .expect("candidate should be chosen");
        assert_eq!(first, "d2d4");
        assert_eq!(first, second);
        assert!(candidates.iter().any(|candidate| candidate.uci == first));
    }

    #[test]
    fn maia_spar_ignores_below_floor_steering_candidate() {
        let pos = chess_from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1");
        let candidates = vec![
            engine_controller::maia::MaiaCandidate {
                uci: "e2e4".into(),
                probability: 0.60,
            },
            engine_controller::maia::MaiaCandidate {
                uci: "d2d4".into(),
                probability: 0.35,
            },
            engine_controller::maia::MaiaCandidate {
                uci: "g1f3".into(),
                probability: 0.05,
            },
        ];
        let mut profile = WeaknessSparProfile::default();
        profile
            .target_opponent_ucis
            .insert(position_key_4(&pos), vec!["g1f3".into()]);
        assert_eq!(
            select_weakness_maia_move(&candidates, &pos, &profile, 3).as_deref(),
            Some("e2e4")
        );
    }

    #[test]
    fn weakness_profile_nudges_fork_and_back_rank_while_obeying_blunder_cap() {
        // 1) Fork steering: White knight on b5 can fork king on e8 and rook on a8 via Nc7+.
        let fork_pos = chess_from_fen("r3k3/ppp2ppp/8/1N6/8/8/PPP2PPP/4K3 w q - 0 1");
        let fork_vars = vec![
            var(1, Score::Centipawns(15), "e1d2"),
            var(2, Score::Centipawns(10), "b5c7"), // Knight fork
            var(3, Score::Centipawns(-400), "b5a7"), // Blunder far beyond quiet loss cap
        ];
        let fork_profile = WeaknessSparProfile {
            target_motifs: vec!["fork".to_string()],
            ..Default::default()
        };
        let plain_opts = BotSelectionOptions::default();
        let fork_opts = BotSelectionOptions {
            weakness_profile: Some(&fork_profile),
            ..Default::default()
        };

        let mut plain_fork_picks = 0;
        let mut targeted_fork_picks = 0;
        for seed in 1..=300 {
            let plain = select_human_move_with_options(
                &fork_pos,
                &fork_vars,
                1500,
                BotStyle::Balanced,
                &plain_opts,
                seed,
            )
            .expect("should pick move");
            if plain == "b5c7" {
                plain_fork_picks += 1;
            }
            let targeted = select_human_move_with_options(
                &fork_pos,
                &fork_vars,
                1500,
                BotStyle::Balanced,
                &fork_opts,
                seed,
            )
            .expect("should pick move");
            assert_ne!(
                targeted, "b5a7",
                "fork steering must still obey quiet blunder cap at 1500 Elo"
            );
            if targeted == "b5c7" {
                targeted_fork_picks += 1;
            }
        }
        assert!(
            targeted_fork_picks > plain_fork_picks + 25,
            "fork weakness profile should steer toward b5c7: targeted={targeted_fork_picks}/300 vs plain={plain_fork_picks}/300"
        );

        // 2) Back-rank steering + blunder cap enforcement on a back-rank check that is a blunder.
        let br_pos = chess_from_fen("6k1/5pp1/7p/8/8/8/5PPP/3R2K1 w - - 0 1");
        let br_vars = vec![
            var(1, Score::Centipawns(15), "g1f1"),
            var(2, Score::Centipawns(10), "d1d8"), // Back-rank check
            var(3, Score::Centipawns(-420), "d1d6"), // Blunder beyond cap
        ];
        let br_profile = WeaknessSparProfile {
            target_motifs: vec!["back_rank_weakness".to_string()],
            ..Default::default()
        };
        let br_opts = BotSelectionOptions {
            weakness_profile: Some(&br_profile),
            ..Default::default()
        };

        let mut plain_br_picks = 0;
        let mut targeted_br_picks = 0;
        for seed in 1..=300 {
            if select_human_move_with_options(
                &br_pos,
                &br_vars,
                1500,
                BotStyle::Balanced,
                &plain_opts,
                seed,
            )
            .as_deref()
                == Some("d1d8")
            {
                plain_br_picks += 1;
            }
            let targeted = select_human_move_with_options(
                &br_pos,
                &br_vars,
                1500,
                BotStyle::Balanced,
                &br_opts,
                seed,
            )
            .expect("should pick move");
            assert_ne!(
                targeted, "d1d6",
                "back-rank steering must still obey quiet blunder cap at 1500 Elo"
            );
            if targeted == "d1d8" {
                targeted_br_picks += 1;
            }
        }
        assert!(
            targeted_br_picks > plain_br_picks + 25,
            "back_rank_weakness profile should steer toward d1d8: targeted={targeted_br_picks}/300 vs plain={plain_br_picks}/300"
        );

        // Even if the back-rank check itself is evaluated as a -400cp blunder in a quiet position,
        // the quiet blunder cap rejects it regardless of the motif bonus.
        let blunder_br_vars = vec![
            var(1, Score::Centipawns(20), "g1f1"),
            var(2, Score::Centipawns(10), "h2h3"),
            var(3, Score::Centipawns(-400), "d1d8"),
        ];
        for seed in 1..=200 {
            let chosen = select_human_move_with_options(
                &br_pos,
                &blunder_br_vars,
                1500,
                BotStyle::Balanced,
                &br_opts,
                seed,
            )
            .expect("should pick move");
            assert_ne!(
                chosen, "d1d8",
                "weakness steering must NEVER override the quiet blunder cap even when the blunder matches the motif"
            );
        }
    }

    #[test]
    fn tricky_and_positional_styles_round_trip_and_bias_moves() {
        assert_eq!(BotStyle::from_str_lossy("tricky"), BotStyle::Tricky);
        assert_eq!(BotStyle::from_str_lossy("gambit"), BotStyle::Tricky);
        assert_eq!(BotStyle::from_str_lossy("positional"), BotStyle::Positional);
        assert_eq!(BotStyle::Tricky.as_str(), "Tricky");
        assert_eq!(BotStyle::Positional.as_str(), "Positional");

        // Compare Tricky + high trap_affinity vs Positional on an equal sharp sacrifice vs quiet move.
        let pos =
            chess_from_fen("r1bqk2r/pppp1ppp/2n2n2/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4");
        let vars = vec![
            var(1, Score::Centipawns(15), "e1g1"), // quiet castle
            var(2, Score::Centipawns(10), "c4f7"), // sharp check + capture
        ];
        let tricky_opts = BotSelectionOptions {
            trap_affinity: 0.9,
            ..Default::default()
        };
        let pos_opts = BotSelectionOptions::default();

        let mut tricky_sharp = 0;
        let mut positional_sharp = 0;
        for seed in 1..=300 {
            if select_human_move_with_options(
                &pos,
                &vars,
                1400,
                BotStyle::Tricky,
                &tricky_opts,
                seed,
            )
            .as_deref()
                == Some("c4f7")
            {
                tricky_sharp += 1;
            }
            if select_human_move_with_options(
                &pos,
                &vars,
                1400,
                BotStyle::Positional,
                &pos_opts,
                seed,
            )
            .as_deref()
                == Some("c4f7")
            {
                positional_sharp += 1;
            }
        }
        assert!(
            tricky_sharp > positional_sharp + 60,
            "Tricky+trap_affinity ({tricky_sharp}/300) should pick sharp c4f7+ much more than Positional ({positional_sharp}/300)"
        );
    }

    #[test]
    fn endgame_specialist_plays_tighter_and_favors_signature_moves() {
        // Pure rook endgame: 6 total pieces (well inside endgame threshold).
        let rook_endgame = chess_from_fen("6k1/5ppp/8/8/8/8/4PPPP/3R2K1 w - - 0 35");
        assert!(is_endgame_position(&rook_endgame));

        // 1) Precision test: PV1 (+220) vs PV2 (0) sharp endgame tactic.
        let sharp_vars = vec![
            var(1, Score::Centipawns(220), "d1d7"),
            var(2, Score::Centipawns(0), "g1f1"),
            var(3, Score::Centipawns(-25), "h2h3"),
        ];
        let plain_opts = BotSelectionOptions::default();
        let rook_opts = BotSelectionOptions {
            endgame_specialty: EndgameSpecialty::RookActivity,
            ..Default::default()
        };

        let mut plain_pv1 = 0;
        let mut spec_pv1 = 0;
        for seed in 1..=500 {
            if select_human_move_with_options(
                &rook_endgame,
                &sharp_vars,
                1100,
                BotStyle::Balanced,
                &plain_opts,
                seed,
            )
            .as_deref()
                == Some("d1d7")
            {
                plain_pv1 += 1;
            }
            if select_human_move_with_options(
                &rook_endgame,
                &sharp_vars,
                1100,
                BotStyle::Balanced,
                &rook_opts,
                seed,
            )
            .as_deref()
                == Some("d1d7")
            {
                spec_pv1 += 1;
            }
        }
        assert!(
            spec_pv1 > plain_pv1 + 40,
            "RookActivity specialist ({spec_pv1}/500) should find endgame PV1 significantly more often than non-specialist ({plain_pv1}/500)"
        );

        // 2) Specialty theme preference: equal eval between Rd7 (7th rank + open file) and Kf1.
        let equal_vars = vec![
            var(1, Score::Centipawns(15), "g1f1"),
            var(2, Score::Centipawns(10), "d1d7"),
        ];
        let mut plain_rd7 = 0;
        let mut spec_rd7 = 0;
        for seed in 1..=300 {
            if select_human_move_with_options(
                &rook_endgame,
                &equal_vars,
                1400,
                BotStyle::Balanced,
                &plain_opts,
                seed,
            )
            .as_deref()
                == Some("d1d7")
            {
                plain_rd7 += 1;
            }
            if select_human_move_with_options(
                &rook_endgame,
                &equal_vars,
                1400,
                BotStyle::Balanced,
                &rook_opts,
                seed,
            )
            .as_deref()
                == Some("d1d7")
            {
                spec_rd7 += 1;
            }
        }
        assert!(
            spec_rd7 > plain_rd7 + 40,
            "RookActivity specialist ({spec_rd7}/300) should prefer Rd7 over plain ({plain_rd7}/300)"
        );

        // 3) PawnEndgames specialty: prefers pushing a passed pawn or centralizing the king.
        let pawn_endgame = chess_from_fen("6k1/7p/8/3P4/8/8/6PP/6K1 w - - 0 40");
        let pawn_vars = vec![
            var(1, Score::Centipawns(20), "g2g3"),
            var(2, Score::Centipawns(15), "d5d6"), // Passed pawn push
        ];
        let pawn_opts = BotSelectionOptions {
            endgame_specialty: EndgameSpecialty::PawnEndgames,
            ..Default::default()
        };
        let mut plain_pass = 0;
        let mut spec_pass = 0;
        for seed in 1..=300 {
            if select_human_move_with_options(
                &pawn_endgame,
                &pawn_vars,
                1400,
                BotStyle::Balanced,
                &plain_opts,
                seed,
            )
            .as_deref()
                == Some("d5d6")
            {
                plain_pass += 1;
            }
            if select_human_move_with_options(
                &pawn_endgame,
                &pawn_vars,
                1400,
                BotStyle::Balanced,
                &pawn_opts,
                seed,
            )
            .as_deref()
                == Some("d5d6")
            {
                spec_pass += 1;
            }
        }
        assert!(
            spec_pass > plain_pass + 30,
            "PawnEndgames specialist ({spec_pass}/300) should prefer passed pawn d5d6 over plain ({plain_pass}/300)"
        );
    }
}
