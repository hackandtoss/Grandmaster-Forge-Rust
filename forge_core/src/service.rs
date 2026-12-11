//! Headless domain service layer for Grandmaster Forge.
//!
//! Shared by the Slint desktop app, the `forge` CLI, and the `forge-mcp` server.
//! Uses `shakmaty` for chess legality/FEN/SAN/UCI and `engine_controller` (Stockfish)
//! for evaluation truth — never LLMs.

use crate::{accuracy, coach, fsrs, phase, tactical, tree, weakness};
use db_manager::{
    CourseChapterRecord, CourseRecord, GameRecord, PositionRecord, PuzzleRecord, SqliteStore,
    TrainingEventRecord, TrainingStore,
};
use engine_controller::{
    AnalysisConfig, MoveClass, MoveClassificationContext, Score, SearchLimits, StockfishEngine,
};
use serde::{Deserialize, Serialize};
use shakmaty::fen::Fen;
use shakmaty::san::{San, SanPlus};
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Move, Position, Role};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Deterministic 64-bit FNV-1a hash for stable IDs across restarts/toolchains.
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

pub fn uuid_now() -> String {
    use std::time::SystemTime;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let since_epoch = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{:x}-{:x}", since_epoch, seq)
}

pub fn today_epoch_days() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86_400
}

pub fn side_to_move_label(fen: &str) -> &'static str {
    if fen.split_whitespace().nth(1) == Some("b") {
        "Black"
    } else {
        "White"
    }
}

pub fn uci_to_san_and_post_fen(fen_before: &str, uci_str: &str) -> Option<(String, String)> {
    let parsed: Fen = fen_before.parse().ok()?;
    let mut pos: Chess = parsed.into_position(CastlingMode::Standard).ok()?;
    let uci: Uci = uci_str.parse().ok()?;
    let m = uci.to_move(&pos).ok()?;
    let san = San::from_move(&pos, &m).to_string();
    pos.play_unchecked(&m);
    let post_fen = Fen::from_position(pos, EnPassantMode::Legal).to_string();
    Some((san, post_fen))
}

pub fn uci_to_san(fen_before: &str, uci_str: &str) -> Option<String> {
    uci_to_san_and_post_fen(fen_before, uci_str).map(|(san, _)| san)
}

pub fn is_book_move(
    db: &SqliteStore,
    fen: &str,
    played_move: &str,
    user_side: Option<&str>,
) -> bool {
    let canonical_fen = fen
        .parse::<Fen>()
        .ok()
        .and_then(|f| f.into_position::<Chess>(CastlingMode::Standard).ok())
        .map(|pos| tree::position_key(&pos))
        .unwrap_or_else(|| db_manager::normalize_fen(fen));
    match user_side {
        Some(side) => db
            .get_repertoire_moves_from(&canonical_fen, side)
            .unwrap_or_default()
            .iter()
            .any(|edge| edge.uci == played_move),
        None => ["White", "Black"].iter().any(|side| {
            db.get_repertoire_moves_from(&canonical_fen, side)
                .unwrap_or_default()
                .iter()
                .any(|edge| edge.uci == played_move)
        }),
    }
}

/// Depth used for book moves in a game review (they only feed the eval graph).
const BOOK_PLY_DEPTH: u32 = 14;

/// Per-move time cap for game reviews, like chess.com's "max time": a deep search
/// stops at its depth or at this cap, whichever comes first, so one sharp position
/// can't stall the review. Shallow reviews have no cap.
pub fn review_time_cap_ms(depth: u32) -> Option<u64> {
    (depth >= 18).then(|| 4_000 + u64::from(depth - 18) * 1_000)
}

pub fn find_stockfish_path() -> String {
    if let Ok(path) = std::env::var("STOCKFISH_PATH") {
        let trimmed = path.trim();
        if !trimmed.is_empty() && std::path::Path::new(trimmed).is_file() {
            return trimmed.to_string();
        }
    }

    let stockfish_bin = if cfg!(windows) {
        "stockfish.exe"
    } else {
        "stockfish"
    };
    let mock_bin = if cfg!(windows) {
        "mock-stockfish.exe"
    } else {
        "mock-stockfish"
    };

    // PATH plus standard install locations (Scoop, WinGet, Chocolatey, Program
    // Files, Homebrew, /usr/games, ...). Never returns a mock binary.
    if let Some(found) = engine_controller::discover_stockfish() {
        return found.to_string_lossy().to_string();
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let real_sibling = dir.join(stockfish_bin);
            if real_sibling.is_file() {
                return real_sibling.to_string_lossy().to_string();
            }
            let mock_sibling = dir.join(mock_bin);
            if mock_sibling.is_file() {
                return mock_sibling.to_string_lossy().to_string();
            }
        }
    }

    let cwd = std::env::current_dir().unwrap_or_default();
    for profile in ["release", "debug"] {
        let candidate = cwd.join("target").join(profile).join(mock_bin);
        if candidate.is_file() {
            return candidate.to_string_lossy().to_string();
        }
    }

    mock_bin.to_string()
}

pub fn engine_notice(engine_path: &str) -> Option<String> {
    if engine_path.contains("mock-stockfish") {
        Some(
            "No real Stockfish found — evaluations are placeholders. \
             Install Stockfish or set STOCKFISH_PATH in .env."
                .to_string(),
        )
    } else {
        None
    }
}

pub fn parse_rating(s: &str) -> Result<fsrs::Rating, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "again" | "1" | "fail" => Ok(fsrs::Rating::Again),
        "hard" | "2" => Ok(fsrs::Rating::Hard),
        "good" | "3" | "pass" => Ok(fsrs::Rating::Good),
        "easy" | "4" => Ok(fsrs::Rating::Easy),
        other => Err(format!(
            "invalid rating '{other}' (expected: again, hard, good, easy)"
        )),
    }
}

