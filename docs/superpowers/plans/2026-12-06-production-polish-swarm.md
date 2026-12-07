# Production polish swarm — architecture plan (2026-12-06)

Lead: Opus 5.5. Workers: Sonnet 5.5, each in an isolated copy of the workspace
(`C:\tmp\gf\<W>`), editing ONLY the files it owns. The lead merges owned files back
into `C:\Users\penet\Grandmaster-Forge-Rust\app` and wires features together.

Baseline (already done by lead): the inline `slint::slint!{}` block was moved verbatim to
`app/ui/app.slint`; `app/build.rs` compiles it with `slint-build = "=1.16.1"`;
`main.rs` uses `slint::include_modules!();`. 147 tests pass, clippy clean.

## Invariants (all workers)

1. `shakmaty` only for legality/FEN/SAN/UCI. No custom board model.
2. Canonical position identity = `db_manager::normalize_fen` (EnPassantMode::Legal) over
   `repertoire_nodes` + `repertoire_moves`. Course metadata layers on top.
3. Stockfish/UCI is the only evaluation truth. No LLM calls. Coach text = short templates.
4. FSRS is the single scheduler. No SM-2 scheduling logic.
5. Never open `forge.db` for writing in tests; use `SqliteStore::new_in_memory()` or temp files.
6. No `.unwrap()` in non-test code (`clippy::unwrap_used`), `cargo clippy --all-targets -- -D warnings` clean.
   `.expect()` is only acceptable in `main()` startup and tests.

## File ownership (strictly disjoint)

| Worker | Owns (may edit/create) |
|---|---|
| A — Core & FSRS puzzles | `db_manager/src/lib.rs`, `forge_core/src/{lib,service,fsrs,tree}.rs`, new `forge_core/src/{puzzle_sched,explorer}.rs` |
| B — Engine & live MultiPV | `engine_controller/src/lib.rs`, `engine_controller/Cargo.toml`, `app/src/mock_stockfish.rs`, new `app/src/analysis_worker.rs` |
| C — Board assets & modular Slint | `app/ui/**` (all `.slint` + `app/ui/pieces/*.svg`), `app/build.rs`, `app/src/board_ui.rs`, new `app/src/sound.rs` |
| E — main.rs split + WAL routing | `app/src/main.rs`, new `app/src/{state,util,course_ctrl,review_ctrl,repertoire_ctrl,play_ctrl,puzzle_ctrl,builder_ctrl,sync_ctrl}.rs` |
| D — CLI & MCP parity (after A) | `forge_cli/src/{cli,mcp}.rs` |
| Lead | `Cargo.toml`s, `forge_core::service::find_stockfish_path` hookup, final wiring of new features into controllers, README/AGENTS |

A worker that needs a change in a file it does not own must report it, not make it.

## Frozen cross-crate contracts

### A — `forge_core` / `db_manager`

