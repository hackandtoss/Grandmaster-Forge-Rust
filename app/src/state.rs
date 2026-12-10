use db_manager::{PuzzleRecord, SqliteStore};
use shakmaty::Chess;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub type RefreshFn = Arc<dyn Fn() + Send + Sync>;

/// Shared handles every controller's `wire` needs.
#[derive(Clone)]
pub struct AppCtx {
    pub state: Arc<Mutex<AppState>>,
    pub db_path: Arc<str>,
    pub refresh_data: RefreshFn,
    pub refresh_courses_catalog: RefreshFn,
}

pub(crate) struct AppState {
    pub(crate) db: SqliteStore,
    pub(crate) db_path: Arc<str>,
    pub(crate) stockfish_path: String,
    pub(crate) top_weakness_motif: Option<String>,
    // Tree-based & line-scoped drill session
    pub(crate) drill_side: String, // "White" | "Black"
    pub(crate) drill_chess: Chess, // current drill position (kept)
    pub(crate) drill_expected: Vec<db_manager::RepertoireMoveRecord>, // my-move edges at current node
    pub(crate) drill_start_edge: Option<db_manager::RepertoireMoveRecord>,
    pub(crate) drill_line_moves: Vec<db_manager::RepertoireMoveRecord>, // ordered edges when drilling a named course line
    pub(crate) drill_line_cursor: usize,
    pub(crate) drill_prompt_at: Option<std::time::Instant>, // when the current your-move prompt appeared
    pub(crate) drill_pending_promo: Option<(String, String)>,
    pub(crate) drill_session_queue: Vec<String>,
    pub(crate) drill_session_mode: Option<String>,
    pub(crate) drill_session_total: usize,
    pub(crate) drill_session_index: usize,
    pub(crate) drill_show_new_hint: bool,
    pub(crate) drill_hint_level: u8,
    pub(crate) drill_wrong_restore: Option<DrillWrongRestore>,
    // Learn / Practice / Drill modes
    pub(crate) run_mode: RunMode,
    pub(crate) run_mistakes: u32,
    pub(crate) run_hints: u32,
    pub(crate) run_was_review: bool, // Practice run of a line whose review was due
    pub(crate) run_marks: Vec<u8>,   // per ply: 0 pending, 1 correct, 2 missed, 3 opponent
    pub(crate) ply_wrong: u32,       // wrong attempts on the current ply
    pub(crate) guided_ply: bool,     // Practice: lesson-style guidance for the current ply
    pub(crate) run_dirty: bool,      // a run was recorded; UI data needs a refresh
    pub(crate) drill_queue: Vec<String>, // Drill: lines still to play (after the current one)
    pub(crate) drill_round_total: usize,
    pub(crate) drill_round_index: usize,
    pub(crate) drill_streak: u32,
    pub(crate) drill_streak_round_best: u32,
    pub(crate) drill_streak_best: u32,
    // Game Review interactive "Retry Mistakes", Coaching Hints & Show Follow-Up state
    pub(crate) review_retry_chess: Chess,
    pub(crate) review_retry_best_uci: String,
    pub(crate) review_retry_played_uci: String,
    pub(crate) review_retry_solved: bool,
    pub(crate) review_retry_wrong_attempt: bool,
    pub(crate) review_retry_pending_promo: Option<(String, String)>,
    pub(crate) review_retry_side_filter: Option<String>, // Some("White") | Some("Black") | None
    pub(crate) review_hint_level: u8,
    pub(crate) review_followup_fens: Vec<String>,
    pub(crate) review_followup_ucis: Vec<String>,
    pub(crate) review_followup_evals: Vec<Option<i32>>,
    pub(crate) review_followup_cursor: usize,
    pub(crate) review_followup_busy: Arc<AtomicBool>,
    // Repertoire builder state
    pub(crate) builder_chess: Chess,
    pub(crate) builder_staged_uci: Vec<String>,
    pub(crate) builder_selected_sq: Option<usize>,
    pub(crate) builder_color: String,
    pub(crate) builder_pending_promo: Option<(String, String)>,
    // Play-vs-bot session (engine lives in its own Mutex so Stockfish never blocks AppState)
    pub(crate) play_chess: Chess,
    pub(crate) play_moves_uci: Vec<String>,
    pub(crate) play_eval_history: Vec<Option<i32>>,
    pub(crate) play_side: String, // user's color: "White" | "Black"
    pub(crate) play_bot_mode: forge_core::bot::BotMode,
    pub(crate) play_bot_style: forge_core::bot::BotStyle,
    pub(crate) play_persona_id: Option<String>,
    pub(crate) play_endgame_specialty: forge_core::bot::EndgameSpecialty,
    pub(crate) play_trap_affinity: f64,
    pub(crate) play_engine_kind: String, // "stockfish" | "maia"
    pub(crate) play_maia_install: Option<engine_controller::maia::MaiaInstallation>,
    pub(crate) play_maia_engine: Arc<Mutex<Option<(u32, engine_controller::maia::MaiaEngine)>>>,
    pub(crate) play_clock: forge_core::clock::ChessClock,
    pub(crate) play_clock_last_tick: Option<std::time::Instant>,
    pub(crate) play_weakness_profile: forge_core::bot::WeaknessSparProfile,
    pub(crate) play_hint_level: u8,
    pub(crate) play_hint_uci: Option<String>,
    pub(crate) play_hint_busy: Arc<AtomicBool>,
    pub(crate) play_course_id: Option<String>,
    pub(crate) play_course_title: String,
    pub(crate) play_last_opp_capture_sq: Option<shakmaty::Square>,
    pub(crate) play_engine: Arc<Mutex<Option<engine_controller::StockfishEngine>>>,
    pub(crate) play_lichess_cache:
        Arc<Mutex<std::collections::HashMap<String, lichess_client::explorer::ExplorerResponse>>>,
    pub(crate) play_generation: u64,
    pub(crate) play_pending_promo: Option<(String, String)>,
    pub(crate) play_deviations: Vec<String>,
    pub(crate) play_plies_in_book: u32,
    pub(crate) play_left_book_at: Option<u32>,
    pub(crate) last_play_game_id: Option<String>,
    // Puzzle trainer session
    pub(crate) puzzle_current: Option<PuzzleRecord>,
    pub(crate) puzzle_chess: Chess, // current puzzle position (kept in sync with plays)
    pub(crate) puzzle_solution: Vec<String>, // solution UCI line: solver move, reply, solver move, …
    pub(crate) puzzle_index: usize,          // next expected index into puzzle_solution
    pub(crate) puzzle_failed: bool,          // first wrong move / reveal already recorded
    pub(crate) puzzle_pending_promo: Option<(String, String)>,
    pub(crate) puzzle_started_at: Option<std::time::Instant>, // when the current puzzle was shown
    pub(crate) puzzle_seen_ids: Vec<String>, // puzzles served this session (scheduler exclude list)
    pub(crate) puzzle_attempt_recorded: bool, // first outcome already written for the current puzzle
    pub(crate) puzzle_session: PuzzleSession, // solved/tried and rating change since launch
    // Endgame trainer session
    pub(crate) endgame_drill_id: Option<String>,
    pub(crate) endgame_chess: Chess,
    /// Positions of the current drill (start first, current last) for repetition / 50-move draws.
    pub(crate) endgame_history: Vec<Chess>,
    pub(crate) endgame_plies: u32,
    pub(crate) endgame_generation: u64,
    pub(crate) endgame_pending_promo: Option<(String, String)>,
    pub(crate) endgame_hint_level: u8,
    pub(crate) endgame_hint_uci: Option<String>,
    pub(crate) endgame_hint_busy: Arc<AtomicBool>,
    pub(crate) endgame_run: EndgameRun,
    pub(crate) endgame_engine: Arc<Mutex<Option<engine_controller::StockfishEngine>>>,
    // In-flight guards for background tasks
    pub(crate) sync_lichess_busy: Arc<AtomicBool>,
    pub(crate) sync_chesscom_busy: Arc<AtomicBool>,
    pub(crate) fetch_puzzles_busy: Arc<AtomicBool>,
    pub(crate) adopt_explorer_busy: Arc<AtomicBool>,
    pub(crate) build_tree_busy: Arc<AtomicBool>,
    pub(crate) sync_studies_busy: Arc<AtomicBool>,
    pub(crate) import_lines_busy: Arc<AtomicBool>,
    pub(crate) analyzing_games: Arc<Mutex<std::collections::HashSet<String>>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RunMode {
    Learn,
    Practice,
    Drill,
}

impl RunMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            RunMode::Learn => "learn",
            RunMode::Practice => "practice",
            RunMode::Drill => "drill",
        }
    }
}

