//! Puzzles from the user's own games.
//!
//! Pipeline (all chess rules through `shakmaty`, all evaluation from Stockfish):
//!
//! 1. [`find_candidates`] (pure) scans a game's stored per-ply eval losses and flags the
//!    user's plies that either blundered (loss >= [`BLUNDER_LOSS`] cp; a missed forced mate
//!    is a huge loss because mate scores clamp to +-10000) or failed to punish an opponent
//!    blunder on the previous ply (loss >= [`MISSED_PUNISH_LOSS`] after an opponent loss
//!    >= [`BLUNDER_LOSS`]).
//! 2. [`build_puzzle`] (pure over a [`LineOracle`]) re-searches the position BEFORE the
//!    user's move with MultiPV=2. The best move must be clearly unique: >= `min_gap` cp
//!    better than the second line, or a mate where the second line does not mate. Like the
//!    Lichess generator it then keeps appending (opponent best reply, user's next move) while
//!    each further user move is again the only clearly winning one, and stops once the
//!    advantage is decided (>= `decided_cp`, mate excluded) or the cap is hit. The stored
//!    solution always starts and ends with a user move.
//! 3. [`ForgeService::make_game_puzzles`] drives it over the whole game library, analyzing
//!    games that have no evals yet, and stores results idempotently (`source = 'own'`).
//!
//! Rating heuristic ([`estimate_rating`]): `1100 + 125 per extra user move`, `+100` when the
//! first move is quiet (no capture/check), `-200` for a one-move mate, `+(300-gap)/3`
//! (narrow margins are harder to see, 0..100) and `-(swing-200)/10` where swing is the
//! user's eval loss capped at 1200 (huge blunders are more obvious, 0..100); clamped to
//! 600..=2600.

use crate::service::{fnv1a_64, side_to_move_label, ForgeService};
use crate::{tactical, tree};
use db_manager::PuzzleRecord;
use engine_controller::{AnalysisConfig, Score, StockfishEngine};
use serde::{Deserialize, Serialize};
use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, EnPassantMode, Position, Role};
use std::sync::atomic::{AtomicBool, Ordering};

/// Eval loss (cp) that makes a move a blunder worth a puzzle.
pub const BLUNDER_LOSS: i32 = 200;
/// Eval loss (cp) of a user move after an opponent blunder that counts as "missed it".
pub const MISSED_PUNISH_LOSS: i32 = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Blunder,
    MissedPunish,
}

/// One stored ply of an analyzed game (`fen` is the position BEFORE `played_uci`).
#[derive(Debug, Clone)]
pub struct PlyData {
    pub ply: u32,
    pub fen: String,
    pub played_uci: String,
    pub loss: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub index: usize,
    pub ply: u32,
    pub origin: Origin,
    pub loss: i32,
}

/// User plies worth turning into a puzzle. `user_side` is "White" or "Black".
pub fn find_candidates(plies: &[PlyData], user_side: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    for (i, p) in plies.iter().enumerate() {
        if side_to_move_label(&p.fen) != user_side {
            continue;
        }
        let Some(loss) = p.loss else { continue };
        let opp_blundered_before = i > 0
            && side_to_move_label(&plies[i - 1].fen) != user_side
            && plies[i - 1].loss.is_some_and(|l| l >= BLUNDER_LOSS);
        let origin = if opp_blundered_before && loss >= MISSED_PUNISH_LOSS {
            Origin::MissedPunish
        } else if loss >= BLUNDER_LOSS {
            Origin::Blunder
        } else {
            continue;
        };
        out.push(Candidate {
            index: i,
            ply: p.ply,
            origin,
            loss,
        });
    }
    out
}

/// One engine line, from the mover's point of view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalLine {
    pub cp: i32,
    /// `Some(n)` with n > 0: mover mates in n; n <= 0: mover is mated.
    pub mate: Option<i32>,
    pub pv: Vec<String>,
}

impl EvalLine {
    fn mates_for_mover(&self) -> bool {
        self.mate.is_some_and(|m| m > 0)
    }
    fn first_move(&self) -> Option<&str> {
        self.pv.first().map(String::as_str)
    }
}