pub fn open_store(db_path: &str) -> Result<SqliteStore, String> {
    let mut db = SqliteStore::new(db_path)?;
    db.bootstrap()?;
    db.run_migrations()?;
    Ok(db)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusReport {
    pub today: String,
    pub unreviewed_games: u32,
    pub due_mistakes: u32,
    pub due_openings: u32,
    pub review_due_openings: u32,
    pub undiscovered_openings: u32,
    pub puzzle_rating: i32,
    pub recommended_mode: String,
    pub recommended_reason: String,
    pub weakness_priority: String,
    pub worst_opening_eco: Option<String>,
    pub top_tactical_motif: Option<(String, u32)>,
    pub endgame_needs_work: bool,
    pub total_courses: usize,
    pub total_games: usize,
    pub total_repertoire_moves: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CourseSummary {
    pub id: String,
    pub title: String,
    pub side: String,
    pub source: String,
    pub tags: String,
    pub total_lines: u32,
    pub discovered_lines: u32,
    pub learned_lines: u32,
    pub mastered_lines: u32,
    pub due_lines: u32,
    pub weak_lines: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CourseDetailReport {
    pub id: String,
    pub title: String,
    pub side: String,
    pub source: String,
    pub rows: Vec<CourseDetailItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CourseDetailItem {
    pub id: String,
    pub title: String,
    pub status: String,
    pub move_count: usize,
    pub is_chapter: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepertoireMoveView {
    pub id: i64,
    pub parent_fen: String,
    pub uci: String,
    pub san: String,
    pub is_my_move: bool,
    pub source: String,
    pub srs_reps: u32,
    pub srs_due_date: String,
    pub fsrs_stability: Option<f64>,
    pub fsrs_difficulty: Option<f64>,
    pub fsrs_last_review: Option<String>,
}

impl From<db_manager::RepertoireMoveRecord> for RepertoireMoveView {
    fn from(r: db_manager::RepertoireMoveRecord) -> Self {
        Self {
            id: r.id,
            parent_fen: r.parent_fen,
            uci: r.uci,
            san: r.san,
            is_my_move: r.is_my_move,
            source: r.source,
            srs_reps: r.srs_reps,
            srs_due_date: r.srs_due_date,
            fsrs_stability: r.fsrs_stability,
            fsrs_difficulty: r.fsrs_difficulty,
            fsrs_last_review: r.fsrs_last_review,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GradeResult {
    pub move_id: i64,
    pub san: String,
    pub uci: String,
    pub rating: String,
    pub new_reps: u32,
    pub new_due_date: String,
    pub new_stability: Option<f64>,
    pub new_difficulty: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportRepertoireResult {
    pub side: String,
    pub chapter_id: String,
    pub new_edges: u32,
    pub named_lines: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameSummary {
    pub id: String,
    pub source: String,
    pub white: String,
    pub black: String,
    pub result: Option<String>,
    pub eco: Option<String>,
    pub played_at: Option<String>,
    pub accuracy_overall: Option<f32>,
    pub total_plies: usize,
    pub analyzed_plies: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewedPly {
    pub ply: u32,
    pub fen_before: String,
    pub played_uci: String,
    pub played_san: String,
    pub centipawn_loss: Option<i32>,
    pub mistake_class: Option<String>,
    pub best_move_uci: Option<String>,
    pub best_move_san: Option<String>,
    pub tactical_theme: Option<String>,
    pub tactical_note: Option<String>,
    pub eval_cp: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameReviewReport {
    pub game_id: String,
    pub white: String,
    pub black: String,
    pub result: Option<String>,
    pub eco: Option<String>,
    pub played_at: Option<String>,
    pub accuracy_overall: Option<f32>,
    pub accuracy_opening: Option<f32>,
    pub accuracy_middlegame: Option<f32>,
    pub accuracy_endgame: Option<f32>,
    pub plies: Vec<ReviewedPly>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisSummary {
    pub game_id: String,
    pub classified_plies: usize,
    pub total_plies: usize,
    pub accuracy_overall: Option<f32>,
    pub accuracy_opening: Option<f32>,
    pub accuracy_middlegame: Option<f32>,
    pub accuracy_endgame: Option<f32>,
    pub mistake_lines_created: usize,
    pub engine_notice: Option<String>,
}

fn clear_stale_analysis(position: &mut PositionRecord, run_id: &str) {
    position.centipawn_loss = None;
    position.mistake_class = None;
    position.best_move = None;
    position.tactical_theme = None;
    position.tactical_note = None;
    position.eval_cp = None;
    position.analysis_run_id = Some(run_id.to_string());
}

/// One ply's analysis result. A run keeps these in memory and writes them all at once
/// when it completes, so a cancelled or failed run leaves the previous analysis intact.
struct PlyWrite {
    position: PositionRecord,
    motifs: Option<String>,
}

/// A ply the engine failed on: its old results and motif list are cleared and it is
/// tagged with this run.
fn failed_ply_write(position: &PositionRecord, run_id: &str) -> PlyWrite {
    let mut stale = position.clone();
    clear_stale_analysis(&mut stale, run_id);
    PlyWrite {
        position: stale,
        motifs: None,
    }
}

fn write_ply_results(db: &mut SqliteStore, writes: &[PlyWrite]) -> Result<(), String> {
    for write in writes {
        db.insert_position(&write.position)?;
        db.set_position_motifs(&write.position.id, write.motifs.as_deref())?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct AnalysisPlyProgress {
    pub ply_index: usize,
    pub total_plies: usize,
    pub post_fen: String,
    pub played_uci: String,
    pub white_eval_cp: Option<i32>,
    pub class_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluatedLine {
    pub multipv: u32,
    pub depth: u32,
    pub score_cp: i32,
    pub score_display: String,
    pub pv_uci: Vec<String>,
    pub pv_san: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PositionEvalReport {
    pub fen: String,
    pub side_to_move: String,
    pub bestmove_uci: String,
    pub bestmove_san: Option<String>,
    pub lines: Vec<EvaluatedLine>,
    pub engine_notice: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrutinizeReport {
    pub fen: String,
    pub played_uci: String,
    pub best_uci: String,
    pub primary_motif: String,
    pub secondary_motifs: Vec<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PuzzleView {
    pub id: String,
    pub fen: String,
    pub side_to_move: String,
    pub theme: String,
    pub difficulty: i32,
    pub solver_moves_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PuzzleCheckResult {
    pub puzzle_id: String,
    pub solved: bool,
    pub expected_solution_uci: String,
    pub expected_solution_san: Option<String>,
    pub new_rating: i32,
}

/// A puzzle picked by the FSRS scheduler. `reason`: "due" | "weakness" | "new".
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledPuzzle {
    pub puzzle: PuzzleView,
    pub reason: String,
    pub due_date: Option<String>,
    pub stability: Option<f64>,
    pub reps: u32,
    /// Puzzle rating the chosen level aims at (new puzzles are picked closest to it).
    #[serde(default)]
    pub target_rating: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PuzzleSchedulingStats {
    pub total_puzzles: u32,
    pub attempted: u32,
    pub due_today: u32,
    pub new_available: u32,
    /// Attempted puzzles with stability < 21 days.
    pub learning: u32,
    /// Attempted puzzles with stability >= 21 days.
    pub mature: u32,
    /// Attempted puzzles that have lapsed at least once (overlaps learning/mature).
    pub lapsed: u32,
    /// Earliest due date strictly after today among attempted puzzles.
    pub next_due_date: Option<String>,
    pub puzzle_rating: i32,
    pub top_motif: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PuzzleAttemptResult {
    pub puzzle_id: String,
    /// "again" | "hard" | "good"
    pub rating: String,
    pub new_puzzle_rating: i32,
    /// Change applied to the puzzle rating by this attempt.
    #[serde(default)]
    pub rating_delta: i32,
    pub next_due_date: String,
    pub stability: f64,
    pub reps: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplorerMove {
    pub uci: String,
    pub san: String,
    pub master_games: i64,
    pub white_wins: i64,
    pub draws: i64,
    pub black_wins: i64,
    pub white_pct: f32,
    pub draw_pct: f32,
    pub black_pct: f32,
    pub in_repertoire: bool,
    pub repertoire_move_id: Option<i64>,
    pub opening_name: Option<String>,
    pub eco: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplorerReport {
    /// Normalized FEN of the explored position.
    pub fen: String,
    pub side: String,
    pub opening_name: Option<String>,
    pub tree_available: bool,
    /// Tree moves by games desc, then repertoire-only moves.
    pub moves: Vec<ExplorerMove>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdoptMoveResult {
    pub move_id: i64,
    pub san: String,
    pub child_fen: String,
    pub new_edges: u32,
    pub course_line_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub db_path: String,
    pub integrity_check: String,
    pub foreign_key_errors: usize,
    pub engine_path: String,
    pub engine_is_mock: bool,
    pub table_counts: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SmartSessionLine {
    pub line_id: String,
    pub title: String,
    pub side: String,
    pub status: String,
    pub start_fen: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpeningDeviationEntry {
    pub fen: String,
    pub ply: u32,
    pub side: String,
    pub played_uci: String,
    pub played_san: String,
    pub expected_moves_san: Vec<String>,
    pub count: u32,
    pub sample_game_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpeningDeviationReport {
    pub games_scanned: usize,
    pub top_user_deviations: Vec<OpeningDeviationEntry>,
    pub top_opponent_novelties: Vec<OpeningDeviationEntry>,
}

fn escape_pgn_header(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

fn piece_material_value(role: Role) -> i32 {
    match role {
        Role::Pawn => 1,
        Role::Knight | Role::Bishop => 3,
        Role::Rook => 5,
        Role::Queen => 9,
        Role::King => 0,
    }
}

/// Detect whether `mv` genuinely sacrifices a piece worth >= 3 points (N/B/R/Q)
/// by placing it on a square where the opponent can legally recapture for a net
/// material gain (either undefended or captured by a lower-value piece), while
/// excluding simple equal/winning captures and castling.
fn detect_material_sacrifice(pos_before: &Chess, mv: &Move, pos_after: &Chess) -> bool {
    if matches!(mv, Move::Castle { .. }) {
        return false;
    }
    let moved_val = piece_material_value(mv.role());
    if moved_val < 3 {
        return false;
    }
    let captured_val = if mv.is_capture() {
        pos_before
            .board()
            .role_at(mv.to())
            .map(piece_material_value)
            .unwrap_or(1)
    } else {
        0
    };
    // Not a sacrifice if we just captured an equal or higher-value piece.
    if captured_val >= moved_val {
        return false;
    }

    let to = mv.to();
    let mover = pos_before.turn();
    let legal_recaptures: Vec<Move> = pos_after
        .legal_moves()
        .into_iter()
        .filter(|reply| reply.is_capture() && reply.to() == to)
        .collect();
    if legal_recaptures.is_empty() {
        return false;
    }

    let defended = !pos_after
        .board()
        .attacks_to(to, mover, pos_after.board().occupied())
        .is_empty();
    if !defended {
        return true;
    }

    let min_recapture_val = legal_recaptures
        .iter()
        .filter(|reply| reply.role() != Role::King)
        .map(|reply| piece_material_value(reply.role()))
        .min();
    min_recapture_val.is_some_and(|attacker_val| captured_val + attacker_val < moved_val)
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_move_coach_note(
    class: MoveClass,
    pos_before: Option<&Chess>,
    played_uci: &str,
    played_san: &str,
    best_uci: Option<&str>,
    best_san: Option<&str>,
    best_score: i32,
    played_score: i32,
    loss: i32,
    diagnosis: Option<&tactical::TacticalDiagnosis>,
) -> String {
    let coach_explanation = pos_before
        .and_then(|pos| coach::coach_move(pos, played_uci, None))
        .map(|g| capitalize_first(&g.explanation));

    match class {
        MoveClass::Book => match coach_explanation {
            Some(expl) => format!("Book move — part of your opening repertoire. {expl}"),
            None => format!("Book move — {played_san} follows your opening repertoire."),
        },
        MoveClass::Brilliant => format!(
            "Brilliant!! {played_san} sacrifices material to seize a decisive tactical initiative where quieter moves fall short."
        ),
        MoveClass::Great => match coach_explanation {
            Some(expl) => format!(
                "Great move! {played_san} was the critical move to keep your advantage (other moves gave up the edge). {expl}"
            ),
            None => format!(
                "Great move! {played_san} was the critical move to keep your advantage (other moves gave up the edge)."
            ),
        },
        MoveClass::Best => match coach_explanation {
            Some(expl) => format!("Best move! {expl}"),
            None => format!("Best move! {played_san} is the engine's top choice."),
        },
        MoveClass::Excellent => match coach_explanation {
            Some(expl) => format!("Excellent move! {expl}"),
            None => format!("Excellent move! {played_san} keeps the position strong."),
        },
        MoveClass::Good => {
            let alt = best_san
                .filter(|b| *b != played_san)
                .map(|b| format!(" Another strong option was {b}."))
                .unwrap_or_default();
            match coach_explanation {
                Some(expl) => format!("Good move! {expl}{alt}"),
                None => format!("Good move! {played_san} is solid.{alt}"),
            }
        }
        MoveClass::Miss | MoveClass::Mistake | MoveClass::Blunder => {
            let class_label = match class {
                MoveClass::Miss => "Miss",
                MoveClass::Mistake => "Mistake",
                MoveClass::Blunder => "Blunder",
                _ => "Inaccuracy",
            };
            let swing_tag = if best_score >= 9_000 && played_score < 9_000 {
                "missed mate".to_string()
            } else if played_score <= -9_000 && best_score > -9_000 {
                "allowed mate".to_string()
            } else {
                format!("-{:.1}", loss.max(0) as f32 / 100.0)
            };
            let scrutinizer_note = diagnosis
                .filter(|d| d.primary_motif != "unclear")
                .map(|d| d.note.trim())
                .filter(|note| !note.is_empty());
            let deviation_note = match (pos_before, best_uci) {
                (Some(pos), Some(bm)) if bm != played_uci => Some(
                    coach::explain_deviation_plain(pos, played_uci, bm, None)
                        .replace("The repertoire intended", "Stronger was")
                        .replace("The repertoire move", "The engine move"),
                ),
                (Some(pos), _) => coach::coach_move(pos, played_uci, None)
                    .map(|g| format!("You played {}.", g.explanation)),
                _ => None,
            };
            match (scrutinizer_note, deviation_note) {
                (Some(scrut), Some(dev)) => {
                    format!("{class_label} ({swing_tag}): {scrut} {dev}")
                }
                (Some(scrut), None) => format!("{class_label} ({swing_tag}): {scrut}"),
                (None, Some(dev)) => format!("{class_label} ({swing_tag}): {dev}"),
                (None, None) => match best_san {
                    Some(bs) if bs != played_san => format!(
                        "{class_label} ({swing_tag}): {played_san} loses ground; {bs} was stronger."
                    ),
                    _ => format!("{class_label} ({swing_tag}): {played_san} loses ground."),
                },
            }
        }
    }
}

/// Comma list of every motif the scrutinizer found, primary first (`fork,hanging_piece`).
/// `None` for an "unclear" diagnosis, which names no real motif.
fn motif_list(d: &tactical::TacticalDiagnosis) -> Option<String> {
    if d.primary_motif == "unclear" {
        return None;
    }
    let mut all = vec![d.primary_motif];
    all.extend(d.secondary_motifs.iter().copied());
    Some(all.join(","))
}

/// Pure domain service operating on a `SqliteStore`.
pub struct ForgeService {
    pub db: SqliteStore,
    pub db_path: String,
    pub stockfish_path: String,
    /// When set and raised, `analyze_game_with_progress` stops with `ANALYSIS_CANCELLED`.
    pub cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// Error text returned when a game analysis was cancelled via `ForgeService::cancel`.
pub const ANALYSIS_CANCELLED: &str = "analysis cancelled";

impl ForgeService {
    pub fn open(db_path: &str, stockfish_path: Option<&str>) -> Result<Self, String> {
        let db = open_store(db_path)?;
        let sf = stockfish_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(find_stockfish_path);
        Ok(Self {
            db,
            db_path: db_path.to_string(),
            stockfish_path: sf,
            cancel: None,
        })
    }

    /// Open a short-lived WAL connection to an already-bootstrapped database without
    /// re-running DDL/migrations (ideal for concurrent background workers).
    pub fn open_existing(db_path: &str, stockfish_path: Option<&str>) -> Result<Self, String> {
        let db = SqliteStore::new(db_path)?;
        let sf = stockfish_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(find_stockfish_path);
        Ok(Self {
            db,
            db_path: db_path.to_string(),
            stockfish_path: sf,
            cancel: None,
        })
    }

    pub fn from_store(db: SqliteStore, db_path: &str, stockfish_path: &str) -> Self {
        Self {
            db,
            db_path: db_path.to_string(),
            stockfish_path: stockfish_path.to_string(),
            cancel: None,
        }
    }

    /// The user's analysed positions with a per-game monotonic phase, the same phase
    /// the accuracy stats use (a piece retreating never turns a later move "Opening").
    pub(crate) fn weakness_positions(&self) -> Vec<weakness::PositionSummary> {
        type Row = (
            String,
            u32,
            String,
            Option<i32>,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
            String,
        );
        // Every position is read (not only analysed ones) so each game's phase is
        // computed over its whole move list.
        let rows: Vec<Row> = self
            .db
            .conn
            .prepare(
                "SELECT p.game_id, p.ply, p.fen, p.centipawn_loss, p.mistake_class, g.eco, p.tactical_theme, g.white, g.black
                 FROM positions p JOIN games g ON g.id = p.game_id",
            )
            .ok()
            .and_then(|mut stmt| {
                let rows = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                            row.get(6)?,
                            row.get(7)?,
                            row.get(8)?,
                        ))
                    })
                    .ok()?;
                Some(rows.filter_map(|r| r.ok()).collect())
            })
            .unwrap_or_default();
        let keyed: Vec<(&str, i64, &str)> = rows
            .iter()
            .map(|r| (r.0.as_str(), i64::from(r.1), r.2.as_str()))
            .collect();
        let phases = phase::phases_for_rows(&keyed);
        rows.iter()
            .zip(phases)
            .filter(|(r, _)| r.3.is_some())
            .filter(|(r, _)| match tree::user_side_for_game(&r.7, &r.8) {
                Some(side) => side_to_move_label(&r.2) == side,
                None => true,
            })
            .map(|(r, ph)| (r.1, r.3, r.4.clone(), r.5.clone(), r.6.clone(), ph))
            .collect()
    }

    /// Aggregate analyzed-position weaknesses (shared by `status` and puzzle scheduling).
    pub(crate) fn weakness_report(&self) -> weakness::WeaknessReport {
        let all_positions = self.weakness_positions();

        let avg_endgame_acc: Option<f32> = self
            .db
            .conn
            .query_row(
                "SELECT AVG(accuracy_endgame) FROM games WHERE accuracy_endgame IS NOT NULL",
                [],
                |row| row.get::<_, Option<f64>>(0),
            )
            .ok()
            .flatten()
            .map(|v| v as f32);
        weakness::build_weakness_report(&all_positions, avg_endgame_acc)
    }

    pub fn status(&self) -> Result<StatusReport, String> {
        let today = tree::local_now_str();
        let unreviewed_games = self.db.get_unreviewed_games_count()?;
        let due_mistakes = self.db.get_due_mistake_count(&today)?;
        let review_due_openings = self.db.get_review_due_move_count(&today)?;
        let undiscovered_openings = self.db.get_undiscovered_move_count()?;
        let due_openings = review_due_openings;
        let puzzle_rating = self.db.get_puzzle_rating("default_user")?;
        let snapshot = mastery_ui::UserSnapshot {
            opening_due: due_openings,
            blunder_hotspots: due_mistakes,
            puzzle_rating,
            unreviewed_games,
        };
        let rec = mastery_ui::recommend_next_action(&snapshot);

        let wr = self.weakness_report();

        let total_courses = self.db.get_courses()?.len();
        let total_games = self.db.get_games()?.len();
        let total_repertoire_moves = self.db.repertoire_move_count()?;

        Ok(StatusReport {
            today,
            unreviewed_games,
            due_mistakes,
            due_openings,
            review_due_openings,
            undiscovered_openings,
            puzzle_rating,
            recommended_mode: format!("{:?}", rec.mode),
            recommended_reason: rec.reason,
            weakness_priority: wr.top_training_priority,
            worst_opening_eco: wr.worst_opening_eco,
            top_tactical_motif: wr.top_tactical_motif,
            endgame_needs_work: wr.endgame_needs_work,
            total_courses,
            total_games,
            total_repertoire_moves,
        })
    }

    pub fn list_courses(
        &self,
        side_filter: Option<&str>,
        search: Option<&str>,
    ) -> Result<Vec<CourseSummary>, String> {
        let today = tree::local_now_str();
        let courses = self.db.get_courses()?;
        let progress_map = self.db.all_courses_progress(&today)?;
        let q = search.unwrap_or("").trim().to_lowercase();
        let side_opt = side_filter
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));

        let mut out = Vec::new();
        for c in courses {
            if let Some(side) = side_opt {
                if !c.side.eq_ignore_ascii_case(side) && c.side != "Mixed" {
                    continue;
                }
            }
            if !q.is_empty()
                && !c.title.to_lowercase().contains(&q)
                && !c.tags.to_lowercase().contains(&q)
                && !c.id.to_lowercase().contains(&q)
            {
                continue;
            }
            let p = progress_map.get(&c.id).copied().unwrap_or_default();
            out.push(CourseSummary {
                id: c.id,
                title: c.title,
                side: c.side,
                source: c.source,
                tags: c.tags,
                total_lines: p.total_lines,
                discovered_lines: p.discovered_lines,
                learned_lines: p.learned_lines,
                mastered_lines: p.mastered_lines,
                due_lines: p.due_lines,
                weak_lines: p.weak_lines,
            });
        }
        Ok(out)
    }

    pub fn get_course_detail(&self, course_id: &str) -> Result<CourseDetailReport, String> {
        let course = self
            .db
            .get_course(course_id)?
            .ok_or_else(|| format!("course not found: {course_id}"))?;
        let today = tree::local_now_str();
        let rows = self
            .db
            .course_detail_rows(course_id, &today)?
            .into_iter()
            .map(|r| CourseDetailItem {
                id: r.id,
                title: r.title,
                status: r.status,
                move_count: r.move_count,
                is_chapter: r.is_chapter,
            })
            .collect();
        Ok(CourseDetailReport {
            id: course.id,
            title: course.title,
            side: course.side,
            source: course.source,
            rows,
        })
    }

    pub fn create_course(
        &mut self,
        title: &str,
        side: &str,
        description: &str,
        tags: &str,
    ) -> Result<CourseSummary, String> {
        let trimmed_title = title.trim();
        if trimmed_title.is_empty() {
            return Err("course title cannot be empty".to_string());
        }
        let canonical_side = if side.eq_ignore_ascii_case("white") {
            "White"
        } else if side.eq_ignore_ascii_case("black") {
            "Black"
        } else if side.eq_ignore_ascii_case("mixed") {
            "Mixed"
        } else {
            return Err(format!(
                "invalid side '{side}' (expected White, Black, or Mixed)"
            ));
        };
        let slug: String = trimmed_title
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let slug = slug.trim_matches('-');
        let prefix = if slug.is_empty() { "course" } else { slug };
        let course_id = format!("{prefix}-{}", uuid_now());
        let chapter_id = format!("{course_id}-main");
        let course = CourseRecord {
            id: course_id.clone(),
            title: trimmed_title.to_string(),
            description: description.trim().to_string(),
            side: canonical_side.to_string(),
            source: "personal".to_string(),
            tags: tags.trim().to_string(),
            thumbnail_fen: "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_string(),
        };
        let chapter = CourseChapterRecord {
            id: chapter_id,
            course_id: course_id.clone(),
            title: "Main".to_string(),
            description: String::new(),
            sort_order: 0,
        };
        self.db.run_in_savepoint(|db| {
            db.insert_course(&course)?;
            db.insert_course_chapter(&chapter)?;
            Ok(())
        })?;
        Ok(CourseSummary {
            id: course.id,
            title: course.title,
            side: course.side,
            source: course.source,
            tags: course.tags,
            total_lines: 0,
            discovered_lines: 0,
            learned_lines: 0,
            mastered_lines: 0,
            due_lines: 0,
            weak_lines: 0,
        })
    }

    pub fn rename_course(&mut self, course_id: &str, new_title: &str) -> Result<bool, String> {
        self.db.rename_course(course_id, new_title)
    }

    pub fn delete_course(&mut self, course_id: &str) -> Result<bool, String> {
        self.db.delete_course(course_id)
    }

    pub fn create_chapter(&mut self, course_id: &str, title: &str) -> Result<String, String> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err("chapter title cannot be empty".to_string());
        }
        if self.db.get_course(course_id)?.is_none() {
            return Err(format!("course not found: {course_id}"));
        }
        let existing = self.db.get_course_chapters(course_id)?;
        let sort_order = existing
            .iter()
            .map(|ch| ch.sort_order)
            .max()
            .map(|m| m + 1)
            .unwrap_or(0);
        let chapter_id = format!("{course_id}-ch-{}", uuid_now());
        self.db.insert_course_chapter(&CourseChapterRecord {
            id: chapter_id.clone(),
            course_id: course_id.to_string(),
            title: trimmed.to_string(),
            description: String::new(),
            sort_order,
        })?;
        Ok(chapter_id)
    }

    pub fn export_course_pgn(&self, course_id: &str) -> Result<String, String> {
        const STANDARD_START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let course = self
            .db
            .get_course(course_id)?
            .ok_or_else(|| format!("course not found: {course_id}"))?;
        let chapters = self.db.get_course_chapters(course_id)?;
        let mut pgn_blocks = Vec::new();

        for chapter in chapters {
            let lines = self.db.get_course_lines(&chapter.id)?;
            for line in lines {
                let (_, root_fen) = self
                    .db
                    .get_node_side_and_fen(line.root_node_id)?
                    .ok_or_else(|| {
                        format!(
                            "missing root node {} for line {}",
                            line.root_node_id, line.id
                        )
                    })?;
                let parsed_fen: Fen = root_fen.parse().map_err(|e| {
                    format!("invalid root FEN '{root_fen}' for line {}: {e}", line.id)
                })?;
                let mut pos: Chess =
                    parsed_fen
                        .into_position(CastlingMode::Standard)
                        .map_err(|e| {
                            format!("illegal root FEN '{root_fen}' for line {}: {e}", line.id)
                        })?;

                let line_moves = self.db.get_course_line_moves(&line.id)?;
                let mut tokens = Vec::with_capacity(line_moves.len() + 1);
                for (idx, (move_id, _, _)) in line_moves.iter().enumerate() {
                    let edge = self
                        .db
                        .get_repertoire_move(*move_id)?
                        .ok_or_else(|| format!("missing repertoire move {move_id}"))?;
                    let uci: Uci = edge
                        .uci
                        .parse()
                        .map_err(|e| format!("bad UCI '{}' in line {}: {e}", edge.uci, line.id))?;
                    let m = uci.to_move(&pos).map_err(|e| {
                        format!("illegal move '{}' in line {}: {e}", edge.uci, line.id)
                    })?;
                    let san = SanPlus::from_move(pos.clone(), &m).to_string();
                    let fullmove = pos.fullmoves().get();
                    match pos.turn() {
                        Color::White => tokens.push(format!("{fullmove}. {san}")),
                        Color::Black => {
                            if idx == 0 {
                                tokens.push(format!("{fullmove}... {san}"));
                            } else {
                                tokens.push(san);
                            }
                        }
                    }
                    if let Some((side, _)) = self.db.get_node_side_and_fen(edge.parent_id)? {
                        if let Some(note) =
                            self.db.get_move_note(&edge.parent_fen, &side, &edge.uci)?
                        {
                            if let Some(comment) = crate::line_notes::note_pgn_comment(&note) {
                                tokens.push(comment);
                            }
                        }
                    }
                    pos.play_unchecked(&m);
                }
                tokens.push("*".to_string());

                let mut headers = vec![
                    format!("[Event \"{}\"]", escape_pgn_header(&line.title)),
                    format!("[ChapterName \"{}\"]", escape_pgn_header(&chapter.title)),
                    format!("[Side \"{}\"]", escape_pgn_header(&course.side)),
                ];
                if db_manager::normalize_fen(&root_fen) != STANDARD_START_FEN {
                    headers.push("[SetUp \"1\"]".to_string());
                    headers.push(format!("[FEN \"{}\"]", escape_pgn_header(&root_fen)));
                }
                pgn_blocks.push(format!("{}\n\n{}", headers.join("\n"), tokens.join(" ")));
            }
        }

        Ok(pgn_blocks.join("\n\n"))
    }

    pub fn get_smart_session(
        &self,
        course_id: Option<&str>,
        mode: &str,
        limit: usize,
    ) -> Result<Vec<SmartSessionLine>, String> {
        let today = tree::local_now_str();
        let line_ids = self
            .db
            .get_smart_session_lines(course_id, mode, &today, limit)?;
        let mut out = Vec::with_capacity(line_ids.len());
        for line_id in line_ids {
            let Some(line) = self.db.get_course_line(&line_id)? else {
                continue;
            };
            let (side, start_fen) = self
                .db
                .get_node_side_and_fen(line.root_node_id)?
                .unwrap_or_else(|| {
                    (
                        "White".to_string(),
                        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_string(),
                    )
                });
            let status = self.db.course_line_status(&line_id, &today)?;
            out.push(SmartSessionLine {
                line_id,
                title: line.title,
                side,
                status,
                start_fen,
            });
        }
        Ok(out)
    }

    pub fn lookup_position(
        &self,
        fen: &str,
        side: Option<&str>,
    ) -> Result<Vec<RepertoireMoveView>, String> {
        let canonical = fen
            .parse::<Fen>()
            .map_err(|e| format!("invalid FEN '{fen}': {e}"))?
            .into_position::<Chess>(CastlingMode::Standard)
            .map_err(|e| format!("illegal FEN '{fen}': {e}"))
            .map(|pos| tree::position_key(&pos))?;

        let sides: Vec<&str> = match side.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) if s.eq_ignore_ascii_case("white") => vec!["White"],
            Some(s) if s.eq_ignore_ascii_case("black") => vec!["Black"],
            Some(other) => return Err(format!("invalid side '{other}' (expected White or Black)")),
            None => vec!["White", "Black"],
        };
        let mut out = Vec::new();
        for s in sides {
            for edge in self.db.get_repertoire_moves_from(&canonical, s)? {
                out.push(RepertoireMoveView::from(edge));
            }
        }
        Ok(out)
    }

    pub fn get_due_moves(
        &self,
        side: Option<&str>,
        mistakes_only: bool,
        limit: usize,
    ) -> Result<Vec<RepertoireMoveView>, String> {
        let today = tree::local_now_str();
        let side_filter = side
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
        let due = self.db.get_due_repertoire_moves(&today)?;
        let mut out = Vec::new();
        for m in due {
            if mistakes_only && m.source != "mistake" {
                continue;
            }
            if let Some(sf) = side_filter {
                let node_side = self
                    .db
                    .get_node_side_and_fen(m.parent_id)?
                    .map(|(s, _)| s)
                    .unwrap_or_default();
                if !node_side.eq_ignore_ascii_case(sf) {
                    continue;
                }
            }
            out.push(RepertoireMoveView::from(m));
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn grade_move(
        &mut self,
        move_id: i64,
        rating_str: &str,
        source: &str,
        course_id: Option<&str>,
        line_id: Option<&str>,
    ) -> Result<GradeResult, String> {
        let rating = parse_rating(rating_str)?;
        let edge = self
            .db
            .get_repertoire_move(move_id)?
            .ok_or_else(|| format!("repertoire move not found: {move_id}"))?;
        let today_days = today_epoch_days();
        tree::grade_edge_with_event(
            &mut self.db,
            &edge,
            rating,
            today_days,
            source,
            course_id,
            line_id,
        )?;
        let updated = self
            .db
            .get_repertoire_move(move_id)?
            .ok_or_else(|| format!("repertoire move disappeared after grading: {move_id}"))?;
        Ok(GradeResult {
            move_id,
            san: updated.san,
            uci: updated.uci,
            rating: format!("{rating:?}"),
            new_reps: updated.srs_reps,
            new_due_date: updated.srs_due_date,
            new_stability: updated.fsrs_stability,
            new_difficulty: updated.fsrs_difficulty,
        })
    }

    pub fn import_repertoire_pgn(
        &mut self,
        pgn: &str,
        side: &str,
        chapter_id: Option<&str>,
        source: &str,
    ) -> Result<ImportRepertoireResult, String> {
        let canonical_side = if side.eq_ignore_ascii_case("white") {
            "White"
        } else if side.eq_ignore_ascii_case("black") {
            "Black"
        } else {
            return Err(format!("invalid side '{side}' (expected White or Black)"));
        };
        let target_chapter = match chapter_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(ch) => ch.to_string(),
            None => self.db.ensure_uncategorized_chapter(canonical_side)?,
        };
        let (new_edges, named_lines) = tree::import_pgn_as_course_lines(
            &mut self.db,
            pgn,
            canonical_side,
            source,
            &target_chapter,
        )?;
        Ok(ImportRepertoireResult {
            side: canonical_side.to_string(),
            chapter_id: target_chapter,
            new_edges,
            named_lines,
        })
    }

    pub fn list_games(&self, limit: usize) -> Result<Vec<GameSummary>, String> {
        let games = self.db.get_games()?;
        let mut out = Vec::with_capacity(games.len().min(limit));
        for g in games.into_iter().take(limit) {
            let positions = self.db.get_positions_for_game(&g.id)?;
            let analyzed_plies = positions
                .iter()
                .filter(|p| p.centipawn_loss.is_some())
                .count();
            let acc_overall: Option<f32> = self
                .db
                .conn
                .query_row(
                    "SELECT accuracy_overall FROM games WHERE id = ?1",
                    [g.id.as_str()],
                    |row| row.get::<_, Option<f64>>(0),
                )
                .ok()
                .flatten()
                .map(|v| v as f32);
            out.push(GameSummary {
                id: g.id,
                source: g.source,
                white: g.white,
                black: g.black,
                result: g.result,
                eco: g.eco,
                played_at: g.played_at,
                accuracy_overall: acc_overall,
                total_plies: positions.len(),
                analyzed_plies,
            });
        }
        Ok(out)
    }

    pub fn ingest_pgn_game(&mut self, pgn: &str, source: &str) -> Result<String, String> {
        let parsed = pgn_processor::parse_pgn(pgn);
        if parsed.moves.is_empty() {
            return Err("PGN contains no legal moves".to_string());
        }
        let fens_and_moves = pgn_processor::game_to_fen_and_uci_from_fen(
            &parsed.moves,
            parsed.headers.get("FEN").map(String::as_str),
        )?;
        let white = parsed
            .headers
            .get("White")
            .cloned()
            .unwrap_or_else(|| "WhitePlayer".to_string());
        let black = parsed
            .headers
            .get("Black")
            .cloned()
            .unwrap_or_else(|| "BlackPlayer".to_string());
        let date = parsed
            .headers
            .get("Date")
            .filter(|d| !d.is_empty() && !d.contains('?'))
            .map(|d| d.replace('.', "-"))
            .unwrap_or_else(tree::local_now_str);
        let content_hash = fnv1a_64(pgn.trim().as_bytes()) as u32;
        let game_id =
            format!("{}_{}_{}_{:08x}", white, black, date, content_hash).replace(' ', "_");

        let game = GameRecord {
            id: game_id.clone(),
            source: source.to_string(),
            white,
            black,
            result: parsed.result,
            eco: parsed.headers.get("ECO").cloned(),
            pgn: pgn.to_string(),
            played_at: Some(date),
        };
        self.db.run_in_savepoint(|db| {
            db.insert_game(&game)?;
            for (ply, (fen, uci_move)) in fens_and_moves.into_iter().enumerate() {
                db.insert_position(&PositionRecord {
                    id: format!("{}_{}", game_id, ply + 1),
                    game_id: game_id.clone(),
                    ply: (ply + 1) as u32,
                    fen,
                    played_move: uci_move,
                    centipawn_loss: None,
                    mistake_class: None,
                    best_move: None,
                    tactical_theme: None,
                    tactical_note: None,
                    eval_cp: None,
                    analysis_run_id: None,
                })?;
            }
            Ok(())
        })?;
        Ok(game_id)
    }

    pub fn analyze_game(&mut self, game_id: &str, depth: u32) -> Result<AnalysisSummary, String> {
        self.analyze_game_with_progress(game_id, depth, |_| {})
    }

    pub fn analyze_game_with_progress<F>(
        &mut self,
        game_id: &str,
        depth: u32,
        mut on_ply: F,
    ) -> Result<AnalysisSummary, String>
    where
        F: FnMut(AnalysisPlyProgress),
    {
        let game = self
            .db
            .get_game_by_id(game_id)?
            .ok_or_else(|| format!("game not found: {game_id}"))?;
        let positions = self.db.get_positions_for_game(game_id)?;
        if positions.is_empty() {
            return Err(format!("game {game_id} has no stored positions"));
        }

        let depth = depth.clamp(1, 30);
        // You wait for this review: ask for the whole thread budget (batch workers
        // override the role with `engine_controller::budget::with_role`).
        let mut sf = engine_controller::budget::with_role(
            engine_controller::budget::role_override()
                .unwrap_or(engine_controller::budget::EngineRole::Review),
            || StockfishEngine::new(&self.stockfish_path),
        )?;
        let limits = SearchLimits {
            movetime_ms: review_time_cap_ms(depth),
            ..Default::default()
        };
        let run_started_at = tree::utc_timestamp_str();
        static ANALYSIS_RUN_SEQUENCE: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let run_id = format!(
            "analysis_{}_{}_{}",
            game_id,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            ANALYSIS_RUN_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        self.db.start_analysis_run(&db_manager::AnalysisRun {
            id: run_id.clone(),
            game_id: game_id.to_string(),
            engine_name: sf.engine_name().to_string(),
            engine_id: sf.engine_id().map(str::to_string),
            depth,
            multipv: 2,
            movetime_cap_ms: limits.movetime_ms,
            started_at: run_started_at,
            finished_at: None,
            plies_total: 0,
            plies_failed: 0,
        })?;
        let user_side = tree::user_side_for_game(&game.white, &game.black);
        struct PlyOutcome {
            loss: Option<i32>,
            eval_pair: Option<(i32, i32)>,
            class: Option<MoveClass>,
            is_book: bool,
        }
        let total_plies = positions.len();
        let mut failed_plies = 0u32;
        let mut ply_writes: Vec<PlyWrite> = Vec::with_capacity(positions.len());
        let mut eval_outcomes: Vec<PlyOutcome> = Vec::with_capacity(total_plies);

        for (ply_index, pos) in positions.iter().enumerate() {
            if self
                .cancel
                .as_ref()
                .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            {
                return Err(ANALYSIS_CANCELLED.to_string());
            }
            let is_book = is_book_move(&self.db, &pos.fen, &pos.played_move, user_side.as_deref());
            let pos_before: Option<Chess> = pos
                .fen
                .parse::<Fen>()
                .ok()
                .and_then(|f| f.into_position(CastlingMode::Standard).ok());
            let played_mv: Option<Move> = pos_before.as_ref().and_then(|chess| {
                let uci: Uci = pos.played_move.parse().ok()?;
                uci.to_move(chess).ok()
            });
            let pos_after: Option<Chess> = pos_before
                .as_ref()
                .zip(played_mv.as_ref())
                .and_then(|(chess, m)| chess.clone().play(m).ok());
            let post_fen = pos_after
                .as_ref()
                .map(|p| Fen::from_position(p.clone(), EnPassantMode::Legal).to_string())
                .unwrap_or_else(|| pos.fen.clone());

            // Book moves only feed the eval graph, so a shallow search is plenty.
            let ply_depth = if is_book {
                depth.min(BOOK_PLY_DEPTH)
            } else {
                depth
            };
            // Two lines: the best move and the runner-up (for Great / Miss / only-move).
            let Ok(analysis) = sf.analyze_fen_limited(
                &pos.fen,
                AnalysisConfig {
                    depth: ply_depth,
                    multipv: 2,
                },
                &limits,
            ) else {
                failed_plies += 1;
                ply_writes.push(failed_ply_write(pos, &run_id));
                eval_outcomes.push(PlyOutcome {
                    loss: None,
                    eval_pair: None,
                    class: None,
                    is_book,
                });
                on_ply(AnalysisPlyProgress {
                    ply_index,
                    total_plies,
                    post_fen,
                    played_uci: pos.played_move.clone(),
                    white_eval_cp: None,
                    class_name: String::new(),
                });
                continue;
            };
            let Some(top_var) = analysis.variations.first() else {
                failed_plies += 1;
                ply_writes.push(failed_ply_write(pos, &run_id));
                eval_outcomes.push(PlyOutcome {
                    loss: None,
                    eval_pair: None,
                    class: None,
                    is_book,
                });
                on_ply(AnalysisPlyProgress {
                    ply_index,
                    total_plies,
                    post_fen,
                    played_uci: pos.played_move.clone(),
                    white_eval_cp: None,
                    class_name: String::new(),
                });
                continue;
            };
            let best_score = top_var.score.to_cp_side_to_move();

            let (played_score, score_from_pre_move): (Option<i32>, bool) =
                if analysis.bestmove == pos.played_move {
                    (Some(best_score), true)
                } else if let Some(v) = analysis
                    .variations
                    .iter()
                    .find(|var| var.pv.first().is_some_and(|m| m == &pos.played_move))
                {
                    (Some(v.score.to_cp_side_to_move()), true)
                } else {
                    match pos_after.as_ref() {
                        Some(played_chess) if played_chess.is_checkmate() => (Some(10_000), false),
                        Some(played_chess)
                            if played_chess.is_stalemate()
                                || played_chess.is_insufficient_material() =>
                        {
                            (Some(0), false)
                        }
                        Some(_) => {
                            // Score the played move from the same position, searching only
                            // that move: it reuses the hash from the search just done.
                            let restricted = sf
                                .analyze_fen_limited(
                                    &pos.fen,
                                    AnalysisConfig {
                                        depth: ply_depth,
                                        multipv: 1,
                                    },
                                    &SearchLimits {
                                        searchmoves: vec![pos.played_move.clone()],
                                        // One root move on a warm hash: half the time is plenty.
                                        movetime_ms: limits.movetime_ms.map(|ms| ms / 2),
                                    },
                                )
                                .ok()
                                .and_then(|na| {
                                    na.variations
                                        .first()
                                        .filter(|v| v.pv.first() == Some(&pos.played_move))
                                        .map(|v| v.score.to_cp_side_to_move())
                                });
                            match restricted {
                                Some(cp) => (Some(cp), true),
                                // Engines that ignore `searchmoves`: search the position
                                // after the move instead.
                                None => (
                                    sf.analyze_fen_limited(
                                        &post_fen,
                                        AnalysisConfig {
                                            depth: ply_depth,
                                            multipv: 1,
                                        },
                                        &limits,
                                    )
                                    .ok()
                                    .and_then(|na| {
                                        na.variations.first().map(|v| -v.score.to_cp_side_to_move())
                                    }),
                                    false,
                                ),
                            }
                        }
                        None => (None, false),
                    }
                };

            let Some(played_score) = played_score else {
                failed_plies += 1;
                ply_writes.push(failed_ply_write(pos, &run_id));
                eval_outcomes.push(PlyOutcome {
                    loss: None,
                    eval_pair: None,
                    class: None,
                    is_book,
                });
                on_ply(AnalysisPlyProgress {
                    ply_index,
                    total_plies,
                    post_fen,
                    played_uci: pos.played_move.clone(),
                    white_eval_cp: None,
                    class_name: String::new(),
                });
                continue;
            };
            let loss = (best_score - played_score).max(0);
            let second_best_cp_stm = analysis
                .variations
                .get(1)
                .map(|v| v.score.to_cp_side_to_move());
            let is_only_legal_move = pos_before
                .as_ref()
                .is_some_and(|p| p.legal_moves().len() <= 1);
            let is_checkmate = pos_after.as_ref().is_some_and(|p| p.is_checkmate());
            let is_material_sacrifice = match (&pos_before, &played_mv, &pos_after) {
                (Some(b), Some(m), Some(a)) => detect_material_sacrifice(b, m, a),
                _ => false,
            };

            let class_enum = engine_controller::classify_move_rich(MoveClassificationContext {
                best_cp_stm: best_score,
                played_cp_stm: played_score,
                second_best_cp_stm,
                played_is_best: analysis.bestmove == pos.played_move,
                is_book,
                is_material_sacrifice,
                is_checkmate,
                is_only_legal_move,
            });
            eval_outcomes.push(PlyOutcome {
                loss: Some(loss),
                eval_pair: Some((best_score, played_score)),
                class: Some(class_enum),
                is_book,
            });

            let best_move = (!analysis.bestmove.is_empty()).then(|| analysis.bestmove.clone());
            let is_mistake_class = matches!(
                class_enum,
                MoveClass::Miss | MoveClass::Mistake | MoveClass::Blunder
            );
            let diagnosis = if is_mistake_class {
                best_move
                    .as_deref()
                    .and_then(|bm| tactical::scrutinize_mistake(&pos.fen, &pos.played_move, bm))
            } else {
                None
            };
            let played_san = pos_before
                .as_ref()
                .zip(played_mv.as_ref())
                .map(|(chess, m)| SanPlus::from_move(chess.clone(), m).to_string())
                .unwrap_or_else(|| pos.played_move.clone());
            let best_san = best_move.as_deref().and_then(|bm| uci_to_san(&pos.fen, bm));
            let coach_note = if is_checkmate {
                format!("Checkmate! {played_san} finishes the game.")
            } else {
                build_move_coach_note(
                    class_enum,
                    pos_before.as_ref(),
                    &pos.played_move,
                    &played_san,
                    best_move.as_deref(),
                    best_san.as_deref(),
                    best_score,
                    played_score,
                    loss,
                    diagnosis.as_ref(),
                )
            };

            // Convert pre-move mate-in-N to post-move evaluation for storage so the
            // eval bar and graph reflect the position AFTER `played_move` (including checkmate).
            let post_move_stm_score = if is_checkmate {
                10_000
            } else if pos_after
                .as_ref()
                .is_some_and(|p| p.is_stalemate() || p.is_insufficient_material())
            {
                0
            } else if score_from_pre_move && (8_000..10_000).contains(&played_score) {
                (played_score + 50).min(10_000)
            } else {
                played_score
            };

            let white_eval_cp = if side_to_move_label(&pos.fen) == "White" {
                post_move_stm_score
            } else {
                post_move_stm_score.saturating_neg()
            };

            let class_name = format!("{class_enum:?}");
            let mut updated = pos.clone();
            updated.centipawn_loss = Some(loss);
            updated.mistake_class = Some(class_name.clone());
            updated.best_move = best_move;
            updated.tactical_theme = diagnosis.as_ref().map(|d| d.primary_motif.to_string());
            updated.tactical_note = Some(coach_note);
            updated.eval_cp = Some(white_eval_cp);
            updated.analysis_run_id = Some(run_id.clone());
            ply_writes.push(PlyWrite {
                motifs: diagnosis.as_ref().and_then(motif_list),
                position: updated,
            });

            on_ply(AnalysisPlyProgress {
                ply_index,
                total_plies,
                post_fen,
                played_uci: pos.played_move.clone(),
                white_eval_cp: Some(white_eval_cp),
                class_name,
            });
        }

        let acc_input: Vec<accuracy::EvalMove> = positions
            .iter()
            .zip(eval_outcomes.iter())
            .filter_map(|(pos, outcome)| {
                outcome
                    .eval_pair
                    .map(|(best_cp, played_cp)| accuracy::EvalMove {
                        ply: pos.ply,
                        white: side_to_move_label(&pos.fen) == "White",
                        best_cp,
                        played_cp,
                    })
            })
            .collect();
        // Without a known user side, score White.
        let user_is_white = user_side.as_deref() != Some("Black");
        let phase_fens: Vec<(u32, &str)> = positions
            .iter()
            .map(|pos| (pos.ply, pos.fen.as_str()))
            .collect();
        let acc = accuracy::side_game_accuracy(&acc_input, &phase_fens, user_is_white);
        // Publish the whole run at once: every ply, the run's finish and the accuracy.
        let finished_at = tree::utc_timestamp_str();
        self.db.run_in_savepoint(|db| {
            write_ply_results(db, &ply_writes)?;
            db.finish_analysis_run(&run_id, &finished_at, total_plies as u32, failed_plies)?;
            db.update_game_accuracy(
                game_id,
                acc.overall,
                acc.opening,
                acc.middlegame,
                acc.endgame,
            )
        })?;

        let mut mistake_lines_created = 0usize;
        if let Some(ref side) = user_side {
            let worst = positions
                .iter()
                .zip(eval_outcomes.iter())
                .filter(|(pos, outcome)| {
                    !outcome.is_book
                        && matches!(
                            outcome.class,
                            Some(MoveClass::Miss | MoveClass::Mistake | MoveClass::Blunder)
                        )
                        && outcome.loss.is_some()
                        && side_to_move_label(&pos.fen) == side
                })
                .max_by_key(|(_, outcome)| outcome.loss.unwrap_or(0));
            if let Some((pos_record, outcome)) = worst {
                if let Some(loss) = outcome.loss.filter(|&l| l >= 60) {
                    if let Ok(root_analysis) = sf.analyze_fen(
                        &pos_record.fen,
                        AnalysisConfig {
                            depth: depth.max(10),
                            multipv: 1,
                        },
                    ) {
                        let best = root_analysis.bestmove.clone();
                        if !best.is_empty() {
                            let diag = tactical::scrutinize_mistake(
                                &pos_record.fen,
                                &pos_record.played_move,
                                &best,
                            );
                            if let Ok((_, after_best, _)) = tree::add_move_edge(
                                &mut self.db,
                                &pos_record.fen,
                                &best,
                                side,
                                "mistake",
                            ) {
                                let mut branches: Vec<(String, Vec<String>)> = Vec::new();
                                if let Ok(reply_analysis) = sf.analyze_fen(
                                    &after_best,
                                    AnalysisConfig {
                                        depth: depth.max(8),
                                        multipv: 3,
                                    },
                                ) {
                                    let mut seen = HashSet::new();
                                    for var in reply_analysis.variations.iter().take(3) {
                                        let Some(reply) = var.pv.first() else {
                                            continue;
                                        };
                                        if !seen.insert(reply.clone()) {
                                            continue;
                                        }
                                        let reply_san = uci_to_san(&after_best, reply)
                                            .unwrap_or_else(|| reply.clone());
                                        let Ok((_, after_reply, _)) = tree::add_move_edge(
                                            &mut self.db,
                                            &after_best,
                                            reply,
                                            side,
                                            "mistake",
                                        ) else {
                                            continue;
                                        };
                                        let mut branch_ucis = vec![best.clone(), reply.clone()];
                                        if let Ok(fu) = sf.analyze_fen(
                                            &after_reply,
                                            AnalysisConfig {
                                                depth: depth.max(8),
                                                multipv: 1,
                                            },
                                        ) {
                                            if !fu.bestmove.is_empty()
                                                && tree::add_move_edge(
                                                    &mut self.db,
                                                    &after_reply,
                                                    &fu.bestmove,
                                                    side,
                                                    "mistake",
                                                )
                                                .is_ok()
                                            {
                                                branch_ucis.push(fu.bestmove);
                                            }
                                        }
                                        branches.push((reply_san, branch_ucis));
                                    }
                                }
                                if branches.is_empty() {
                                    branches.push((String::new(), vec![best.clone()]));
                                }
                                if let Ok(chapter_id) = self.db.ensure_mistake_course_chapter(side)
                                {
                                    let motif_suffix = diag
                                        .as_ref()
                                        .filter(|d| d.primary_motif != "unclear")
                                        .map(|d| {
                                            format!(" [{}]", d.primary_motif.replace('_', " "))
                                        })
                                        .unwrap_or_default();
                                    let move_num = pos_record.ply.div_ceil(2);
                                    for (reply_san, branch_ucis) in &branches {
                                        let branch_tag = if reply_san.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" vs {reply_san}")
                                        };
                                        let title = format!(
                                            "{} vs {} (Move {}{branch_tag}){motif_suffix}",
                                            game.white, game.black, move_num
                                        );
                                        if tree::import_uci_line_as_course_line(
                                            &mut self.db,
                                            &pos_record.fen,
                                            branch_ucis,
                                            side,
                                            "mistake",
                                            &chapter_id,
                                            &title,
                                        )
                                        .is_ok()
                                        {
                                            mistake_lines_created += 1;
                                        }
                                    }
                                }
                                let outcome =
                                    match diag.as_ref().filter(|d| d.primary_motif != "unclear") {
                                        Some(d) => format!(
                                            "{} ({loss} centipawn loss at move {})",
                                            d.primary_motif.replace('_', " "),
                                            pos_record.ply.div_ceil(2)
                                        ),
                                        None => format!(
                                            "worst drop ({loss} centipawn loss at move {})",
                                            pos_record.ply.div_ceil(2)
                                        ),
                                    };
                                let _ = self.db.insert_training_event(&TrainingEventRecord {
                                    id: format!("mistake_tree_{game_id}"),
                                    user_id: "default_user".to_string(),
                                    kind: "mistake_tree".to_string(),
                                    target_id: game_id.to_string(),
                                    outcome,
                                    score_delta: 0.0,
                                    created_at: tree::utc_timestamp_str(),
                                });
                            }
                        }
                    }
                }
            }
        }

        let classified_plies = eval_outcomes.iter().filter(|o| o.loss.is_some()).count();
        Ok(AnalysisSummary {
            game_id: game_id.to_string(),
            classified_plies,
            total_plies: positions.len(),
            accuracy_overall: acc.overall,
            accuracy_opening: acc.opening,
            accuracy_middlegame: acc.middlegame,
            accuracy_endgame: acc.endgame,
            mistake_lines_created,
            engine_notice: engine_notice(&self.stockfish_path),
        })
    }

    pub fn get_game_review(&self, game_id: &str) -> Result<GameReviewReport, String> {
        let game = self
            .db
            .get_game_by_id(game_id)?
            .ok_or_else(|| format!("game not found: {game_id}"))?;
        let positions = self.db.get_positions_for_game(game_id)?;
        let (acc_overall, acc_opening, acc_middlegame, acc_endgame) = self
            .db
            .conn
            .query_row(
                "SELECT accuracy_overall, accuracy_opening, accuracy_middlegame, accuracy_endgame
                 FROM games WHERE id = ?1",
                [game_id],
                |row| {
                    Ok((
                        row.get::<_, Option<f64>>(0)?.map(|v| v as f32),
                        row.get::<_, Option<f64>>(1)?.map(|v| v as f32),
                        row.get::<_, Option<f64>>(2)?.map(|v| v as f32),
                        row.get::<_, Option<f64>>(3)?.map(|v| v as f32),
                    ))
                },
            )
            .unwrap_or((None, None, None, None));

        let plies = positions
            .into_iter()
            .map(|p| {
                let played_san =
                    uci_to_san(&p.fen, &p.played_move).unwrap_or_else(|| p.played_move.clone());
                let best_move_san = p.best_move.as_deref().and_then(|bm| uci_to_san(&p.fen, bm));
                ReviewedPly {
                    ply: p.ply,
                    fen_before: p.fen,
                    played_uci: p.played_move,
                    played_san,
                    centipawn_loss: p.centipawn_loss,
                    mistake_class: p.mistake_class,
                    best_move_uci: p.best_move,
                    best_move_san,
                    tactical_theme: p.tactical_theme,
                    tactical_note: p.tactical_note,
                    eval_cp: p.eval_cp,
                }
            })
            .collect();

        Ok(GameReviewReport {
            game_id: game.id,
            white: game.white,
            black: game.black,
            result: game.result,
            eco: game.eco,
            played_at: game.played_at,
            accuracy_overall: acc_overall,
            accuracy_opening: acc_opening,
            accuracy_middlegame: acc_middlegame,
            accuracy_endgame: acc_endgame,
            plies,
        })
    }

    pub fn evaluate_fen(
        &self,
        fen: &str,
        depth: u32,
        multipv: u32,
    ) -> Result<PositionEvalReport, String> {
        let parsed: Fen = fen
            .parse()
            .map_err(|e| format!("invalid FEN '{fen}': {e}"))?;
        let base_pos: Chess = parsed
            .into_position(CastlingMode::Standard)
            .map_err(|e| format!("illegal FEN '{fen}': {e}"))?;

        let mut sf = StockfishEngine::new(&self.stockfish_path)?;
        let res = sf.analyze_fen(
            fen,
            AnalysisConfig {
                depth: depth.clamp(1, 30),
                multipv: multipv.clamp(1, 5),
            },
        )?;

        let bestmove_san = (!res.bestmove.is_empty())
            .then(|| uci_to_san(fen, &res.bestmove))
            .flatten();

        let lines = res
            .variations
            .into_iter()
            .map(|v| {
                let mut pos = base_pos.clone();
                let mut pv_san = Vec::with_capacity(v.pv.len());
                for uci_str in &v.pv {
                    if let Ok(uci) = uci_str.parse::<Uci>() {
                        if let Ok(m) = uci.to_move(&pos) {
                            pv_san.push(San::from_move(&pos, &m).to_string());
                            pos.play_unchecked(&m);
                            continue;
                        }
                    }
                    break;
                }
                let score_display = match v.score {
                    Score::Centipawns(cp) => format!("{:+.2}", cp as f64 / 100.0),
                    Score::Mate(m) => format!("M{m}"),
                };
                EvaluatedLine {
                    multipv: v.multipv,
                    depth: v.depth,
                    score_cp: v.score.to_cp_side_to_move(),
                    score_display,
                    pv_uci: v.pv,
                    pv_san,
                }
            })
            .collect();

        Ok(PositionEvalReport {
            fen: fen.to_string(),
            side_to_move: side_to_move_label(fen).to_string(),
            bestmove_uci: res.bestmove,
            bestmove_san,
            lines,
            engine_notice: engine_notice(&self.stockfish_path),
        })
    }

    pub fn scrutinize(
        &self,
        fen: &str,
        played_uci: &str,
        best_uci: &str,
    ) -> Result<ScrutinizeReport, String> {
        let diag = tactical::scrutinize_mistake(fen, played_uci, best_uci).ok_or_else(|| {
            "could not scrutinize moves (check FEN/UCI legality and ensure played != best)"
                .to_string()
        })?;
        Ok(ScrutinizeReport {
            fen: fen.to_string(),
            played_uci: played_uci.to_string(),
            best_uci: best_uci.to_string(),
            primary_motif: diag.primary_motif.to_string(),
            secondary_motifs: diag
                .secondary_motifs
                .into_iter()
                .map(str::to_string)
                .collect(),
            note: diag.note,
        })
    }

    pub fn next_puzzle(&self, max_difficulty: Option<i32>) -> Result<PuzzleView, String> {
        Ok(self.next_scheduled_puzzle(max_difficulty, &[])?.puzzle)
    }

    pub fn next_weakness_matched_puzzle(
        &self,
        max_difficulty: Option<i32>,
    ) -> Result<PuzzleView, String> {
        Ok(self.next_scheduled_puzzle(max_difficulty, &[])?.puzzle)
    }

    pub fn opening_deviation_report(
        &self,
        limit_games: usize,
    ) -> Result<OpeningDeviationReport, String> {
        const MAX_OPENING_PLIES: usize = 24;
        const TOP_ENTRIES_LIMIT: usize = 20;

        let games: Vec<GameRecord> = self.db.get_games()?.into_iter().take(limit_games).collect();
        let games_scanned = games.len();

        let mut user_devs: HashMap<(String, String, String), OpeningDeviationEntry> =
            HashMap::new();
        let mut opp_novs: HashMap<(String, String, String), OpeningDeviationEntry> = HashMap::new();

        for game in &games {
            let sides: Vec<String> = match tree::user_side_for_game(&game.white, &game.black) {
                Some(side) => vec![side],
                None => vec!["White".to_string(), "Black".to_string()],
            };

            let positions = self.db.get_positions_for_game(&game.id)?;
            let plies: Vec<(u32, String, String)> = if !positions.is_empty() {
                positions
                    .into_iter()
                    .take(MAX_OPENING_PLIES)
                    .map(|p| (p.ply, p.fen, p.played_move))
                    .collect()
            } else {
                let parsed = pgn_processor::parse_pgn(&game.pgn);
                pgn_processor::game_to_fen_and_uci_from_fen(
                    &parsed.moves,
                    parsed.headers.get("FEN").map(String::as_str),
                )
                .unwrap_or_default()
                .into_iter()
                .take(MAX_OPENING_PLIES)
                .enumerate()
                .map(|(idx, (fen, uci))| ((idx + 1) as u32, fen, uci))
                .collect()
            };

            for rep_side in &sides {
                for (ply, fen, played_uci) in &plies {
                    let canonical_fen = fen
                        .parse::<Fen>()
                        .ok()
                        .and_then(|f| f.into_position::<Chess>(CastlingMode::Standard).ok())
                        .map(|pos| tree::position_key(&pos))
                        .unwrap_or_else(|| db_manager::normalize_fen(fen));

                    let mut rep_moves = self
                        .db
                        .get_repertoire_moves_from(&canonical_fen, rep_side)?;
                    rep_moves.retain(|m| m.source != "mistake");
                    if rep_moves.is_empty() {
                        break;
                    }
                    if rep_moves.iter().any(|m| m.uci == *played_uci) {
                        continue;
                    }

                    let mover_is_user = side_to_move_label(fen) == rep_side;
                    let mut expected_moves_san: Vec<String> = rep_moves
                        .iter()
                        .filter(|m| !mover_is_user || m.is_my_move)
                        .map(|m| m.san.clone())
                        .collect();
                    if expected_moves_san.is_empty() {
                        expected_moves_san = rep_moves.iter().map(|m| m.san.clone()).collect();
                    }
                    expected_moves_san.sort();
                    expected_moves_san.dedup();

                    let played_san =
                        uci_to_san(fen, played_uci).unwrap_or_else(|| played_uci.clone());
                    let key = (canonical_fen.clone(), rep_side.clone(), played_uci.clone());
                    let target = if mover_is_user {
                        &mut user_devs
                    } else {
                        &mut opp_novs
                    };
                    target
                        .entry(key)
                        .and_modify(|e| e.count += 1)
                        .or_insert_with(|| OpeningDeviationEntry {
                            fen: canonical_fen,
                            ply: *ply,
                            side: rep_side.clone(),
                            played_uci: played_uci.clone(),
                            played_san,
                            expected_moves_san,
                            count: 1,
                            sample_game_id: game.id.clone(),
                        });
                    break;
                }
            }
        }

        let mut top_user_deviations: Vec<OpeningDeviationEntry> = user_devs.into_values().collect();
        let mut top_opponent_novelties: Vec<OpeningDeviationEntry> =
            opp_novs.into_values().collect();
        let sort_entries = |a: &OpeningDeviationEntry, b: &OpeningDeviationEntry| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.ply.cmp(&b.ply))
                .then_with(|| a.fen.cmp(&b.fen))
                .then_with(|| a.played_uci.cmp(&b.played_uci))
        };
        top_user_deviations.sort_by(sort_entries);
        top_opponent_novelties.sort_by(sort_entries);
        top_user_deviations.truncate(TOP_ENTRIES_LIMIT);
        top_opponent_novelties.truncate(TOP_ENTRIES_LIMIT);

        Ok(OpeningDeviationReport {
            games_scanned,
            top_user_deviations,
            top_opponent_novelties,
        })
    }

    /// Check a puzzle solution and record the attempt (no elapsed time known).
    pub fn check_puzzle(
        &mut self,
        puzzle_id: &str,
        played_uci_moves: &[String],
    ) -> Result<PuzzleCheckResult, String> {
        self.check_puzzle_timed(puzzle_id, played_uci_moves, None)
    }

    /// Like [`Self::check_puzzle`]; `elapsed_secs` > `PUZZLE_HESITATION_SECS` grades Hard.
    pub fn check_puzzle_timed(
        &mut self,
        puzzle_id: &str,
        played_uci_moves: &[String],
        elapsed_secs: Option<u64>,
    ) -> Result<PuzzleCheckResult, String> {
        let puzzle: PuzzleRecord = self
            .db
            .get_puzzle(puzzle_id)?
            .ok_or_else(|| format!("puzzle not found: {puzzle_id}"))?;

        let expected: Vec<String> = puzzle
            .solution_uci
            .split_whitespace()
            .map(str::to_string)
            .collect();
        // Solver moves are even indices of solution_uci (0, 2, 4, ...).
        let expected_solver_moves: Vec<&str> = expected
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 2 == 0)
            .map(|(_, s)| s.as_str())
            .collect();

        let exact_match = played_uci_moves.len() == expected_solver_moves.len()
            && played_uci_moves
                .iter()
                .zip(expected_solver_moves.iter())
                .all(|(a, b)| a.eq_ignore_ascii_case(b));

        // Also accept an alternative checkmate on the final solver move.
        let mut solved = exact_match;
        if !solved && played_uci_moves.len() == expected_solver_moves.len() {
            if let Ok(parsed) = puzzle.fen.parse::<Fen>() {
                if let Ok(mut pos) = parsed.into_position::<Chess>(CastlingMode::Standard) {
                    let mut all_ok = true;
                    for (step, played) in played_uci_moves.iter().enumerate() {
                        let exp_idx = step * 2;
                        let Ok(uci) = played.parse::<Uci>() else {
                            all_ok = false;
                            break;
                        };
                        let Ok(m) = uci.to_move(&pos) else {
                            all_ok = false;
                            break;
                        };
                        let is_last = step + 1 == played_uci_moves.len();
                        let matches_expected = expected
                            .get(exp_idx)
                            .is_some_and(|e| e.eq_ignore_ascii_case(played));
                        pos.play_unchecked(&m);
                        if !(matches_expected || is_last && pos.is_checkmate()) {
                            all_ok = false;
                            break;
                        }
                        if let Some(reply) = expected.get(exp_idx + 1) {
                            if let Some(rm) =
                                reply.parse::<Uci>().ok().and_then(|u| u.to_move(&pos).ok())
                            {
                                pos.play_unchecked(&rm);
                            }
                        }
                    }
                    solved = all_ok;
                }
            }
        }

        let attempt = self.record_puzzle_attempt(&puzzle.id, solved, elapsed_secs)?;
        let new_rating = attempt.new_puzzle_rating;

        let expected_solution_san = puzzle.fen.parse::<Fen>().ok().and_then(|f| {
            let mut pos: Chess = f.into_position(CastlingMode::Standard).ok()?;
            let mut sans = Vec::with_capacity(expected.len());
            for uci_str in &expected {
                let uci: Uci = uci_str.parse().ok()?;
                let m = uci.to_move(&pos).ok()?;
                sans.push(San::from_move(&pos, &m).to_string());
                pos.play_unchecked(&m);
            }
            Some(sans.join(" "))
        });

        Ok(PuzzleCheckResult {
            puzzle_id: puzzle.id,
            solved,
            expected_solution_uci: puzzle.solution_uci,
            expected_solution_san,
            new_rating,
        })
    }

    pub fn doctor(&self) -> Result<DoctorReport, String> {
        let integrity: String = self
            .db
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        let fk_errors: usize = {
            let mut stmt = self
                .db
                .conn
                .prepare("PRAGMA foreign_key_check")
                .map_err(|e| e.to_string())?;
            let count = stmt
                .query_map([], |_| Ok(()))
                .map_err(|e| e.to_string())?
                .count();
            count
        };
        let mut table_counts = BTreeMap::new();
        for tbl in [
            "courses",
            "course_chapters",
            "course_lines",
            "course_line_moves",
            "repertoire_nodes",
            "repertoire_moves",
            "games",
            "positions",
            "puzzles",
            "review_events",
            "training_events",
        ] {
            let count: i64 = self
                .db
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {tbl}"), [], |row| row.get(0))
                .unwrap_or(0);
            table_counts.insert(tbl.to_string(), count);
        }

        Ok(DoctorReport {
            db_path: self.db_path.clone(),
            integrity_check: integrity,
            foreign_key_errors: fk_errors,
            engine_path: self.stockfish_path.clone(),
            engine_is_mock: self.stockfish_path.contains("mock-stockfish"),
            table_counts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_analysis_clears_stale_position_fields_and_tags_attempt() {
        let mut position = PositionRecord {
            id: "p1".into(),
            game_id: "g1".into(),
            ply: 1,
            fen: "fen".into(),
            played_move: "e2e4".into(),
            centipawn_loss: Some(120),
            mistake_class: Some("Blunder".into()),
            best_move: Some("d2d4".into()),
            tactical_theme: Some("fork".into()),
            tactical_note: Some("old note".into()),
            eval_cp: Some(-200),
            analysis_run_id: None,
        };
        clear_stale_analysis(&mut position, "new-run");
        assert_eq!(position.centipawn_loss, None);
        assert_eq!(position.mistake_class, None);
        assert_eq!(position.best_move, None);
        assert_eq!(position.tactical_theme, None);
        assert_eq!(position.tactical_note, None);
        assert_eq!(position.eval_cp, None);
        assert_eq!(position.analysis_run_id.as_deref(), Some("new-run"));
    }

    #[test]
    fn failed_ply_also_clears_its_stored_motif_list() {
        let mut svc = test_service();
        svc.db
            .insert_game(&db_manager::GameRecord {
                id: "g1".into(),
                source: "t".into(),
                white: "You".into(),
                black: "Bot".into(),
                result: None,
                eco: None,
                pgn: String::new(),
                played_at: None,
            })
            .unwrap();
        let position = PositionRecord {
            id: "g1_1".into(),
            game_id: "g1".into(),
            ply: 1,
            fen: "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".into(),
            played_move: "e2e4".into(),
            centipawn_loss: Some(120),
            mistake_class: Some("Blunder".into()),
            best_move: Some("d2d4".into()),
            tactical_theme: Some("fork".into()),
            tactical_note: None,
            eval_cp: Some(-200),
            analysis_run_id: Some("old-run".into()),
        };
        svc.db.insert_position(&position).unwrap();
        svc.db
            .set_position_motifs("g1_1", Some("fork,hanging_piece"))
            .unwrap();
        write_ply_results(&mut svc.db, &[failed_ply_write(&position, "new-run")]).unwrap();
        assert!(svc.db.position_motifs_for_game("g1").unwrap().is_empty());
        let stored = &svc.db.get_positions_for_game("g1").unwrap()[0];
        assert_eq!(stored.tactical_theme, None);
        assert_eq!(stored.analysis_run_id.as_deref(), Some("new-run"));
    }

    fn test_service() -> ForgeService {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        store.run_migrations().unwrap();
        ForgeService::from_store(store, ":memory:", "mock-stockfish")
    }

    #[test]
    fn weakness_positions_use_the_games_monotonic_phase() {
        let svc = test_service();
        svc.db
            .conn
            .execute_batch(
                "INSERT INTO games (id, source, white, black, pgn) VALUES ('g', 't', 'a', 'b', '');
                 INSERT INTO positions (id, game_id, ply, fen, played_move, centipawn_loss, mistake_class) VALUES
                 ('p1', 'g', 1, '8/8/8/8/8/4k3/4P3/4K3 w - - 0 11', 'e2e3', 300, 'Blunder'),
                 ('p3', 'g', 3, 'rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1', 'e2e4', 300, 'Blunder');",
            )
            .unwrap();
        let rows = svc.weakness_positions();
        assert_eq!(rows.len(), 2);
        // The later position looks like an opening in isolation but the game is past it.
        assert!(rows.iter().all(|r| r.5 == phase::GamePhase::Endgame));
    }

    #[test]
    fn review_queue_puzzle_is_served_first_then_scheduled() {
        let mut svc = test_service();
        svc.db
            .insert_game(&db_manager::GameRecord {
                id: "g1".into(),
                source: "t".into(),
                white: "You".into(),
                black: "Bot".into(),
                result: None,
                eco: None,
                pgn: String::new(),
                played_at: None,
            })
            .unwrap();
        for (id, own) in [("lichess_x", false), ("own_g1_12", true)] {
            let p = db_manager::PuzzleRecord {
                id: id.into(),
                fen: "6k1/5ppp/8/8/8/8/5PPP/R5K1 w - - 0 1".into(),
                solution_uci: "a1a8".into(),
                theme: "mateIn1".into(),
                difficulty: 1500,
            };
            if own {
                svc.db.insert_own_puzzle(&p, "g1", 12).unwrap();
            } else {
                svc.db.insert_puzzle(&p).unwrap();
            }
        }
        svc.db.queue_review_puzzles("g1", None).unwrap();
        let first = svc
            .next_filtered_puzzle(&crate::puzzle_sched::PuzzleFilter::default(), &[])
            .unwrap();
        assert_eq!(
            (first.puzzle.id.as_str(), first.reason.as_str()),
            ("own_g1_12", "review")
        );
        // A theme filter or the Lichess source skips the queue.
        let lichess = crate::puzzle_sched::PuzzleFilter {
            source: Some("lichess".into()),
            ..Default::default()
        };
        assert_ne!(
            svc.next_filtered_puzzle(&lichess, &[]).unwrap().reason,
            "review"
        );
        svc.record_puzzle_attempt("own_g1_12", true, Some(5))
            .unwrap();
        assert!(svc.db.review_puzzle_queue().unwrap().is_empty());
    }

    #[test]
    fn a_just_missed_puzzle_is_not_served_again_in_the_same_session() {
        use crate::puzzle_sched::PuzzleFilter;
        let mut svc = test_service();
        for id in ["p1", "p2"] {
            svc.db
                .insert_puzzle(&db_manager::PuzzleRecord {
                    id: id.into(),
                    fen: "6k1/5ppp/8/8/8/8/5PPP/R5K1 w - - 0 1".into(),
                    solution_uci: "a1a8".into(),
                    theme: "mateIn1".into(),
                    difficulty: 1500,
                })
                .unwrap();
        }
        // Missed: FSRS makes it due again right away.
        svc.record_puzzle_attempt("p1", false, Some(20)).unwrap();
        let seen = vec!["p1".to_string()];
        let pick = svc
            .next_filtered_puzzle(&PuzzleFilter::default(), &seen)
            .unwrap();
        assert_eq!(pick.puzzle.id, "p2");
    }

    #[test]
    fn missed_puzzles_can_be_retried() {
        use crate::puzzle_sched::PuzzleFilter;
        let mut svc = test_service();
        for id in ["p1", "p2"] {
            svc.db
                .insert_puzzle(&db_manager::PuzzleRecord {
                    id: id.into(),
                    fen: "6k1/5ppp/8/8/8/8/5PPP/R5K1 w - - 0 1".into(),
                    solution_uci: "a1a8".into(),
                    theme: "mateIn1".into(),
                    difficulty: 1500,
                })
                .unwrap();
        }
        let missed = PuzzleFilter {
            missed_only: true,
            ..Default::default()
        };
        assert_eq!(
            svc.next_filtered_puzzle(&missed, &[]).unwrap_err(),
            "no missed puzzles"
        );
        svc.db
            .record_puzzle_solve(&db_manager::PuzzleSolve {
                puzzle_id: "p2".into(),
                solved: true,
                tries: 2,
                seconds: 40,
                correct_moves: 1,
                created_at: "2026-12-09T10:00:00Z".into(),
            })
            .unwrap();
        let pick = svc.next_filtered_puzzle(&missed, &[]).unwrap();
        assert_eq!(
            (pick.puzzle.id.as_str(), pick.reason.as_str()),
            ("p2", "missed")
        );
        assert!(svc
            .next_filtered_puzzle(&missed, &["p2".to_string()])
            .is_err());
    }

    #[test]
    fn create_rename_delete_course_chapter_and_export_pgn() {
        let mut svc = test_service();

        let created = svc
            .create_course("Italian Game", "White", "Classical e4 lines", "e4,italian")
            .unwrap();
        assert_eq!(created.title, "Italian Game");
        assert_eq!(created.side, "White");
        let chapters = svc.db.get_course_chapters(&created.id).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].title, "Main");

        let ch2 = svc.create_chapter(&created.id, "Two Knights").unwrap();
        assert_eq!(svc.db.get_course_chapters(&created.id).unwrap().len(), 2);

        assert!(svc
            .rename_course(&created.id, "Italian Game Repertoire")
            .unwrap());
        assert_eq!(
            svc.db.get_course(&created.id).unwrap().unwrap().title,
            "Italian Game Repertoire"
        );

        // Import a standard startpos line into Main chapter
        let pgn_in = "[Event \"Giuoco Piano\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 *";
        let imp = svc
            .import_repertoire_pgn(pgn_in, "White", Some(&chapters[0].id), "pgn")
            .unwrap();
        assert_eq!(imp.named_lines, 1);

        // Add a custom-FEN line starting with Black to move into chapter 2
        let custom_fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        tree::import_uci_line_as_course_line(
            &mut svc.db,
            custom_fen,
            &["e7e5".to_string(), "g1f3".to_string()],
            "White",
            "manual",
            &ch2,
            "From After e4",
        )
        .unwrap();

        // A personal note on 1.e4 is exported as a "Note:" comment.
        let start_fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        svc.db
            .set_move_note(start_fen, "White", "e2e4", "open {the} centre", "t")
            .unwrap();
        let exported = svc.export_course_pgn(&created.id).unwrap();
        assert!(exported.contains("[Event \"Giuoco Piano\"]"));
        assert!(exported.contains("[ChapterName \"Main\"]"));
        assert!(exported.contains("[Side \"White\"]"));
        assert!(exported.contains("1. e4 {Note: open the centre} e5 2. Nf3 Nc6 3. Bc4 Bc5 *"));
        assert!(exported.contains("[Event \"From After e4\"]"));
        assert!(exported.contains("[ChapterName \"Two Knights\"]"));
        assert!(exported.contains("[SetUp \"1\"]"));
        assert!(exported
            .contains("[FEN \"rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1\"]"));
        assert!(exported.contains("1... e5 2. Nf3 *"));

        // Exported first block parses cleanly via pgn_processor
        let first_block = exported.split("\n\n[").next().unwrap();
        let parsed = pgn_processor::parse_pgn(first_block);
        assert_eq!(parsed.moves, vec!["e4", "e5", "Nf3", "Nc6", "Bc4", "Bc5"]);

        assert!(svc.delete_course(&created.id).unwrap());
        assert!(svc.db.get_course(&created.id).unwrap().is_none());
    }

    #[test]
    fn smart_session_and_status_separate_review_due_from_undiscovered() {
        let mut svc = test_service();
        let course = svc
            .create_course("Scotch", "White", "Scotch Game", "e4")
            .unwrap();
        let chapter_id = svc.db.get_course_chapters(&course.id).unwrap()[0]
            .id
            .clone();

        svc.import_repertoire_pgn(
            "[Event \"Scotch Main\"]\n\n1. e4 e5 2. Nf3 Nc6 3. d4 *",
            "White",
            Some(&chapter_id),
            "pgn",
        )
        .unwrap();

        // Initially all user moves are undiscovered, so review_due_openings == 0 and undiscovered_openings > 0.
        let st = svc.status().unwrap();
        assert_eq!(st.review_due_openings, 0);
        assert_eq!(st.due_openings, 0);
        assert_eq!(st.undiscovered_openings, 3);

        let learn = svc
            .get_smart_session(Some(&course.id), "learn_new", 5)
            .unwrap();
        assert_eq!(learn.len(), 1);
        assert_eq!(learn[0].title, "Scotch Main");
        assert_eq!(learn[0].side, "White");
        assert_eq!(learn[0].status, "Undiscovered");

        let review_before = svc
            .get_smart_session(Some(&course.id), "review_due", 5)
            .unwrap();
        assert!(review_before.is_empty());

        // Mark all required moves as reviewed and due today -> line becomes Review Due.
        let today = tree::local_now_str();
        let moves = svc.db.get_course_line_moves(&learn[0].line_id).unwrap();
        for (mid, _, is_req) in moves {
            if is_req {
                svc.db
                    .update_repertoire_move_fsrs(mid, 2.0, 5.0, &today, 1, &today)
                    .unwrap();
            }
        }

        let st_after = svc.status().unwrap();
        assert_eq!(st_after.review_due_openings, 3);
        assert_eq!(st_after.due_openings, 3);
        assert_eq!(st_after.undiscovered_openings, 0);

        let review_after = svc
            .get_smart_session(Some(&course.id), "review_due", 5)
            .unwrap();
        assert_eq!(review_after.len(), 1);
        assert_eq!(review_after[0].status, "Review Due");
    }

    #[test]
    fn next_weakness_matched_puzzle_prefers_top_tactical_motif() {
        let mut svc = test_service();

        // Seed an analyzed game with a back_rank_weakness mistake by the user ("You").
        let game_id = svc
            .ingest_pgn_game("[White \"You\"]\n[Black \"Opponent\"]\n\n1. e4 e5 *", "pgn")
            .unwrap();
        let mut positions = svc.db.get_positions_for_game(&game_id).unwrap();
        positions[0].centipawn_loss = Some(250);
        positions[0].mistake_class = Some("Blunder".to_string());
        positions[0].tactical_theme = Some("back_rank_weakness".to_string());
        positions[0].eval_cp = Some(-240);
        svc.db.insert_position(&positions[0]).unwrap();

        // Seed two puzzles: one backRankMate and one fork.
        svc.db
            .insert_puzzle(&PuzzleRecord {
                id: "pz_backrank".to_string(),
                fen: "6k1/5ppp/8/8/8/8/5PPP/4R1K1 w - - 0 1".to_string(),
                solution_uci: "e1e8".to_string(),
                theme: "backRankMate".to_string(),
                difficulty: 1200,
            })
            .unwrap();
        svc.db
            .insert_puzzle(&PuzzleRecord {
                id: "pz_fork".to_string(),
                fen: "r1bqkb1r/pppp1ppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3"
                    .to_string(),
                solution_uci: "d8f6".to_string(),
                theme: "fork".to_string(),
                difficulty: 1200,
            })
            .unwrap();

        let matched = svc.next_weakness_matched_puzzle(Some(1800)).unwrap();
        assert_eq!(matched.id, "pz_backrank");
        assert_eq!(matched.theme, "backRankMate");

        // Also confirm get_game_review exposes eval_cp.
        let review = svc.get_game_review(&game_id).unwrap();
        assert_eq!(review.plies[0].eval_cp, Some(-240));
    }

    #[test]
    fn opening_deviation_report_aggregates_user_deviations_and_opponent_novelties() {
        let mut svc = test_service();
        let course = svc
            .create_course("Ruy Lopez", "White", "Mainline", "e4")
            .unwrap();
        let chapter_id = svc.db.get_course_chapters(&course.id).unwrap()[0]
            .id
            .clone();

        svc.import_repertoire_pgn(
            "[Event \"Ruy Main\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bb5 *",
            "White",
            Some(&chapter_id),
            "pgn",
        )
        .unwrap();

        // Game 1: User deviates at ply 3 (plays Bc4 instead of Nf3)
        svc.ingest_pgn_game(
            "[White \"You\"]\n[Black \"Opp1\"]\n[Date \"2026.07.01\"]\n\n1. e4 e5 2. Bc4 Nc6 *",
            "pgn",
        )
        .unwrap();
        // Game 2: Opponent novelty at ply 2 (plays c5 instead of e5)
        svc.ingest_pgn_game(
            "[White \"You\"]\n[Black \"Opp2\"]\n[Date \"2026.07.02\"]\n\n1. e4 c5 2. Nf3 d6 *",
            "pgn",
        )
        .unwrap();
        // Game 3: Same opponent novelty at ply 2 (plays c5 again)
        svc.ingest_pgn_game(
            "[White \"You\"]\n[Black \"Opp3\"]\n[Date \"2026.07.03\"]\n\n1. e4 c5 2. Nc3 Nc6 *",
            "pgn",
        )
        .unwrap();

        let report = svc.opening_deviation_report(10).unwrap();
        assert_eq!(report.games_scanned, 3);

        assert_eq!(report.top_user_deviations.len(), 1);
        let udev = &report.top_user_deviations[0];
        assert_eq!(udev.ply, 3);
        assert_eq!(udev.side, "White");
        assert_eq!(udev.played_san, "Bc4");
        assert_eq!(udev.expected_moves_san, vec!["Nf3".to_string()]);
        assert_eq!(udev.count, 1);

        assert_eq!(report.top_opponent_novelties.len(), 1);
        let onov = &report.top_opponent_novelties[0];
        assert_eq!(onov.ply, 2);
        assert_eq!(onov.side, "White");
        assert_eq!(onov.played_san, "c5");
        assert_eq!(onov.expected_moves_san, vec!["e5".to_string()]);
        assert_eq!(onov.count, 2);
    }

    #[test]
    fn detect_material_sacrifice_distinguishes_real_sacrifices_from_trades_and_checks() {
        let parse_and_check = |fen: &str, uci_str: &str| -> bool {
            let pos: Chess = fen
                .parse::<Fen>()
                .unwrap()
                .into_position(CastlingMode::Standard)
                .unwrap();
            let mv = uci_str.parse::<Uci>().unwrap().to_move(&pos).unwrap();
            let after = pos.clone().play(&mv).unwrap();
            detect_material_sacrifice(&pos, &mv, &after)
        };

        // Greek gift Bxh7+ (undefended bishop captures pawn, king can recapture): true sacrifice.
        assert!(parse_and_check(
            "r1bq1rk1/pppn1ppp/4pn2/3p4/1b1P4/2NBPN2/PPP2PPP/R1BQ1RK1 w - - 0 7",
            "d3h7"
        ));
        // Knight sacrificed onto square attacked by Black pawn on e6 (even though defended by pawn on c4): true sacrifice.
        assert!(parse_and_check(
            "r1bqkbnr/ppp2ppp/4p3/3p4/2PP4/2N5/PP2PPPP/R1BQKBNR w KQkq - 0 4",
            "c3d5"
        ));
        // Simple equal trade Nxd5 capturing Black's knight on d5: NOT a sacrifice.
        assert!(!parse_and_check(
            "r1bqkb1r/ppp2ppp/4p3/3n4/3P4/2N5/PPP2PPP/R1BQKBNR w KQkq - 0 5",
            "c3d5"
        ));
        // Routine safe rook check Ra8+: NOT a sacrifice.
        assert!(!parse_and_check("4k3/8/8/8/8/8/R7/4K3 w - - 0 1", "a2a8"));
        // Castling: NOT a sacrifice.
        assert!(!parse_and_check(
            "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1",
            "e1h1"
        ));
        // Pawn move: NOT a piece sacrifice.
        assert!(!parse_and_check(
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "e2e4"
        ));
    }

    #[test]
    fn motif_list_puts_primary_first_and_skips_unclear() {
        let d = tactical::TacticalDiagnosis {
            primary_motif: "fork",
            secondary_motifs: vec!["hanging_piece"],
            note: String::new(),
        };
        assert_eq!(motif_list(&d).as_deref(), Some("fork,hanging_piece"));
        let unclear = tactical::TacticalDiagnosis {
            primary_motif: "unclear",
            secondary_motifs: vec![],
            note: String::new(),
        };
        assert_eq!(motif_list(&unclear), None);
    }

    #[test]
    fn build_move_coach_note_produces_rich_coaching_for_every_class() {
        let start = Chess::default();
        let book = build_move_coach_note(
            MoveClass::Book,
            Some(&start),
            "e2e4",
            "e4",
            Some("e2e4"),
            Some("e4"),
            30,
            30,
            0,
            None,
        );
        assert!(book.contains("Book move"));
        assert!(book.contains("e4"));

        let brilliant = build_move_coach_note(
            MoveClass::Brilliant,
            Some(&start),
            "g1f3",
            "Nf3",
            Some("g1f3"),
            Some("Nf3"),
            150,
            150,
            0,
            None,
        );
        assert!(brilliant.contains("Brilliant!!"));
        assert!(brilliant.contains("sacrifices material"));

        let great = build_move_coach_note(
            MoveClass::Great,
            Some(&start),
            "e2e4",
            "e4",
            Some("e2e4"),
            Some("e4"),
            120,
            120,
            0,
            None,
        );
        assert!(great.contains("Great move!"));
        assert!(great.contains("critical move"));

        let good = build_move_coach_note(
            MoveClass::Good,
            Some(&start),
            "d2d3",
            "d3",
            Some("e2e4"),
            Some("e4"),
            30,
            -10,
            40,
            None,
        );
        assert!(good.contains("Good move!"));
        assert!(good.contains("Another strong option was e4."));

        let diag = tactical::TacticalDiagnosis {
            primary_motif: "hanging_piece",
            secondary_motifs: vec![],
            note: "Leaves a knight undefended on c3.".to_string(),
        };
        let blunder = build_move_coach_note(
            MoveClass::Blunder,
            Some(&start),
            "a2a3",
            "a3",
            Some("e2e4"),
            Some("e4"),
            30,
            -180,
            210,
            Some(&diag),
        );
        assert!(blunder.contains("Blunder (-2.1):"));
        assert!(blunder.contains("Leaves a knight undefended on c3."));
        assert!(blunder.contains("Stronger was"));
        assert!(blunder.contains("e4"));
    }

    fn test_engine_path() -> Option<String> {
        let mock_bin = if cfg!(windows) {
            "mock-stockfish.exe"
        } else {
            "mock-stockfish"
        };
        if let Ok(exe) = std::env::current_exe() {
            if let Some(target_profile_dir) = exe.parent().and_then(|p| p.parent()) {
                let candidate = target_profile_dir.join(mock_bin);
                if candidate.is_file() {
                    return Some(candidate.to_string_lossy().to_string());
                }
            }
        }
        engine_controller::discover_stockfish().map(|p| p.to_string_lossy().to_string())
    }

    #[test]
    fn analyze_game_with_progress_emits_sequential_ply_updates_with_valid_post_fens() {
        let Some(engine_path) = test_engine_path() else {
            eprintln!("no stockfish or mock-stockfish binary available; skipping");
            return;
        };
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        store.run_migrations().unwrap();
        let mut svc = ForgeService::from_store(store, ":memory:", &engine_path);

        let game_id = svc
            .ingest_pgn_game(
                "[White \"You\"]\n[Black \"Opponent\"]\n\n1. e4 e5 2. Nf3 Nc6 *",
                "pgn",
            )
            .unwrap();

        let mut progress_events: Vec<AnalysisPlyProgress> = Vec::new();
        let summary = svc
            .analyze_game_with_progress(&game_id, 1, |p| progress_events.push(p))
            .unwrap();

        let expected_ucis = ["e2e4", "e7e5", "g1f3", "b8c6"];
        assert_eq!(summary.total_plies, expected_ucis.len());
        assert_eq!(progress_events.len(), expected_ucis.len());
        let run = svc.db.latest_analysis_run(&game_id).unwrap().unwrap();
        assert_eq!(run.depth, 1);
        assert!(!run.engine_name.is_empty());
        assert!(run.engine_id.as_deref().is_some_and(|id| !id.is_empty()));
        assert_eq!(run.plies_total as usize, expected_ucis.len());
        assert_eq!(run.plies_failed, 0);
        let stored = svc.db.get_positions_for_game(&game_id).unwrap();
        assert!(stored
            .iter()
            .all(|p| p.analysis_run_id.as_deref() == Some(run.id.as_str())));

        let mut expected_board = Chess::default();
        for (i, (ev, &expected_uci)) in progress_events.iter().zip(expected_ucis.iter()).enumerate()
        {
            assert_eq!(ev.ply_index, i);
            assert_eq!(ev.total_plies, expected_ucis.len());
            assert_eq!(ev.played_uci, expected_uci);
            assert!(ev.white_eval_cp.is_some());
            assert!(!ev.class_name.is_empty());

            let mv = expected_uci
                .parse::<Uci>()
                .unwrap()
                .to_move(&expected_board)
                .unwrap();
            expected_board = expected_board.play(&mv).unwrap();
            let expected_post_fen =
                Fen::from_position(expected_board.clone(), EnPassantMode::Legal).to_string();
            assert_eq!(ev.post_fen, expected_post_fen);
            let parsed_fen: Fen = ev.post_fen.parse().unwrap();
            assert!(parsed_fen
                .into_position::<Chess>(CastlingMode::Standard)
                .is_ok());
        }
    }

    #[test]
    fn cancelled_reanalysis_leaves_the_previous_run_untouched() {
        let Some(engine_path) = test_engine_path() else {
            eprintln!("no stockfish or mock-stockfish binary available; skipping");
            return;
        };
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        store.run_migrations().unwrap();
        let mut svc = ForgeService::from_store(store, ":memory:", &engine_path);
        let game_id = svc
            .ingest_pgn_game(
                "[White \"You\"]\n[Black \"Opponent\"]\n\n1. e4 e5 2. Nf3 Nc6 *",
                "pgn",
            )
            .unwrap();
        svc.analyze_game_with_progress(&game_id, 1, |_| {}).unwrap();
        let first_run = svc.db.latest_analysis_run(&game_id).unwrap().unwrap();
        let before = svc.db.get_positions_for_game(&game_id).unwrap();

        // Cancel the second run after its first ply.
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        svc.cancel = Some(cancel.clone());
        let result = svc.analyze_game_with_progress(&game_id, 2, |_| {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        assert_eq!(result.unwrap_err(), ANALYSIS_CANCELLED);

        assert_eq!(svc.db.get_positions_for_game(&game_id).unwrap(), before);
        let latest = svc.db.latest_analysis_run(&game_id).unwrap().unwrap();
        assert_eq!(latest.id, first_run.id);
        assert_eq!(latest.depth, 1);
    }
}