pub(crate) fn lock_state(state: &Arc<Mutex<AppState>>) -> std::sync::MutexGuard<'_, AppState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) struct BusyGuard(pub(crate) Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Pre-move snapshot kept while the drill shows an off-repertoire move, so "Try Again" can
/// put the piece back (`AppState::drill_wrong_restore`).
pub(crate) struct DrillWrongRestore {
    pub(crate) chess: Chess,
    pub(crate) last_from: i32,
    pub(crate) last_to: i32,
}

/// Generation counter for background drill evals; stale results are dropped.
pub(crate) static DRILL_EVAL_GEN: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Lazily started Stockfish used only for the drill eval bar.
pub(crate) static DRILL_EVAL_ENGINE: Mutex<Option<engine_controller::StockfishEngine>> =
    Mutex::new(None);

pub(crate) struct GameAnalysisGuard {
    pub(crate) set: Arc<Mutex<std::collections::HashSet<String>>>,
    pub(crate) game_id: String,
}

impl Drop for GameAnalysisGuard {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.game_id);
    }
}

/// Puzzle results since the app started (shown under the trainer controls).
/// The endgame drill being played: moves to take back, help used, move quality.
#[derive(Default)]
pub(crate) struct EndgameRun {
    /// Position and ply count before each of the user's moves.
    pub(crate) history: Vec<(Chess, u32)>,
    /// Tablebase move quality (0..1) per user move; `None` where it could not judge.
    pub(crate) scores: Vec<Option<f32>>,
    pub(crate) hints: u32,
    pub(crate) takebacks: u32,
    /// Fewest moves to mate from the start, when the tablebase knows it.
    pub(crate) optimal_moves: Option<u32>,
}

impl EndgameRun {
    /// Mean move quality as a percentage, over the moves that could be judged.
    pub(crate) fn accuracy(&self) -> Option<f32> {
        let judged: Vec<f32> = self.scores.iter().flatten().copied().collect();
        (!judged.is_empty()).then(|| judged.iter().sum::<f32>() * 100.0 / judged.len() as f32)
    }

    pub(crate) fn assisted(&self) -> bool {
        self.hints > 0 || self.takebacks > 0
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PuzzleSession {
    pub(crate) tried: u32,
    pub(crate) solved: u32,
    pub(crate) rating_change: i32,
}