/// Source of MultiPV lines (Stockfish in production, a script in tests).
pub trait LineOracle {
    fn lines(&mut self, fen: &str, multipv: u32) -> Result<Vec<EvalLine>, String>;
}

/// Fixed-depth Stockfish oracle.
pub struct EngineOracle<'a> {
    pub engine: &'a mut StockfishEngine,
    pub depth: u32,
}

impl LineOracle for EngineOracle<'_> {
    fn lines(&mut self, fen: &str, multipv: u32) -> Result<Vec<EvalLine>, String> {
        let res = self.engine.analyze_fen(
            fen,
            AnalysisConfig {
                depth: self.depth,
                multipv,
            },
        )?;
        Ok(res
            .variations
            .into_iter()
            .map(|v| EvalLine {
                cp: v.score.to_cp_side_to_move(),
                mate: match v.score {
                    Score::Mate(m) => Some(m),
                    Score::Centipawns(_) => None,
                },
                pv: v.pv,
            })
            .collect())
    }
}

#[derive(Debug, Clone)]
pub struct PuzzleConfig {
    /// Required lead of the best move over the second best (cp).
    pub min_gap: i32,
    /// Maximum number of user moves in a solution.
    pub max_user_moves: usize,
    /// Best line must be at least this good (cp) - a lost position makes a poor puzzle.
    pub min_start_cp: i32,
    /// Above this (non-mate) the position was already decided before the mistake.
    pub max_start_cp: i32,
    /// Stop extending once the user's eval after their move reaches this (non-mate).
    pub decided_cp: i32,
}