```rust
// forge_core::fsrs
pub const PUZZLE_HESITATION_SECS: u64 = 30;
pub fn puzzle_rating(solved: bool, elapsed_secs: Option<u64>) -> Rating; // !solved→Again, >30s→Hard, else Good
#[derive(Debug, Clone, PartialEq)]
pub struct CardState { pub stability: f64, pub difficulty: f64, pub reps: u32, pub lapses: u32,
                       pub last_review: String /*YYYY-MM-DD*/, pub due_date: String /*YYYY-MM-DD*/ }
/// Replay chronological (date "YYYY-MM-DD" or RFC3339 prefix, rating) reviews into an FSRS card.
pub fn replay_reviews(reviews: &[(String, Rating)]) -> Option<CardState>;

// db_manager::SqliteStore
pub fn get_review_events_by_type(&self, target_type: &str) -> Result<Vec<ReviewEventRecord>, String>; // ASC by created_at, rowid
pub fn get_all_puzzles(&self) -> Result<Vec<PuzzleRecord>, String>;
pub fn get_puzzle(&self, id: &str) -> Result<Option<PuzzleRecord>, String>;
pub fn get_opening_tree_children_for_fen(&self, fen: &str) -> Result<Vec<OpeningNode>, String>; // normalized-FEN match; start pos → roots
pub fn opening_tree_count(&self) -> Result<i64, String>;

// forge_core::service (all Serialize + Deserialize + Debug + Clone)
pub struct ScheduledPuzzle { pub puzzle: PuzzleView, pub reason: String /* "due" | "weakness" | "new" */,
                             pub due_date: Option<String>, pub stability: Option<f64>, pub reps: u32 }
pub struct PuzzleSchedulingStats { pub total_puzzles: u32, pub attempted: u32, pub due_today: u32,
    pub new_available: u32, pub learning: u32, pub mature: u32 /* stability >= 21d */, pub lapsed: u32,
    pub next_due_date: Option<String>, pub puzzle_rating: i32, pub top_motif: Option<String> }
pub struct PuzzleAttemptResult { pub puzzle_id: String, pub rating: String /* again|hard|good */,
    pub new_puzzle_rating: i32, pub next_due_date: String, pub stability: f64, pub reps: u32 }
pub struct ExplorerMove { pub uci: String, pub san: String, pub master_games: i64, pub white_wins: i64,
    pub draws: i64, pub black_wins: i64, pub white_pct: f32, pub draw_pct: f32, pub black_pct: f32,
    pub in_repertoire: bool, pub repertoire_move_id: Option<i64>, pub opening_name: Option<String>, pub eco: Option<String> }
pub struct ExplorerReport { pub fen: String /* normalized */, pub side: String, pub opening_name: Option<String>,
    pub tree_available: bool, pub moves: Vec<ExplorerMove> /* tree moves by games desc, then repertoire-only */ }
pub struct AdoptMoveResult { pub move_id: i64, pub san: String, pub child_fen: String,
    pub new_edges: u32, pub course_line_id: Option<String> }

impl ForgeService {
    pub fn next_scheduled_puzzle(&self, max_difficulty: Option<i32>, exclude_ids: &[String]) -> Result<ScheduledPuzzle, String>;
    pub fn puzzle_stats(&self) -> Result<PuzzleSchedulingStats, String>;
    pub fn record_puzzle_attempt(&mut self, puzzle_id: &str, solved: bool, elapsed_secs: Option<u64>) -> Result<PuzzleAttemptResult, String>;
    pub fn explore_position(&self, fen: &str, side: &str) -> Result<ExplorerReport, String>;
    /// `path_uci` = moves from the standard start position to the explored position; `uci` is the adopted move.
    /// Inserts path + move into the graph for `side`; with `chapter_id` also records a named course line.
    pub fn adopt_explorer_move(&mut self, path_uci: &[String], uci: &str, side: &str, chapter_id: Option<&str>) -> Result<AdoptMoveResult, String>;
}
```

Puzzle selection policy (deterministic, no `ORDER BY RANDOM()`): (1) due puzzles
(`due_date <= today`) — weakness-motif matches first, then oldest due, then lowest stability;
(2) never-attempted puzzles matching the top weakness motif within the difficulty cap, closest to
the puzzle rating; (3) any never-attempted puzzle within the cap, closest to rating; (4) else the
earliest not-yet-due puzzle (reason `"due"` with its future date) — error only if no puzzles at all.
`check_puzzle` must record its attempt via `record_puzzle_attempt` semantics.
Legacy cleanup: remove SM-2-only paths that nothing calls after the FSRS migration, but keep
`migrate_legacy_lines`/`opening_lines` read + retire paths so old `forge.db` files still migrate.

### B — `engine_controller` + `app/src/analysis_worker.rs`

```rust
// engine_controller
#[derive(Debug, Clone, PartialEq, Eq)] // engine_controller has no serde dependency
pub struct EngineInfo { pub path: String, pub name: String /* "id name" or file stem */, pub is_mock: bool }
pub fn stockfish_candidate_paths() -> Vec<std::path::PathBuf>; // env STOCKFISH_PATH, PATH, Scoop, WinGet, Chocolatey,
     // Program Files, %LOCALAPPDATA%\Programs, Homebrew, /usr/local/bin, /usr/games, /usr/bin, /snap/bin
pub fn discover_stockfish() -> Option<std::path::PathBuf>; // first existing real (non-mock) candidate
pub fn probe_engine(path: &str) -> Result<EngineInfo, String>; // uci handshake, bounded wait, quits engine
impl StockfishEngine { pub fn engine_name(&self) -> &str; }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveInfo { pub depth: u32, pub variations: Vec<Variation> /* one complete depth, sorted by multipv */ }
impl StockfishEngine {
    /// `go infinite` (or `go depth max_depth`); calls `on_update` once per completed depth; returns
    /// promptly (<~150 ms) after `stop` becomes true by sending `stop` and draining to `bestmove`.
    pub fn analyze_streaming(&mut self, fen: &str, multipv: u32, max_depth: Option<u32>,
        stop: &std::sync::atomic::AtomicBool, on_update: &mut dyn FnMut(&LiveInfo)) -> Result<Option<LiveInfo>, String>;
}

// app/src/analysis_worker.rs (no Slint types)
#[derive(Debug, Clone, PartialEq)]
pub struct LiveLine { pub rank: u32, pub score_text: String /* "+0.35" "-1.20" "#3" "#-2", White POV */,
    pub cp_white: Option<i32>, pub mate_white: Option<i32>, pub san_line: String /* numbered SAN, <= 10 plies */,
    pub first_uci: String }
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSnapshot { pub fen: String, pub depth: u32, pub lines: Vec<LiveLine>, pub engine_name: String }
pub struct AnalysisWorker { /* thread + channel */ }
impl AnalysisWorker {
    pub fn spawn(engine_path: String, multipv: u32,
                 on_update: impl Fn(LiveSnapshot) + Send + 'static,
                 on_error: impl Fn(String) + Send + 'static) -> Self;
    pub fn set_position(&self, fen: &str); // latest-wins; cancels current search
    pub fn pause(&self);                   // stop searching, keep engine alive
}
impl Drop for AnalysisWorker { /* stop search, quit engine, join thread */ }
```