impl Default for PuzzleConfig {
    fn default() -> Self {
        Self {
            min_gap: 150,
            max_user_moves: 5,
            min_start_cp: -50,
            max_start_cp: 1500,
            decided_cp: 900,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltPuzzle {
    pub fen: String,
    /// UCI moves from the user's side: user, reply, user, ... always ending on a user move.
    pub solution: Vec<String>,
    pub themes: Vec<String>,
    pub rating: i32,
}

fn parse_pos(fen: &str) -> Option<Chess> {
    fen.parse::<Fen>()
        .ok()?
        .into_position(CastlingMode::Standard)
        .ok()
}

fn fen_of(pos: &Chess) -> String {
    Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string()
}

fn play_uci(pos: &Chess, uci: &str) -> Option<Chess> {
    let m = uci.parse::<Uci>().ok()?.to_move(pos).ok()?;
    pos.clone().play(&m).ok()
}

/// Is `best` clearly the only good move?
fn is_unique(best: &EvalLine, second: Option<&EvalLine>, min_gap: i32) -> bool {
    let Some(second) = second else {
        return false; // a single legal move is not a puzzle
    };
    if best.mates_for_mover() {
        return !second.mates_for_mover();
    }
    best.cp - second.cp >= min_gap
}

/// Rating estimate, see the module docs.
pub fn estimate_rating(
    user_moves: usize,
    quiet_first_move: bool,
    mate_in_one: bool,
    gap: i32,
    loss: i32,
) -> i32 {
    let mut r = 1100 + 125 * (user_moves.max(1) as i32 - 1);
    if quiet_first_move {
        r += 100;
    }
    if mate_in_one {
        r -= 200;
    }
    r += (300 - gap.clamp(0, 300)) / 3;
    r -= (loss.clamp(200, 1200) - 200) / 10;
    r.clamp(600, 2600)
}

fn non_pawn_value(pos: &Chess) -> i32 {
    let b = pos.board();
    [
        (Role::Queen, 9),
        (Role::Rook, 5),
        (Role::Bishop, 3),
        (Role::Knight, 3),
    ]
    .iter()
    .map(|(r, v)| b.by_role(*r).count() as i32 * v)
    .sum()
}

/// Lichess-style phase key(s): opening / middlegame / endgame (+ endgame type).
fn phase_themes(pos: &Chess) -> Vec<&'static str> {
    if pos.fullmoves().get() <= 10 {
        return vec!["opening"];
    }
    if non_pawn_value(pos) > 24 {
        return vec!["middlegame"];
    }
    let b = pos.board();
    let has = |r: Role| b.by_role(r).any();
    let (q, r, bi, n) = (
        has(Role::Queen),
        has(Role::Rook),
        has(Role::Bishop),
        has(Role::Knight),
    );
    let kind = match (q, r, bi, n) {
        (false, false, false, false) => Some("pawnEndgame"),
        (false, true, false, false) => Some("rookEndgame"),
        (false, false, true, false) => Some("bishopEndgame"),
        (false, false, false, true) => Some("knightEndgame"),
        (true, false, false, false) => Some("queenEndgame"),
        (true, true, false, false) => Some("queenRookEndgame"),
        _ => None,
    };
    let mut v = vec!["endgame"];
    v.extend(kind);
    v
}

/// Map `tactical` motifs of the missed move to Lichess keys.
fn lichess_key_for_motif(motif: &str, mate: bool) -> Option<&'static str> {
    match motif {
        "fork" => Some("fork"),
        "pin" => Some("pin"),
        "skewer" => Some("skewer"),
        "hanging_piece" => Some("hangingPiece"),
        "back_rank_weakness" if mate => Some("backRankMate"),
        _ => None,
    }
}

fn themes_for(
    fen: &str,
    played_uci: &str,
    solution: &[String],
    first_best_cp: i32,
    first_mates: bool,
) -> Vec<String> {
    let mut t: Vec<String> = Vec::new();
    let Some(start) = parse_pos(fen) else {
        return t;
    };
    // Replay for the final position and promotions.
    let mut pos = start.clone();
    let mut promotes = false;
    for u in solution {
        let Some(m) = u.parse::<Uci>().ok().and_then(|u| u.to_move(&pos).ok()) else {
            break;
        };
        promotes |= m.is_promotion();
        pos.play_unchecked(&m);
    }
    let mate = pos.is_checkmate();
    let user_moves = solution.len().div_ceil(2);

    if let Some(d) = tactical::scrutinize_mistake(fen, played_uci, &solution[0]) {
        let mut motifs = vec![d.primary_motif];
        motifs.extend(d.secondary_motifs.iter().copied());
        for m in motifs {
            if let Some(k) = lichess_key_for_motif(m, mate) {
                if !t.iter().any(|x| x == k) {
                    t.push(k.to_string());
                }
            }
        }
    }
    if promotes {
        t.push("promotion".into());
    }
    if mate {
        t.push("mate".into());
        t.push(
            match user_moves {
                1 => "mateIn1",
                2 => "mateIn2",
                3 => "mateIn3",
                4 => "mateIn4",
                _ => "mateIn5",
            }
            .into(),
        );
    }
    t.extend(phase_themes(&start).into_iter().map(String::from));
    t.push(
        if mate || first_mates || first_best_cp >= 600 {
            "crushing"
        } else if first_best_cp >= 150 {
            "advantage"
        } else {
            "equality"
        }
        .into(),
    );
    t.push(
        match user_moves {
            1 => "oneMove",
            2 => "short",
            3 => "long",
            _ => "veryLong",
        }
        .into(),
    );
    t
}

/// Build one puzzle from the position BEFORE the user's move `played_uci`.
/// Returns `Ok(None)` when the position does not make a clean puzzle.
pub fn build_puzzle(
    oracle: &mut dyn LineOracle,
    fen: &str,
    played_uci: &str,
    loss: i32,
    cfg: &PuzzleConfig,
) -> Result<Option<BuiltPuzzle>, String> {
    let Some(start) = parse_pos(fen) else {
        return Ok(None);
    };
    let top = oracle.lines(fen, 2)?;
    let Some(best) = top.first() else {
        return Ok(None);
    };
    let Some(best_move) = best.first_move().map(str::to_string) else {
        return Ok(None);
    };
    if best_move == played_uci {
        return Ok(None);
    }
    if !best.mates_for_mover() && (best.cp < cfg.min_start_cp || best.cp > cfg.max_start_cp) {
        return Ok(None);
    }
    if best.mate.is_some_and(|m| m <= 0) || !is_unique(best, top.get(1), cfg.min_gap) {
        return Ok(None);
    }
    let gap = top.get(1).map_or(0, |s| (best.cp - s.cp).max(0));
    let first_best_cp = best.cp;
    let first_mates = best.mates_for_mover();

    let Some(mut pos) = play_uci(&start, &best_move) else {
        return Ok(None);
    };
    let quiet_first = {
        let m = best_move
            .parse::<Uci>()
            .ok()
            .and_then(|u| u.to_move(&start).ok());
        m.is_some_and(|m| !m.is_capture() && !m.is_promotion()) && !pos.is_check()
    };
    let mut solution = vec![best_move];
    let mut user_moves = 1usize;

    while !pos.is_game_over() && user_moves < cfg.max_user_moves {
        let opp = oracle.lines(&fen_of(&pos), 1)?;
        let Some(o) = opp.first() else { break };
        let user_mates = o.mate.is_some_and(|m| m < 0);
        if !user_mates && -o.cp >= cfg.decided_cp {
            break; // advantage decided
        }
        let Some(reply) = o.first_move().map(str::to_string) else {
            break;
        };
        let Some(pos2) = play_uci(&pos, &reply) else {
            break;
        };
        if pos2.is_game_over() {
            break;
        }
        let next = oracle.lines(&fen_of(&pos2), 2)?;
        let Some(nb) = next.first() else { break };
        let Some(nm) = nb.first_move().map(str::to_string) else {
            break;
        };
        if !is_unique(nb, next.get(1), cfg.min_gap)
            || (!nb.mates_for_mover() && nb.cp < cfg.min_start_cp)
        {
            break;
        }
        let Some(pos3) = play_uci(&pos2, &nm) else {
            break;
        };
        solution.push(reply);
        solution.push(nm);
        user_moves += 1;
        pos = pos3;
    }

    let themes = themes_for(fen, played_uci, &solution, first_best_cp, first_mates);
    let rating = estimate_rating(
        user_moves,
        quiet_first,
        user_moves == 1 && themes.iter().any(|t| t == "mateIn1"),
        gap,
        loss,
    );
    Ok(Some(BuiltPuzzle {
        fen: fen.to_string(),
        solution,
        themes,
        rating,
    }))
}

// ---------------------------------------------------------------------------
// Batch driver
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct MakeOptions {
    /// Only look at the newest N games (None = all).
    pub limit: Option<usize>,
    /// Only this game (None = every game).
    pub game_id: Option<String>,
    /// Depth used to analyze games that have no evals yet.
    pub analyze_depth: u32,
    /// Depth of the MultiPV verification searches.
    pub verify_depth: u32,
    pub config: PuzzleConfig,
}

impl Default for MakeOptions {
    fn default() -> Self {
        Self {
            limit: None,
            game_id: None,
            analyze_depth: 10,
            verify_depth: 14,
            config: PuzzleConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MakeProgress {
    pub games_done: usize,
    pub games_total: usize,
    pub new_puzzles: usize,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MakeSummary {
    pub games_considered: usize,
    /// Games scanned in this run (analyzed if needed, then searched for puzzles).
    pub games_scanned: usize,
    /// Games analyzed from scratch in this run.
    pub games_analyzed: usize,
    pub games_already_scanned: usize,
    /// Games skipped because the user's side could not be determined.
    pub games_no_side: usize,
    pub candidates: usize,
    pub new_puzzles: usize,
    /// All own-game puzzles now in the database.
    pub total_own_puzzles: u32,
    /// All games scanned so far (this and earlier runs).
    pub total_scanned_games: u32,
    pub cancelled: bool,
}

impl MakeSummary {
    /// "Found 23 puzzles in 41 games" (totals; new ones in brackets when any).
    pub fn status_line(&self) -> String {
        let mut s = format!(
            "Found {} puzzle{} in {} game{}",
            self.total_own_puzzles,
            if self.total_own_puzzles == 1 { "" } else { "s" },
            self.total_scanned_games,
            if self.total_scanned_games == 1 {
                ""
            } else {
                "s"
            },
        );
        if self.new_puzzles > 0 {
            s.push_str(&format!(" ({} new)", self.new_puzzles));
        }
        if self.cancelled {
            s.push_str(" - cancelled");
        }
        s
    }
}

pub fn own_puzzle_id(game_id: &str, ply: u32) -> String {
    format!("own_{:016x}_{}", fnv1a_64(game_id.as_bytes()), ply)
}

impl ForgeService {
    /// Turn the user's blunders / missed punishments into stored `source = 'own'` puzzles.
    /// Analyzes unanalyzed games first (existing analysis path), is idempotent (scanned games
    /// are skipped; puzzle ids are stable) and honours `cancel` between games and positions.
    pub fn make_game_puzzles(
        &mut self,
        opts: &MakeOptions,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(&MakeProgress),
    ) -> Result<MakeSummary, String> {
        self.db.init_own_puzzles()?;
        let mut games = self.db.get_games()?;
        if let Some(id) = &opts.game_id {
            games.retain(|g| &g.id == id);
        }
        if let Some(n) = opts.limit {
            games.truncate(n);
        }
        let mut sum = MakeSummary {
            games_considered: games.len(),
            ..Default::default()
        };
        let mut prog = MakeProgress {
            games_total: games.len(),
            ..Default::default()
        };
        let mut engine: Option<StockfishEngine> = None;

        for (gi, game) in games.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                sum.cancelled = true;
                break;
            }
            prog.games_done = gi;
            let Some(user_side) = tree::user_side_for_game(&game.white, &game.black) else {
                sum.games_no_side += 1;
                continue;
            };
            if self.db.is_game_puzzle_scanned(&game.id) {
                sum.games_already_scanned += 1;
                continue;
            }
            let mut positions = self.db.get_positions_for_game(&game.id)?;
            if positions.is_empty() {
                continue;
            }
            if positions.iter().all(|p| p.centipawn_loss.is_none()) {
                prog.message = format!(
                    "Analyzing {} vs {} ({}/{})...",
                    game.white,
                    game.black,
                    gi + 1,
                    games.len()
                );
                on_progress(&prog);
                if let Err(e) = self.analyze_game(&game.id, opts.analyze_depth) {
                    if StockfishEngine::new(&self.stockfish_path).is_err() {
                        return Err(format!("Stockfish is not available: {e}"));
                    }
                    prog.message = format!("Could not analyze {}: {e}", game.id);
                    on_progress(&prog);
                    continue;
                }
                sum.games_analyzed += 1;
                positions = self.db.get_positions_for_game(&game.id)?;
                if cancel.load(Ordering::Relaxed) {
                    sum.cancelled = true;
                    break;
                }
            }
            let plies: Vec<PlyData> = positions
                .iter()
                .map(|p| PlyData {
                    ply: p.ply,
                    fen: p.fen.clone(),
                    played_uci: p.played_move.clone(),
                    loss: p.centipawn_loss,
                })
                .collect();
            let cands = find_candidates(&plies, &user_side);
            sum.candidates += cands.len();
            prog.message = format!(
                "Checking {} candidate position(s) in {} vs {} ({}/{})...",
                cands.len(),
                game.white,
                game.black,
                gi + 1,
                games.len()
            );
            on_progress(&prog);
            let mut found_here = 0u32;
            let mut interrupted = false;
            for c in &cands {
                if cancel.load(Ordering::Relaxed) {
                    interrupted = true;
                    break;
                }
                let id = own_puzzle_id(&game.id, c.ply);
                if self.db.get_puzzle(&id)?.is_some() {
                    found_here += 1;
                    continue;
                }
                if engine.is_none() {
                    engine = Some(StockfishEngine::new(&self.stockfish_path)?);
                }
                let Some(eng) = engine.as_mut() else { continue };
                let p = &plies[c.index];
                let mut oracle = EngineOracle {
                    engine: eng,
                    depth: opts.verify_depth,
                };
                let built =
                    match build_puzzle(&mut oracle, &p.fen, &p.played_uci, c.loss, &opts.config) {
                        Ok(b) => b,
                        Err(e) => {
                            // A dead engine must not poison the rest of the run.
                            engine = None;
                            prog.message = format!("Engine error at {}: {e}", game.id);
                            on_progress(&prog);
                            None
                        }
                    };
                if let Some(b) = built {
                    let rec = PuzzleRecord {
                        id,
                        fen: b.fen,
                        solution_uci: b.solution.join(" "),
                        theme: b.themes.join(","),
                        difficulty: b.rating,
                    };
                    if self.db.insert_own_puzzle(&rec, &game.id, c.ply)? {
                        sum.new_puzzles += 1;
                        prog.new_puzzles = sum.new_puzzles;
                    }
                    found_here += 1;
                }
            }
            if interrupted {
                sum.cancelled = true;
                break;
            }
            self.db.mark_game_puzzle_scanned(
                &game.id,
                &tree::utc_timestamp_str(),
                cands.len() as u32,
                found_here,
            )?;
            sum.games_scanned += 1;
            prog.games_done = gi + 1;
            prog.message = format!("Found {} new puzzle(s) so far.", sum.new_puzzles);
            on_progress(&prog);
        }
        sum.total_own_puzzles = self.db.count_own_puzzles()?;
        sum.total_scanned_games = self.db.count_scanned_games()?;
        Ok(sum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    fn ply(n: u32, white_to_move: bool, loss: Option<i32>) -> PlyData {
        PlyData {
            ply: n,
            fen: if white_to_move {
                START.to_string()
            } else {
                "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1".to_string()
            },
            played_uci: "e2e4".into(),
            loss,
        }
    }

    fn summarize(c: &[Candidate]) -> Vec<(u32, Origin)> {
        c.iter().map(|c| (c.ply, c.origin)).collect()
    }

    #[test]
    fn candidates_from_synthetic_loss_sequence() {
        // plies 1,3,5,7,9 are White (user), 2,4,6,8 Black.
        let plies = vec![
            ply(1, true, Some(10)),   // fine
            ply(2, false, Some(30)),  // fine
            ply(3, true, Some(350)),  // user blunder
            ply(4, false, Some(400)), // opponent blunder
            ply(5, true, Some(180)),  // user misses the punishment
            ply(6, false, Some(500)), // opponent blunders again
            ply(7, true, Some(120)),  // not enough of a miss
            ply(8, false, None),
            ply(9, true, None), // unanalyzed
        ];
        assert_eq!(
            summarize(&find_candidates(&plies, "White")),
            vec![(3, Origin::Blunder), (5, Origin::MissedPunish)]
        );
        // Black as the user: the White blunders at 3 is "opponent's", 4 is user's blunder.
        assert_eq!(
            summarize(&find_candidates(&plies, "Black")),
            vec![(4, Origin::MissedPunish), (6, Origin::Blunder)]
        );
    }

    #[test]
    fn moderate_loss_after_opponent_blunder_is_a_missed_punish() {
        let plies = vec![ply(2, false, Some(250)), ply(3, true, Some(160))];
        let c = find_candidates(&plies, "White");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].origin, Origin::MissedPunish);
        // Without the opponent blunder the same loss is not a candidate.
        let plies = vec![ply(2, false, Some(20)), ply(3, true, Some(160))];
        assert!(find_candidates(&plies, "White").is_empty());
    }

    struct Script(std::collections::VecDeque<Vec<EvalLine>>);
    impl LineOracle for Script {
        fn lines(&mut self, _fen: &str, _n: u32) -> Result<Vec<EvalLine>, String> {
            self.0.pop_front().ok_or_else(|| "script exhausted".into())
        }
    }
    fn line(cp: i32, mate: Option<i32>, mv: &str) -> EvalLine {
        EvalLine {
            cp,
            mate,
            pv: vec![mv.to_string()],
        }
    }

    #[test]
    fn extends_while_unique_and_ends_on_a_user_move() {
        let mut o = Script(
            vec![
                vec![line(300, None, "e2e4"), line(50, None, "d2d4")], // unique (gap 250)
                vec![line(-280, None, "e7e5")],                        // opp reply
                vec![line(320, None, "g1f3"), line(40, None, "f1c4")], // unique again
                vec![line(-300, None, "b8c6")],                        // opp reply
                vec![line(310, None, "f1c4"), line(250, None, "d2d4")], // not unique -> stop
            ]
            .into(),
        );
        let b = build_puzzle(&mut o, START, "a2a3", 400, &PuzzleConfig::default())
            .unwrap()
            .expect("puzzle");
        assert_eq!(b.solution, vec!["e2e4", "e7e5", "g1f3"]);
        assert_eq!(b.solution.len() % 2, 1, "ends on a user move");
        for t in ["short", "opening", "advantage"] {
            assert!(
                b.themes.contains(&t.to_string()),
                "missing {t}: {:?}",
                b.themes
            );
        }
        assert!((600..=2600).contains(&b.rating));
    }

    #[test]
    fn stops_when_advantage_is_decided() {
        let mut o = Script(
            vec![
                vec![line(300, None, "e2e4"), line(0, None, "d2d4")],
                vec![line(-950, None, "e7e5")], // user already +950 -> decided
            ]
            .into(),
        );
        let b = build_puzzle(&mut o, START, "a2a3", 400, &PuzzleConfig::default())
            .unwrap()
            .unwrap();
        assert_eq!(b.solution, vec!["e2e4"]);
        assert!(b.themes.contains(&"oneMove".to_string()));
    }

    #[test]
    fn rejects_ambiguous_lost_decided_or_already_played() {
        let cfg = PuzzleConfig::default();
        let run = |lines: Vec<EvalLine>, played: &str| {
            let mut o = Script(vec![lines].into());
            build_puzzle(&mut o, START, played, 400, &cfg).unwrap()
        };
        // gap too small
        assert!(run(
            vec![line(300, None, "e2e4"), line(200, None, "d2d4")],
            "a2a3"
        )
        .is_none());
        // single legal move
        assert!(run(vec![line(300, None, "e2e4")], "a2a3").is_none());
        // user actually played the best move
        assert!(run(vec![line(300, None, "e2e4"), line(0, None, "d2d4")], "e2e4").is_none());
        // lost position
        assert!(run(
            vec![line(-400, None, "e2e4"), line(-900, None, "d2d4")],
            "a2a3"
        )
        .is_none());
        // already decided before the mistake
        assert!(run(
            vec![line(1800, None, "e2e4"), line(0, None, "d2d4")],
            "a2a3"
        )
        .is_none());
        // two mates are not unique
        assert!(run(
            vec![line(9950, Some(1), "e2e4"), line(9900, Some(2), "d2d4")],
            "a2a3"
        )
        .is_none());
    }

    #[test]
    fn missed_mate_in_one_gets_mate_themes_and_low_rating() {
        // Scholar's mate position, White to move: Qxf7#.
        let fen = "r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4";
        let mut o = Script(vec![vec![line(9950, Some(1), "h5f7"), line(100, None, "d2d3")]].into());
        let b = build_puzzle(&mut o, fen, "h5h4", 9000, &PuzzleConfig::default())
            .unwrap()
            .unwrap();
        assert_eq!(b.solution, vec!["h5f7"]);
        for t in ["mate", "mateIn1", "oneMove", "crushing", "opening"] {
            assert!(
                b.themes.contains(&t.to_string()),
                "missing {t}: {:?}",
                b.themes
            );
        }
        assert!(b.rating < 1100);
    }

    #[test]
    fn rating_is_monotone_in_length_and_clamped() {
        let short = estimate_rating(1, false, false, 200, 400);
        let long = estimate_rating(4, false, false, 200, 400);
        assert!(long > short);
        assert_eq!(estimate_rating(40, true, false, 0, 200), 2600);
        let floor = estimate_rating(1, false, true, 300, 5000);
        assert!((600..1100).contains(&floor));
    }

    #[test]
    fn phase_types() {
        let p = parse_pos("8/5k2/8/8/3K4/8/4P3/8 w - - 0 40").unwrap();
        assert_eq!(phase_themes(&p), vec!["endgame", "pawnEndgame"]);
        let p = parse_pos("8/5k2/8/8/3K4/8/4P3/R7 w - - 0 40").unwrap();
        assert_eq!(phase_themes(&p), vec!["endgame", "rookEndgame"]);
        let p = parse_pos(START).unwrap();
        assert_eq!(phase_themes(&p), vec!["opening"]);
    }

    #[test]
    fn ids_are_stable_and_distinct() {
        assert_eq!(own_puzzle_id("g", 3), own_puzzle_id("g", 3));
        assert_ne!(own_puzzle_id("g", 3), own_puzzle_id("g", 5));
        assert_ne!(own_puzzle_id("g", 3), own_puzzle_id("h", 3));
    }
}