### C — Slint UI (Rust-facing API)

Every existing exported struct and every `AppWindow` property/callback keeps its exact name and
type (the unchanged `main.rs` must compile). `AppWindow` is split into page components in
`app/ui/` (`theme.slint`, `widgets.slint`, `board.slint`, `review_page.slint`, `repertoire_page.slint`,
`builder_page.slint`, `play_page.slint`, `puzzle_page.slint`, `import_page.slint`, ...). Pages bind to
`AppWindow` properties with `<=>`, so Rust keeps calling `app.set_x()`. No `.slint` file > ~800 lines.
New API added to `AppWindow`:

```slint
export struct LiveLineEntry { rank: int, score: string, line: string, first-uci: string, white-better: bool }
export struct ExplorerMoveEntry { uci: string, san: string, games: int, games-text: string,
    white-pct: float, draw-pct: float, black-pct: float, in-repertoire: bool, opening: string }
// engine status
in property <string> engine-status-text;  in property <string> engine-path;  in property <bool> engine-is-mock;
callback engine-rescan();
// live analysis (shared panel, shown in Game Review and Builder)
in property <[LiveLineEntry]> live-lines;  in property <string> live-status;
in-out property <bool> review-explore-enabled;  callback review-explore-toggled(bool);
in-out property <bool> builder-explore-enabled; callback builder-explore-toggled(bool);
callback live-line-clicked(string);            // first-uci of the clicked line
in property <bool> review-in-sideline;  in property <string> review-sideline-text;  callback review-sideline-reset();
// opening tree explorer (Builder)
in property <[ExplorerMoveEntry]> explorer-moves;  in property <string> explorer-status;  in property <string> explorer-opening-name;
callback explorer-play-move(string);  callback explorer-adopt-move(string);
// puzzle FSRS
in property <string> puzzle-fsrs-status;  in property <string> puzzle-pick-reason;
// board feedback
in property <int> review-last-move-from: -1; ... (per board: drill-, review-, puzzle-, builder-, play-last-move-from/to)
```

Board: bundled original SVG pieces (`app/ui/pieces/{w,b}{K,Q,R,B,N,P}.svg`, `@image-url`, embedded
at build time), click-or-drag (drag = `square-clicked(from)` then `square-clicked(to)`, so Rust is
unchanged), last-move + selection + legal-target highlights, smooth piece motion. `app/src/sound.rs`:
`pub enum MoveSound { Move, Capture, Check, Illegal }` + `pub fn play(sound: MoveSound)` — procedurally
generated in-memory WAV, Windows `PlaySoundW(SND_MEMORY|SND_ASYNC)`, silent no-op elsewhere.

### E — `main.rs` split + WAL routing

Pure behavior-preserving refactor. `main.rs` < ~400 lines (startup + module wiring). Controllers expose
`pub fn wire(app: &AppWindow, ctx: &AppCtx)` where `AppCtx` (in `state.rs`) holds
`Arc<Mutex<AppState>>`, `db_path: Arc<str>`, and the shared `refresh_data` / `refresh_courses_catalog`
closures. All background threads (Lichess/Chess.com/study sync, explorer adoption, PGN line import,
opening-tree build, puzzle fetch, game analysis) open their own short-lived
`SqliteStore::new(&db_path)` / `ForgeService::open_existing(&db_path, ..)` connection and never hold
the `AppState` mutex while doing I/O or DB writes. Duplicate helpers that exist in
`forge_core::service` (`fnv1a_64`, `uuid_now`, `uci_to_san*`, `side_to_move_label`,
`find_stockfish_path`, `engine_notice`) are replaced by the `forge_core` versions. Existing tests move with
their code. No file > ~800 lines.

### D — CLI & MCP (after A)

`forge puzzles status` / `forge puzzles next` (scheduled) / `forge puzzles check` (records FSRS attempt),
`forge explore <fen> --side`, `forge engine` (discovery/probe). MCP: `forge_puzzle_stats`,
`forge_next_puzzle` (scheduled), `forge_explore_position`, `forge_adopt_explorer_move`, `forge_engine_info`.
JSON output only on stdout; MCP stdout carries only JSON-RPC 2.0 frames.
