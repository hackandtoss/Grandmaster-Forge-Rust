pub mod analysis_runs;
pub mod game_reviews;
pub mod own_puzzles;
pub mod player_stats;
pub mod position_motifs;
pub mod practice_stats;
pub use analysis_runs::{AnalysisDepthCount, AnalysisRun};
pub use game_reviews::{GameReview, ReviewStatus, ReviewedMistake, TakeawayRow};
pub use own_puzzles::{OwnPuzzleOrigin, SOURCE_OWN};
pub use player_stats::{PlatformRating, ReviewedMove, ThemeStat};
pub use practice_stats::{EndgameAttempt, EndgameProgress, PuzzleSolve, PuzzleSolveStats};
pub mod drill_timing;
pub mod drills;
mod fen_keys;
pub mod insights;
mod puzzle_sources;
pub use drills::{DrillBest, DrillRun};
pub mod curation;
mod line_extras;

pub const SQLITE_SCHEMA: &[&str] = &[
    r#"
PRAGMA foreign_keys = ON;
"#,
    r#"
CREATE TABLE IF NOT EXISTS opening_tree (
    id TEXT PRIMARY KEY,
    parent_id TEXT,
    move_uci TEXT NOT NULL,
    move_san TEXT NOT NULL,
    fen TEXT NOT NULL,
    eco TEXT,
    opening_name TEXT,
    master_games INTEGER DEFAULT 0,
    white_wins INTEGER DEFAULT 0,
    draws INTEGER DEFAULT 0,
    black_wins INTEGER DEFAULT 0,
    FOREIGN KEY(parent_id) REFERENCES opening_tree(id)
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS games (
    id TEXT PRIMARY KEY,
    source TEXT NOT NULL,
    white TEXT NOT NULL,
    black TEXT NOT NULL,
    result TEXT,
    eco TEXT,
    pgn TEXT NOT NULL,
    played_at TEXT
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS positions (
    id TEXT PRIMARY KEY,
    game_id TEXT NOT NULL,
    ply INTEGER NOT NULL,
    fen TEXT NOT NULL,
    played_move TEXT NOT NULL,
    centipawn_loss INTEGER,
    mistake_class TEXT,
    best_move TEXT,
    tactical_theme TEXT,
    tactical_note TEXT,
    eval_cp INTEGER,
    analysis_run_id TEXT,
    FOREIGN KEY(game_id) REFERENCES games(id)
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS opening_lines (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    opening_name TEXT NOT NULL,
    start_fen TEXT NOT NULL,
    line_uci TEXT NOT NULL,
    source TEXT NOT NULL,
    confidence REAL DEFAULT 0.0
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS puzzles (
    id TEXT PRIMARY KEY,
    fen TEXT NOT NULL,
    solution_uci TEXT NOT NULL,
    theme TEXT NOT NULL,
    difficulty INTEGER NOT NULL
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS training_events (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    outcome TEXT NOT NULL,
    score_delta REAL NOT NULL,
    created_at TEXT NOT NULL
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS repertoire_nodes (
    id INTEGER PRIMARY KEY,
    fen TEXT NOT NULL,
    side TEXT NOT NULL CHECK (side IN ('White','Black')),
    UNIQUE (fen, side)
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS repertoire_moves (
    id INTEGER PRIMARY KEY,
    parent_id INTEGER NOT NULL REFERENCES repertoire_nodes(id),
    child_id INTEGER NOT NULL REFERENCES repertoire_nodes(id),
    uci TEXT NOT NULL,
    san TEXT NOT NULL,
    is_my_move INTEGER NOT NULL,
    source TEXT NOT NULL,
    comment TEXT,
    srs_interval REAL DEFAULT 1.0,
    srs_ease REAL DEFAULT 2.5,
    srs_reps INTEGER DEFAULT 0,
    srs_due_date TEXT DEFAULT '',
    fsrs_stability REAL,
    fsrs_difficulty REAL,
    fsrs_last_review TEXT,
    UNIQUE (parent_id, uci)
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS courses (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    side TEXT NOT NULL CHECK (side IN ('White','Black','Mixed')),
    source TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '',
    thumbnail_fen TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS course_chapters (
    id TEXT PRIMARY KEY,
    course_id TEXT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    sort_order INTEGER NOT NULL DEFAULT 0
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS course_lines (
    id TEXT PRIMARY KEY,
    chapter_id TEXT NOT NULL REFERENCES course_chapters(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    root_node_id INTEGER NOT NULL REFERENCES repertoire_nodes(id),
    sort_order INTEGER NOT NULL DEFAULT 0,
    pgn TEXT
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS course_line_moves (
    line_id TEXT NOT NULL REFERENCES course_lines(id) ON DELETE CASCADE,
    move_id INTEGER NOT NULL REFERENCES repertoire_moves(id),
    ply_index INTEGER NOT NULL CHECK (ply_index >= 0),
    is_required INTEGER NOT NULL DEFAULT 1 CHECK (is_required IN (0, 1)),
    PRIMARY KEY (line_id, ply_index)
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS game_sync (
    source TEXT NOT NULL,
    external_id TEXT NOT NULL,
    synced_at TEXT NOT NULL,
    PRIMARY KEY (source, external_id)
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS review_events (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    rating INTEGER NOT NULL,
    source TEXT NOT NULL,
    course_id TEXT,
    line_id TEXT,
    move_id INTEGER,
    created_at TEXT NOT NULL
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS line_progress (
    line_id TEXT PRIMARY KEY REFERENCES course_lines(id) ON DELETE CASCADE,
    lesson_done_at TEXT,
    practice_done_at TEXT,
    lesson_runs INTEGER NOT NULL DEFAULT 0,
    practice_runs INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    review_due_at TEXT,
    review_interval_days INTEGER NOT NULL DEFAULT 0,
    review_passes INTEGER NOT NULL DEFAULT 0,
    mistakes_total INTEGER NOT NULL DEFAULT 0,
    last_mistakes INTEGER NOT NULL DEFAULT 0
);
"#,
    r#"
CREATE TABLE IF NOT EXISTS drill_records (
    course_id TEXT PRIMARY KEY REFERENCES courses(id) ON DELETE CASCADE,
    best_streak INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);
"#,
    "CREATE INDEX IF NOT EXISTS idx_course_chapters_course ON course_chapters(course_id, sort_order, title COLLATE NOCASE, id);",
    "CREATE INDEX IF NOT EXISTS idx_course_lines_chapter ON course_lines(chapter_id, sort_order, title COLLATE NOCASE, id);",
    "CREATE INDEX IF NOT EXISTS idx_course_line_moves_move ON course_line_moves(move_id);",
    "CREATE INDEX IF NOT EXISTS idx_review_events_target ON review_events(target_type, target_id, created_at DESC);",
    "CREATE INDEX IF NOT EXISTS idx_repertoire_moves_due ON repertoire_moves(is_my_move, srs_due_date);",
    "CREATE INDEX IF NOT EXISTS idx_repertoire_moves_child ON repertoire_moves(child_id);",
    "CREATE INDEX IF NOT EXISTS idx_repertoire_moves_source_due ON repertoire_moves(source, is_my_move, srs_due_date);",
    "CREATE INDEX IF NOT EXISTS idx_positions_game_ply ON positions(game_id, ply);",
    "CREATE INDEX IF NOT EXISTS idx_positions_mistake ON positions(mistake_class);",
    "CREATE INDEX IF NOT EXISTS idx_positions_unreviewed ON positions(game_id) WHERE centipawn_loss IS NULL;",
    "CREATE INDEX IF NOT EXISTS idx_opening_tree_parent ON opening_tree(parent_id, master_games DESC);",
    "CREATE INDEX IF NOT EXISTS idx_training_events_user_kind ON training_events(user_id, kind, created_at DESC);",
    "CREATE INDEX IF NOT EXISTS idx_puzzles_difficulty ON puzzles(difficulty);",
    "CREATE INDEX IF NOT EXISTS idx_review_events_type ON review_events(target_type, created_at);",
    "CREATE INDEX IF NOT EXISTS idx_opening_tree_fen ON opening_tree(fen);",
];

/// Per-line learning progress (Learn -> Practice), independent of the shared
/// move-level FSRS data. A row exists once the line has been opened in Learn or Practice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LineProgress {
    pub line_id: String,
    /// Set the first time a lesson run finishes with every move played correctly.
    pub lesson_done_at: Option<String>,
    /// Set the first time a practice run finishes with no mistakes and no hints.
    pub practice_done_at: Option<String>,
    pub lesson_runs: u32,
    pub practice_runs: u32,
    pub updated_at: String,
    /// Next spaced review of a practiced line (`YYYY-MM-DD`); None until first practiced.
    pub review_due_at: Option<String>,
    /// Current review interval in days (0 = not scheduled).
    pub review_interval_days: u32,
    /// Clean reviews passed on schedule.
    pub review_passes: u32,
    /// Mistakes summed over every finished Practice and Drill run.
    pub mistakes_total: u32,
    /// Mistakes in the most recent finished Practice or Drill run.
    pub last_mistakes: u32,
}

impl LineProgress {
    pub fn lesson_done(&self) -> bool {
        self.lesson_done_at.is_some()
    }
    pub fn practice_done(&self) -> bool {
        self.practice_done_at.is_some()
    }
    /// UI status: "New" | "Lesson done" | "Practiced".
    pub fn status_label(&self) -> &'static str {
        line_status_label(Some(self))
    }
    /// Days until the next review (<= 0 = due now); None if no review is scheduled.
    pub fn review_due_in_days(&self, today: &str) -> Option<i64> {
        let due = self.review_due_at.as_deref()?;
        Some(day_number(due)? - day_number(today)?)
    }
    pub fn review_due(&self, today: &str) -> bool {
        self.review_due_in_days(today).is_some_and(|d| d <= 0)
    }
}

/// Review ladder in days for a practiced line: each on-time clean review moves one step up.
pub const REVIEW_LADDER_DAYS: [u32; 7] = [1, 3, 7, 14, 30, 60, 120];

/// Next interval after a clean review at `current` days (0 = first schedule -> 1 day).
pub fn next_review_interval(current: u32) -> u32 {
    REVIEW_LADDER_DAYS
        .iter()
        .copied()
        .find(|&d| d > current)
        .unwrap_or(*REVIEW_LADDER_DAYS.last().unwrap())
}

/// Days since 1970-01-01 for a `YYYY-MM-DD` (or longer ISO) string.
pub fn day_number(date: &str) -> Option<i64> {
    let d = date.get(..10)?;
    let mut it = d.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let day: i64 = it.next()?.parse().ok()?;
    // Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

/// `YYYY-MM-DD` for days since 1970-01-01 (inverse of [`day_number`]).
pub fn civil_from_days(z: i64) -> String {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// UI status including spaced review: "New" | "Lesson done" | "Practiced" | "Review due".
pub fn line_status_label_on(p: Option<&LineProgress>, today: &str) -> &'static str {
    match p {
        Some(p) if p.practice_done() && p.review_due(today) => "Review due",
        _ => line_status_label(p),
    }
}

/// Short review text for a line row: "Review due", "Review tomorrow", "Review in 6 days", or "".
pub fn line_review_text(p: Option<&LineProgress>, today: &str) -> String {
    match p.and_then(|p| p.review_due_in_days(today)) {
        Some(d) if d <= 0 => "Review due".to_string(),
        Some(1) => "Review tomorrow".to_string(),
        Some(d) => format!("Review in {d} days"),
        None => String::new(),
    }
}

/// `training_events.kind` for one finished Learn/Practice/Drill run of a course line.
/// `target_id` is the line id; `outcome` comes from [`line_run_outcome`].
pub const LINE_RUN_EVENT: &str = "line_run";

/// Outcome text for a [`LINE_RUN_EVENT`]. `mode` = learn | practice | drill;
/// `review` = a practice run of a line whose review was due.
pub fn line_run_outcome(mode: &str, clean: bool, review: bool) -> &'static str {
    match (mode, clean, review) {
        ("learn", true, _) => "Lesson complete",
        ("learn", false, _) => "Lesson retry",
        ("practice", true, true) => "Review passed",
        ("practice", false, true) => "Review missed",
        ("practice", true, false) => "Practiced",
        ("practice", false, false) => "Practice retry",
        (_, true, _) => "Drill clean",
        _ => "Drill missed",
    }
}

/// The most recently active course line (by `line_progress.updated_at`), for "Continue".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActiveLineRef {
    pub course_id: String,
    pub course_title: String,
    pub line_id: String,
    pub line_title: String,
    pub progress: LineProgress,
}

/// One row of the Recent Training Log. For `kind == LINE_RUN_EVENT` the line and course
/// titles are resolved (None if the line was deleted); for `kind == "puzzle"`,
/// `line_title` carries the puzzle's comma-joined theme keys.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrainingLogRow {
    pub kind: String,
    pub target_id: String,
    pub outcome: String,
    pub score_delta: f32,
    pub created_at: String,
    pub line_title: Option<String>,
    pub course_title: Option<String>,
}

/// UI status for a line given its progress row (None = never opened): "New" | "Lesson done" | "Practiced".
pub fn line_status_label(p: Option<&LineProgress>) -> &'static str {
    match p {
        Some(p) if p.practice_done() => "Practiced",
        Some(p) if p.lesson_done() => "Lesson done",
        _ => "New",
    }
}

/// Which learning mode finished a run of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineRunKind {
    Lesson,
    Practice,
}

/// Course-level counts derived from `line_progress`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CourseLearningSummary {
    pub line_total: u32,
    pub lessons_done: u32,
    pub practiced: u32,
    /// Lines with any progress row (opened in Learn/Practice). > 0 means "started".
    pub touched: u32,
    /// MAX(updated_at) over the course's progress rows.
    pub last_activity: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpeningLineRecord {
    pub id: String,
    pub user_id: String,
    pub opening_name: String,
    pub start_fen: String,
    pub line_uci: Vec<String>,
    pub source: String,
    pub confidence: f32,
    pub srs_interval: f32,
    pub srs_ease: f32,
    pub srs_reps: u32,
    pub srs_due_date: String,
    pub side: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionRecord {
    pub id: String,
    pub game_id: String,
    pub ply: u32,
    pub fen: String,
    pub played_move: String,
    pub centipawn_loss: Option<i32>,
    pub mistake_class: Option<String>,
    pub best_move: Option<String>,
    pub tactical_theme: Option<String>,
    pub tactical_note: Option<String>,
    pub eval_cp: Option<i32>,
    pub analysis_run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrainingEventRecord {
    pub id: String,
    pub user_id: String,
    pub kind: String,
    pub target_id: String,
    pub outcome: String,
    pub score_delta: f32,
    pub created_at: String,
}

/// `(ply, fen_before, eval_cp_after_white_pov, centipawn_loss)`.
pub type GameEvalRow = (u32, String, Option<i32>, Option<i32>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRecord {
    pub id: String,
    pub source: String,
    pub white: String,
    pub black: String,
    pub result: Option<String>,
    pub eco: Option<String>,
    pub pgn: String,
    pub played_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PuzzleRecord {
    pub id: String,
    pub fen: String,
    pub solution_uci: String,
    pub theme: String,
    pub difficulty: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub move_uci: String,
    pub move_san: String,
    pub fen: String,
    pub eco: Option<String>,
    pub opening_name: Option<String>,
    pub master_games: i64,
    pub white_wins: i64,
    pub draws: i64,
    pub black_wins: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RepertoireMoveRecord {
    pub id: i64,
    pub parent_id: i64,
    pub child_id: i64,
    pub uci: String,
    pub san: String,
    pub is_my_move: bool,
    pub source: String,
    pub comment: Option<String>,
    pub srs_interval: f32,
    pub srs_ease: f32,
    pub srs_reps: u32,
    pub srs_due_date: String,
    pub fsrs_stability: Option<f64>,
    pub fsrs_difficulty: Option<f64>,
    pub fsrs_last_review: Option<String>,
    pub parent_fen: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseRecord {
    pub id: String,
    pub title: String,
    pub description: String,
    pub side: String,
    pub source: String,
    pub tags: String,
    pub thumbnail_fen: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseChapterRecord {
    pub id: String,
    pub course_id: String,
    pub title: String,
    pub description: String,
    pub sort_order: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseLineRecord {
    pub id: String,
    pub chapter_id: String,
    pub title: String,
    pub description: String,
    pub root_node_id: i64,
    pub sort_order: i32,
    pub pgn: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CourseProgress {
    pub total_lines: u32,
    pub discovered_lines: u32,
    pub learned_lines: u32,
    pub mastered_lines: u32,
    pub due_lines: u32,
    pub weak_lines: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseDetailRow {
    pub id: String,
    pub title: String,
    pub status: String,
    pub move_count: usize,
    pub is_chapter: bool,
}

/// One move of a course line: SAN plus the FEN of the position after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseLineMoveRow {
    pub san: String,
    pub child_fen: String,
}

/// A course line with its ordered moves (see `SqliteStore::course_line_moves_for_course`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseLineMoves {
    pub line_id: String,
    pub title: String,
    pub root_fen: String,
    pub moves: Vec<CourseLineMoveRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseTargetRow {
    pub course_id: String,
    pub course_title: String,
    pub course_side: String,
    pub chapter_id: String,
    pub chapter_title: String,
}

/// Minimum FSRS stability (in days) required to consider an FSRS-graded move mastered.
pub const MASTERY_STABILITY_DAYS: f64 = 14.0;

/// SM-2 ease (~1.3 hard .. 3.0 easy) -> FSRS difficulty (10 hard .. 1 easy), monotone, clamped.
pub fn ease_to_difficulty(ease: f32) -> f64 {
    (10.0 - (ease as f64 - 1.3) * (9.0 / 1.7)).clamp(1.0, 10.0)
}

/// One normalized learning event: any reviewable target (repertoire move,
/// puzzle, tactic, endgame, bot deviation) graded from any source, with
/// optional course/line/move context. Shared input shape for future FSRS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewEventRecord {
    pub id: String,
    pub user_id: String,
    pub target_type: String,
    pub target_id: String,
    pub rating: i32,
    pub source: String,
    pub course_id: Option<String>,
    pub line_id: Option<String>,
    pub move_id: Option<i64>,
    pub created_at: String,
}

pub trait TrainingStore {
    fn bootstrap(&mut self) -> Result<(), String>;
    fn insert_opening_line(&mut self, line: &OpeningLineRecord) -> Result<(), String>;
    fn insert_position(&mut self, position: &PositionRecord) -> Result<(), String>;
    fn insert_training_event(&mut self, event: &TrainingEventRecord) -> Result<(), String>;
}

mod progress;
pub use progress::*;

pub struct SqliteStore {
    pub conn: rusqlite::Connection,
}

/// Selects lines that add uncovered relevant moves first, then fills any spare slots.
/// Lines without relevant moves keep their ranked place.
fn select_lines_with_unique_moves(
    candidates: Vec<(String, Vec<i64>)>,
    limit: usize,
) -> Vec<String> {
    use std::collections::HashSet;

    if limit == 0 {
        return Vec::new();
    }

    let mut covered_moves = HashSet::new();
    let mut selected = Vec::new();
    let mut skipped = Vec::new();
    let mut seen_lines = HashSet::new();

    for (line_id, move_ids) in candidates {
        if !seen_lines.insert(line_id.clone()) {
            continue;
        }
        if selected.len() == limit {
            break;
        }
        // A line with no relevant move ids (say, a whole-line review that is due while
        // each of its moves is scheduled later) has nothing to dedupe on: keep its place.
        if move_ids.is_empty()
            || move_ids
                .iter()
                .any(|move_id| !covered_moves.contains(move_id))
        {
            covered_moves.extend(move_ids);
            selected.push(line_id);
        } else {
            skipped.push(line_id);
        }
    }

    selected.extend(skipped.into_iter().take(limit - selected.len()));
    selected
}

impl SqliteStore {
    pub fn new(path: &str) -> Result<Self, String> {
        let conn = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }

    pub fn new_in_memory() -> Result<Self, String> {
        let conn = rusqlite::Connection::open_in_memory().map_err(|e| e.to_string())?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }

    /// Execute `f` inside a named SQLite savepoint so multi-step mutations commit
    /// or roll back atomically (safe to nest with inner savepoints).
    pub fn run_in_savepoint<T, F>(&mut self, f: F) -> Result<T, String>
    where
        F: FnOnce(&mut Self) -> Result<T, String>,
    {
        static SP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sp = format!(
            "sp_{}",
            SP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        self.conn
            .execute_batch(&format!("SAVEPOINT {sp};"))
            .map_err(|e| e.to_string())?;
        match f(self) {
            Ok(val) => {
                self.conn
                    .execute_batch(&format!("RELEASE SAVEPOINT {sp};"))
                    .map_err(|e| e.to_string())?;
                Ok(val)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(&format!(
                    "ROLLBACK TO SAVEPOINT {sp}; RELEASE SAVEPOINT {sp};"
                ));
                Err(err)
            }
        }
    }

    pub fn insert_game(&mut self, game: &GameRecord) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO games (id, source, white, black, result, eco, pgn, played_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO NOTHING",
                rusqlite::params![
                    game.id,
                    game.source,
                    game.white,
                    game.black,
                    game.result,
                    game.eco,
                    game.pgn,
                    game.played_at
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_games(&self) -> Result<Vec<GameRecord>, String> {
        let mut stmt = self.conn.prepare("SELECT id, source, white, black, result, eco, pgn, played_at FROM games ORDER BY played_at DESC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(GameRecord {
                    id: row.get(0)?,
                    source: row.get(1)?,
                    white: row.get(2)?,
                    black: row.get(3)?,
                    result: row.get(4)?,
                    eco: row.get(5)?,
                    pgn: row.get(6)?,
                    played_at: row.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut games = Vec::new();
        for r in rows {
            games.push(r.map_err(|e| e.to_string())?);
        }
        Ok(games)
    }

    pub fn get_game_by_id(&self, game_id: &str) -> Result<Option<GameRecord>, String> {
        match self.conn.query_row(
            "SELECT id, source, white, black, result, eco, pgn, played_at FROM games WHERE id = ?1",
            [game_id],
            |row| {
                Ok(GameRecord {
                    id: row.get(0)?,
                    source: row.get(1)?,
                    white: row.get(2)?,
                    black: row.get(3)?,
                    result: row.get(4)?,
                    eco: row.get(5)?,
                    pgn: row.get(6)?,
                    played_at: row.get(7)?,
                })
            },
        ) {
            Ok(g) => Ok(Some(g)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn get_latest_game(&self) -> Result<Option<GameRecord>, String> {
        match self.conn.query_row(
            "SELECT id, source, white, black, result, eco, pgn, played_at
             FROM games ORDER BY played_at DESC, rowid DESC LIMIT 1",
            [],
            |row| {
                Ok(GameRecord {
                    id: row.get(0)?,
                    source: row.get(1)?,
                    white: row.get(2)?,
                    black: row.get(3)?,
                    result: row.get(4)?,
                    eco: row.get(5)?,
                    pgn: row.get(6)?,
                    played_at: row.get(7)?,
                })
            },
        ) {
            Ok(g) => Ok(Some(g)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn get_positions_for_game(&self, game_id: &str) -> Result<Vec<PositionRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, game_id, ply, fen, played_move, centipawn_loss, mistake_class,
                        best_move, tactical_theme, tactical_note, eval_cp, analysis_run_id
                 FROM positions WHERE game_id = ?1 ORDER BY ply ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([game_id], |row| {
                Ok(PositionRecord {
                    id: row.get(0)?,
                    game_id: row.get(1)?,
                    ply: row.get(2)?,
                    fen: row.get(3)?,
                    played_move: row.get(4)?,
                    centipawn_loss: row.get(5)?,
                    mistake_class: row.get(6)?,
                    best_move: row.get(7)?,
                    tactical_theme: row.get(8)?,
                    tactical_note: row.get(9)?,
                    eval_cp: row.get(10)?,
                    analysis_run_id: row.get(11)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut positions = Vec::new();
        for r in rows {
            positions.push(r.map_err(|e| e.to_string())?);
        }
        Ok(positions)
    }

    pub fn get_opening_lines(&self, user_id: &str) -> Result<Vec<OpeningLineRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, user_id, opening_name, start_fen, line_uci, source, confidence,
                    COALESCE(srs_interval, 1.0), COALESCE(srs_ease, 2.5),
                    COALESCE(srs_reps, 0), COALESCE(srs_due_date, ''),
                    COALESCE(side, 'White')
             FROM opening_lines WHERE user_id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([user_id], |row| {
                let line_uci_str: String = row.get(4)?;
                Ok(OpeningLineRecord {
                    id: row.get(0)?,
                    user_id: row.get(1)?,
                    opening_name: row.get(2)?,
                    start_fen: row.get(3)?,
                    line_uci: parse_line_uci(&line_uci_str),
                    source: row.get(5)?,
                    confidence: row.get(6)?,
                    srs_interval: row.get::<_, f64>(7).unwrap_or(1.0) as f32,
                    srs_ease: row.get::<_, f64>(8).unwrap_or(2.5) as f32,
                    srs_reps: row.get::<_, u32>(9).unwrap_or(0),
                    srs_due_date: row.get::<_, String>(10).unwrap_or_default(),
                    side: row
                        .get::<_, String>(11)
                        .unwrap_or_else(|_| "White".to_string()),
                })
            })
            .map_err(|e| e.to_string())?;
        let mut lines = Vec::new();
        for r in rows {
            lines.push(r.map_err(|e| e.to_string())?);
        }
        Ok(lines)
    }

    pub fn update_game_accuracy(
        &mut self,
        game_id: &str,
        overall: Option<f32>,
        opening: Option<f32>,
        middlegame: Option<f32>,
        endgame: Option<f32>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE games SET accuracy_overall = ?1, accuracy_opening = ?2,
                 accuracy_middlegame = ?3, accuracy_endgame = ?4 WHERE id = ?5",
                rusqlite::params![overall, opening, middlegame, endgame, game_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// `(ply, fen_before, eval_cp_after_white_pov, centipawn_loss)` for every stored
    /// position of a game, in ply order.
    pub fn game_eval_rows(&self, game_id: &str) -> Result<Vec<GameEvalRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ply, fen, eval_cp, centipawn_loss FROM positions
                 WHERE game_id = ?1 ORDER BY ply",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([game_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }

    /// Returns a map of `game_id -> accuracy_overall` for every game that has
    /// at least one analyzed position (classified move or centipawn loss).
    pub fn get_reviewed_games_map(
        &self,
    ) -> Result<std::collections::HashMap<String, Option<f32>>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT g.id, g.accuracy_overall
                 FROM games g
                 WHERE EXISTS (
                     SELECT 1 FROM positions p
                     WHERE p.game_id = g.id
                       AND (p.mistake_class IS NOT NULL OR p.centipawn_loss IS NOT NULL)
                 )",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let acc: Option<f64> = row.get(1)?;
                Ok((id, acc.map(|v| v as f32)))
            })
            .map_err(|e| e.to_string())?;
        let mut map = std::collections::HashMap::new();
        for row in rows {
            let (id, acc) = row.map_err(|e| e.to_string())?;
            map.insert(id, acc);
        }
        Ok(map)
    }

    /// Count user-owned mistake-tree edges currently due for spaced repetition.
    /// Unlike all-time historical blunder counts, this resolves as the user drills them.
    pub fn get_due_mistake_count(&self, today: &str) -> Result<u32, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM repertoire_moves
                 WHERE source = 'mistake' AND is_my_move = 1
                   AND (srs_due_date IS NULL OR srs_due_date = '' OR srs_due_date <= ?1)",
                rusqlite::params![today],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn get_puzzle_rating(&self, user_id: &str) -> Result<i32, String> {
        match self.conn.query_row(
            "SELECT score_delta FROM training_events
             WHERE user_id = ?1 AND kind = 'puzzle'
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            rusqlite::params![user_id],
            |row| row.get::<_, f64>(0),
        ) {
            Ok(rating) => Ok(rating.round() as i32),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(1500),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Last practice time per course (ISO-8601 string): `MAX(review_events.created_at)`,
    /// attributing each event by its `course_id`, or via `line_id` → chapter → course when
    /// the drill ran without a selected course. FSRS `last_review` is deliberately not used:
    /// move edges are shared across courses, so one drill would mark every course containing
    /// that position as just practiced.
    pub fn course_last_activity(
        &self,
    ) -> Result<std::collections::HashMap<String, String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT course_id, MAX(ts) FROM (
                     SELECT course_id, created_at AS ts FROM review_events
                     WHERE course_id IS NOT NULL AND course_id <> ''
                     UNION ALL
                     SELECT cc.course_id, re.created_at FROM review_events re
                     JOIN course_lines cl ON cl.id = re.line_id
                     JOIN course_chapters cc ON cc.id = cl.chapter_id
                     WHERE re.course_id IS NULL OR re.course_id = ''
                 ) GROUP BY course_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (cid, ts) = row.map_err(|e| e.to_string())?;
            if let Some(ts) = ts.filter(|t| !t.is_empty()) {
                out.insert(cid, ts);
            }
        }
        Ok(out)
    }

    /// Marks that a line was opened in Learn/Practice (creates its progress row, bumps
    /// `updated_at`) without completing anything. Makes the course count as "started".
    pub fn touch_line_progress(&mut self, line_id: &str, now: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO line_progress (line_id, updated_at) VALUES (?1, ?2)
                 ON CONFLICT(line_id) DO UPDATE SET updated_at = excluded.updated_at",
                rusqlite::params![line_id, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Records a finished Learn/Practice run. `clean` = every move right (and, for
    /// practice, no hints). The first clean run sets the matching `*_done_at`; later runs
    /// never clear it. Drill runs must not call this.
    pub fn record_line_run(
        &mut self,
        line_id: &str,
        kind: LineRunKind,
        clean: bool,
        now: &str,
    ) -> Result<LineProgress, String> {
        self.touch_line_progress(line_id, now)?;
        let sql = match kind {
            LineRunKind::Lesson => {
                "UPDATE line_progress SET lesson_runs = lesson_runs + 1,
                     lesson_done_at = CASE WHEN ?2 AND lesson_done_at IS NULL THEN ?3 ELSE lesson_done_at END
                 WHERE line_id = ?1"
            }
            LineRunKind::Practice => {
                "UPDATE line_progress SET practice_runs = practice_runs + 1,
                     practice_done_at = CASE WHEN ?2 AND practice_done_at IS NULL THEN ?3 ELSE practice_done_at END
                 WHERE line_id = ?1"
            }
        };
        self.conn
            .execute(sql, rusqlite::params![line_id, clean, now])
            .map_err(|e| e.to_string())?;
        Ok(self.line_progress(line_id)?.unwrap_or_default())
    }

    pub fn line_progress(&self, line_id: &str) -> Result<Option<LineProgress>, String> {
        match self.conn.query_row(
            "SELECT line_id, lesson_done_at, practice_done_at, lesson_runs, practice_runs, updated_at,
                    review_due_at, review_interval_days, review_passes, mistakes_total, last_mistakes
             FROM line_progress WHERE line_id = ?1",
            [line_id],
            Self::map_line_progress,
        ) {
            Ok(p) => Ok(Some(p)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn map_line_progress(r: &rusqlite::Row<'_>) -> rusqlite::Result<LineProgress> {
        Ok(LineProgress {
            line_id: r.get(0)?,
            lesson_done_at: r.get(1)?,
            practice_done_at: r.get(2)?,
            lesson_runs: r.get(3)?,
            practice_runs: r.get(4)?,
            updated_at: r.get(5)?,
            review_due_at: r.get(6)?,
            review_interval_days: r.get(7)?,
            review_passes: r.get(8)?,
            mistakes_total: r.get(9)?,
            last_mistakes: r.get(10)?,
        })
    }

    /// Progress rows for every line of a course, keyed by line id (lines never opened are absent).
    pub fn line_progress_for_course(
        &self,
        course_id: &str,
    ) -> Result<std::collections::HashMap<String, LineProgress>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT lp.line_id, lp.lesson_done_at, lp.practice_done_at, lp.lesson_runs,
                        lp.practice_runs, lp.updated_at, lp.review_due_at, lp.review_interval_days,
                        lp.review_passes, lp.mistakes_total, lp.last_mistakes
                 FROM line_progress lp
                 JOIN course_lines cl ON cl.id = lp.line_id
                 JOIN course_chapters cc ON cc.id = cl.chapter_id
                 WHERE cc.course_id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([course_id], Self::map_line_progress)
            .map_err(|e| e.to_string())?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let p = row.map_err(|e| e.to_string())?;
            out.insert(p.line_id.clone(), p);
        }
        Ok(out)
    }

    /// Learning summary for every course (courses with no lines get a zeroed entry).
    pub fn course_learning_summaries(
        &self,
    ) -> Result<std::collections::HashMap<String, CourseLearningSummary>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.id,
                        COUNT(cl.id),
                        COALESCE(SUM(lp.lesson_done_at IS NOT NULL), 0),
                        COALESCE(SUM(lp.practice_done_at IS NOT NULL), 0),
                        COUNT(lp.line_id),
                        MAX(lp.updated_at)
                 FROM courses c
                 LEFT JOIN course_chapters cc ON cc.course_id = c.id
                 LEFT JOIN course_lines cl ON cl.chapter_id = cc.id
                 LEFT JOIN line_progress lp ON lp.line_id = cl.id
                 GROUP BY c.id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    CourseLearningSummary {
                        line_total: r.get(1)?,
                        lessons_done: r.get(2)?,
                        practiced: r.get(3)?,
                        touched: r.get(4)?,
                        last_activity: r.get(5)?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (id, summary) = row.map_err(|e| e.to_string())?;
            out.insert(id, summary);
        }
        Ok(out)
    }

    /// Line ids of a course whose lesson is done (the Drill pool), in display order.
    pub fn drillable_line_ids(&self, course_id: &str) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT cl.id FROM course_lines cl
                 JOIN course_chapters cc ON cc.id = cl.chapter_id
                 JOIN line_progress lp ON lp.line_id = cl.id
                 WHERE cc.course_id = ?1 AND lp.lesson_done_at IS NOT NULL
                 ORDER BY cc.sort_order, cc.title COLLATE NOCASE, cc.id,
                          cl.sort_order, cl.title COLLATE NOCASE, cl.id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([course_id], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Forget Learn/Practice progress for one line. Shared move FSRS data is untouched.
    pub fn reset_line_progress(&mut self, line_id: &str) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM line_progress WHERE line_id = ?1", [line_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Forget Learn/Practice progress and the best drill streak for a whole course.
    pub fn reset_course_progress(&mut self, course_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM line_progress WHERE line_id IN (
                     SELECT cl.id FROM course_lines cl
                     JOIN course_chapters cc ON cc.id = cl.chapter_id
                     WHERE cc.course_id = ?1)",
                [course_id],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "DELETE FROM drill_records WHERE course_id = ?1",
                [course_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Forget all Learn/Practice progress and drill records.
    pub fn reset_all_learning_progress(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch("DELETE FROM line_progress; DELETE FROM drill_records;")
            .map_err(|e| e.to_string())
    }

    /// All-time best drill streak (correct moves in a row) for a course; 0 if none.
    pub fn drill_best_streak(&self, course_id: &str) -> Result<u32, String> {
        match self.conn.query_row(
            "SELECT best_streak FROM drill_records WHERE course_id = ?1",
            [course_id],
            |r| r.get::<_, u32>(0),
        ) {
            Ok(v) => Ok(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(0),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Raises the stored best streak to `streak` if higher. Returns the stored best.
    pub fn record_drill_streak(
        &mut self,
        course_id: &str,
        streak: u32,
        now: &str,
    ) -> Result<u32, String> {
        self.conn
            .execute(
                "INSERT INTO drill_records (course_id, best_streak, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(course_id) DO UPDATE SET
                     best_streak = MAX(best_streak, excluded.best_streak),
                     updated_at = CASE WHEN excluded.best_streak > best_streak
                                       THEN excluded.updated_at ELSE updated_at END",
                rusqlite::params![course_id, streak, now],
            )
            .map_err(|e| e.to_string())?;
        self.drill_best_streak(course_id)
    }

    /// Adds a finished Practice or Drill run's mistake count (feeds "Weak spots").
    /// Learn runs must not call this.
    pub fn record_line_mistakes(
        &mut self,
        line_id: &str,
        mistakes: u32,
        now: &str,
    ) -> Result<LineProgress, String> {
        self.touch_line_progress(line_id, now)?;
        self.conn
            .execute(
                "UPDATE line_progress SET mistakes_total = mistakes_total + ?2, last_mistakes = ?2
                 WHERE line_id = ?1",
                rusqlite::params![line_id, mistakes],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.line_progress(line_id)?.unwrap_or_default())
    }

    /// Updates the spaced-review schedule after a Practice run (call after `record_line_run`).
    /// No-op until the line is practiced. A clean run when the review is due (or not yet
    /// scheduled) moves one step up [`REVIEW_LADDER_DAYS`]; a clean run before the due date
    /// keeps the schedule; a run with mistakes or hints drops the interval back to 1 day.
    /// `today` is `YYYY-MM-DD`.
    pub fn schedule_line_review(
        &mut self,
        line_id: &str,
        clean: bool,
        today: &str,
    ) -> Result<LineProgress, String> {
        let Some(p) = self.line_progress(line_id)? else {
            return Ok(LineProgress::default());
        };
        if !p.practice_done() {
            return Ok(p);
        }
        let due_now = p.review_due_at.is_none() || p.review_due(today);
        let (interval, passes) = match (clean, due_now) {
            (true, true) => (
                next_review_interval(p.review_interval_days),
                p.review_passes + u32::from(p.review_due_at.is_some()),
            ),
            (true, false) => return Ok(p),
            (false, _) => (1, p.review_passes),
        };
        let today_day = day_number(today).ok_or_else(|| format!("bad date {today}"))?;
        let due = civil_from_days(today_day + i64::from(interval));
        self.conn
            .execute(
                "UPDATE line_progress SET review_due_at = ?2, review_interval_days = ?3,
                     review_passes = ?4
                 WHERE line_id = ?1",
                rusqlite::params![line_id, due, interval, passes],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.line_progress(line_id)?.unwrap_or_default())
    }

    /// Practiced lines whose review is due on or before `today`, oldest due first.
    /// `course_id` None = every course.
    pub fn due_review_line_ids(
        &self,
        course_id: Option<&str>,
        today: &str,
    ) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT cl.id FROM line_progress lp
                 JOIN course_lines cl ON cl.id = lp.line_id
                 JOIN course_chapters cc ON cc.id = cl.chapter_id
                 WHERE lp.practice_done_at IS NOT NULL AND lp.review_due_at IS NOT NULL
                   AND lp.review_due_at <= ?1 AND (?2 IS NULL OR cc.course_id = ?2)
                 ORDER BY lp.review_due_at, cc.sort_order, cl.sort_order, cl.id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![today, course_id], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Number of practiced lines due for review on or before `today`, per course id.
    pub fn course_review_due_counts(
        &self,
        today: &str,
    ) -> Result<std::collections::HashMap<String, u32>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT cc.course_id, COUNT(*) FROM line_progress lp
                 JOIN course_lines cl ON cl.id = lp.line_id
                 JOIN course_chapters cc ON cc.id = cl.chapter_id
                 WHERE lp.practice_done_at IS NOT NULL AND lp.review_due_at IS NOT NULL
                   AND lp.review_due_at <= ?1
                 GROUP BY cc.course_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([today], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<std::collections::HashMap<_, _>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Lesson-done lines of a course that have had mistakes in Practice/Drill, weakest
    /// first (latest run's mistakes, then total mistakes). The "Weak spots" drill pool.
    pub fn weak_line_ids(&self, course_id: &str) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT cl.id FROM course_lines cl
                 JOIN course_chapters cc ON cc.id = cl.chapter_id
                 JOIN line_progress lp ON lp.line_id = cl.id
                 WHERE cc.course_id = ?1 AND lp.lesson_done_at IS NOT NULL
                   AND lp.mistakes_total > 0
                 ORDER BY lp.last_mistakes DESC, lp.mistakes_total DESC,
                          cc.sort_order, cl.sort_order, cl.id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([course_id], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// The course line touched most recently in Learn/Practice/Drill, for "Continue".
    pub fn last_active_line(&self) -> Result<Option<ActiveLineRef>, String> {
        let row = self.conn.query_row(
            "SELECT c.id, c.title, cl.id, cl.title,
                    lp.line_id, lp.lesson_done_at, lp.practice_done_at, lp.lesson_runs,
                    lp.practice_runs, lp.updated_at, lp.review_due_at, lp.review_interval_days,
                    lp.review_passes, lp.mistakes_total, lp.last_mistakes
             FROM line_progress lp
             JOIN course_lines cl ON cl.id = lp.line_id
             JOIN course_chapters cc ON cc.id = cl.chapter_id
             JOIN courses c ON c.id = cc.course_id
             ORDER BY lp.updated_at DESC, lp.rowid DESC LIMIT 1",
            [],
            |r| {
                Ok(ActiveLineRef {
                    course_id: r.get(0)?,
                    course_title: r.get(1)?,
                    line_id: r.get(2)?,
                    line_title: r.get(3)?,
                    progress: LineProgress {
                        line_id: r.get(4)?,
                        lesson_done_at: r.get(5)?,
                        practice_done_at: r.get(6)?,
                        lesson_runs: r.get(7)?,
                        practice_runs: r.get(8)?,
                        updated_at: r.get(9)?,
                        review_due_at: r.get(10)?,
                        review_interval_days: r.get(11)?,
                        review_passes: r.get(12)?,
                        mistakes_total: r.get(13)?,
                        last_mistakes: r.get(14)?,
                    },
                })
            },
        );
        match row {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Recent Training Log rows, newest first. Per-move `repertoire_drill` events are left
    /// out (each finished run is logged once as a [`LINE_RUN_EVENT`]).
    pub fn recent_training_log(&self, limit: usize) -> Result<Vec<TrainingLogRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT te.kind, te.target_id, te.outcome, te.score_delta, te.created_at,
                        COALESCE(cl.title, p.theme), c.title
                 FROM training_events te
                 LEFT JOIN course_lines cl ON te.kind = 'line_run' AND cl.id = te.target_id
                 LEFT JOIN course_chapters cc ON cc.id = cl.chapter_id
                 LEFT JOIN courses c ON c.id = cc.course_id
                 LEFT JOIN puzzles p ON te.kind = 'puzzle' AND p.id = te.target_id
                 WHERE te.kind <> 'repertoire_drill'
                 ORDER BY te.created_at DESC, te.rowid DESC
                 LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit as i64], |r| {
                Ok(TrainingLogRow {
                    kind: r.get(0)?,
                    target_id: r.get(1)?,
                    outcome: r.get(2)?,
                    score_delta: r.get::<_, f64>(3)? as f32,
                    created_at: r.get(4)?,
                    line_title: r.get(5)?,
                    course_title: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Writes a consistent copy of the whole database to `dest` (which must not exist yet).
    pub fn backup_to(&self, dest: &std::path::Path) -> Result<(), String> {
        let dest = dest.to_string_lossy().to_string();
        self.conn
            .execute("VACUUM INTO ?1", [dest])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// All lines of a course with their ordered SAN moves (and the FEN after each),
    /// in chapter/line display order. `max_plies` limits moves per line.
    pub fn course_line_moves_for_course(
        &self,
        course_id: &str,
        max_plies: Option<usize>,
    ) -> Result<Vec<CourseLineMoves>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT cl.id, cl.title, rn.fen, m.san, cn.fen
                 FROM course_lines cl
                 JOIN course_chapters cc ON cc.id = cl.chapter_id
                 JOIN repertoire_nodes rn ON rn.id = cl.root_node_id
                 LEFT JOIN course_line_moves clm
                        ON clm.line_id = cl.id AND (?2 IS NULL OR clm.ply_index < ?2)
                 LEFT JOIN repertoire_moves m ON m.id = clm.move_id
                 LEFT JOIN repertoire_nodes cn ON cn.id = m.child_id
                 WHERE cc.course_id = ?1
                 ORDER BY cc.sort_order ASC, cc.title COLLATE NOCASE ASC, cc.id ASC,
                          cl.sort_order ASC, cl.title COLLATE NOCASE ASC, cl.id ASC,
                          clm.ply_index ASC",
            )
            .map_err(|e| e.to_string())?;
        let limit = max_plies.map(|n| n as i64);
        let rows = stmt
            .query_map(rusqlite::params![course_id, limit], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut out: Vec<CourseLineMoves> = Vec::new();
        for row in rows {
            let (line_id, title, root_fen, san, fen) = row.map_err(|e| e.to_string())?;
            if out.last().map(|l| l.line_id != line_id).unwrap_or(true) {
                out.push(CourseLineMoves {
                    line_id,
                    title,
                    root_fen,
                    moves: Vec::new(),
                });
            }
            if let (Some(san), Some(child_fen)) = (san, fen) {
                if let Some(last) = out.last_mut() {
                    last.moves.push(CourseLineMoveRow { san, child_fen });
                }
            }
        }
        Ok(out)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        match self.conn.query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            [key],
            |row| row.get::<_, String>(0),
        ) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                rusqlite::params![key, value],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn is_game_synced(&self, game_id: &str) -> bool {
        self.is_synced("lichess", game_id)
    }

    pub fn mark_game_synced(&mut self, game_id: &str, synced_at: &str) -> Result<(), String> {
        self.mark_synced("lichess", game_id, synced_at)
    }

    pub fn insert_puzzle(&mut self, puzzle: &PuzzleRecord) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO puzzles (id, fen, solution_uci, theme, difficulty)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    puzzle.id,
                    puzzle.fen,
                    puzzle.solution_uci,
                    puzzle.theme,
                    puzzle.difficulty
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_next_puzzle(&self, max_difficulty: i32) -> Result<Option<PuzzleRecord>, String> {
        self.get_next_puzzle_excluding(max_difficulty, None)
    }

    pub fn get_next_puzzle_excluding(
        &self,
        max_difficulty: i32,
        exclude_id: Option<&str>,
    ) -> Result<Option<PuzzleRecord>, String> {
        let map_row = |row: &rusqlite::Row| {
            Ok(PuzzleRecord {
                id: row.get(0)?,
                fen: row.get(1)?,
                solution_uci: row.get(2)?,
                theme: row.get(3)?,
                difficulty: row.get(4)?,
            })
        };
        if let Some(ex) = exclude_id {
            match self.conn.query_row(
                "SELECT id, fen, solution_uci, theme, difficulty FROM puzzles
                 WHERE difficulty <= ?1 AND id <> ?2
                 ORDER BY RANDOM() LIMIT 1",
                rusqlite::params![max_difficulty, ex],
                map_row,
            ) {
                Ok(p) => return Ok(Some(p)),
                Err(rusqlite::Error::QueryReturnedNoRows) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        let result = self.conn.query_row(
            "SELECT id, fen, solution_uci, theme, difficulty FROM puzzles
             WHERE difficulty <= ?1
             ORDER BY RANDOM() LIMIT 1",
            rusqlite::params![max_difficulty],
            map_row,
        );
        match result {
            Ok(p) => Ok(Some(p)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn get_next_puzzle_matching_theme(
        &self,
        max_difficulty: i32,
        theme_hint: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Result<Option<PuzzleRecord>, String> {
        if let Some(hint) = theme_hint.map(str::trim).filter(|h| !h.is_empty()) {
            let normalized = hint.to_ascii_lowercase();
            let needle = match normalized.as_str() {
                "back_rank_weakness" | "back_rank" | "backrank" => "%backrank%".to_string(),
                "hanging_piece" | "hanging" | "missed_capture" => "%hanging%".to_string(),
                "fork" | "missed_fork" => "%fork%".to_string(),
                "pin" | "missed_pin" => "%pin%".to_string(),
                "skewer" | "missed_skewer" => "%skewer%".to_string(),
                "smothered" | "smothered_mate" => "%smothered%".to_string(),
                other => format!("%{other}%"),
            };
            let compact_needle = needle.replace('_', "");
            let map_row = |row: &rusqlite::Row| {
                Ok(PuzzleRecord {
                    id: row.get(0)?,
                    fen: row.get(1)?,
                    solution_uci: row.get(2)?,
                    theme: row.get(3)?,
                    difficulty: row.get(4)?,
                })
            };
            let found = if let Some(ex) = exclude_id {
                self.conn.query_row(
                    "SELECT id, fen, solution_uci, theme, difficulty FROM puzzles
                     WHERE difficulty <= ?1
                       AND id <> ?2
                       AND (LOWER(theme) LIKE ?3 OR LOWER(REPLACE(theme, '_', '')) LIKE ?4)
                     ORDER BY RANDOM() LIMIT 1",
                    rusqlite::params![max_difficulty, ex, needle, compact_needle],
                    map_row,
                )
            } else {
                self.conn.query_row(
                    "SELECT id, fen, solution_uci, theme, difficulty FROM puzzles
                     WHERE difficulty <= ?1
                       AND (LOWER(theme) LIKE ?2 OR LOWER(REPLACE(theme, '_', '')) LIKE ?3)
                     ORDER BY RANDOM() LIMIT 1",
                    rusqlite::params![max_difficulty, needle, compact_needle],
                    map_row,
                )
            };
            match found {
                Ok(p) => return Ok(Some(p)),
                Err(rusqlite::Error::QueryReturnedNoRows) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        self.get_next_puzzle_excluding(max_difficulty, exclude_id)
    }

    fn map_puzzle_row(row: &rusqlite::Row) -> rusqlite::Result<PuzzleRecord> {
        Ok(PuzzleRecord {
            id: row.get(0)?,
            fen: row.get(1)?,
            solution_uci: row.get(2)?,
            theme: row.get(3)?,
            difficulty: row.get(4)?,
        })
    }

    /// Every puzzle, ordered by id (deterministic).
    pub fn get_all_puzzles(&self) -> Result<Vec<PuzzleRecord>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, fen, solution_uci, theme, difficulty FROM puzzles ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], Self::map_puzzle_row)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn get_puzzle(&self, id: &str) -> Result<Option<PuzzleRecord>, String> {
        match self.conn.query_row(
            "SELECT id, fen, solution_uci, theme, difficulty FROM puzzles WHERE id = ?1",
            rusqlite::params![id],
            Self::map_puzzle_row,
        ) {
            Ok(p) => Ok(Some(p)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Review events of one target type, oldest first (`created_at`, then insertion order).
    pub fn get_review_events_by_type(
        &self,
        target_type: &str,
    ) -> Result<Vec<ReviewEventRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, user_id, target_type, target_id, rating, source,
                        course_id, line_id, move_id, created_at
                 FROM review_events
                 WHERE target_type = ?1
                 ORDER BY created_at ASC, rowid ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![target_type], |row| {
                Ok(ReviewEventRecord {
                    id: row.get(0)?,
                    user_id: row.get(1)?,
                    target_type: row.get(2)?,
                    target_id: row.get(3)?,
                    rating: row.get(4)?,
                    source: row.get(5)?,
                    course_id: row.get(6)?,
                    line_id: row.get(7)?,
                    move_id: row.get(8)?,
                    created_at: row.get(9)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn opening_tree_count(&self) -> Result<i64, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM opening_tree", [], |row| row.get(0))
            .map_err(|e| e.to_string())
    }

    /// Opening-tree nodes whose position (the FEN AFTER `move_uci`) equals `fen`
    /// under `normalize_fen`. Several nodes can match (transpositions).
    pub fn get_opening_tree_nodes_at_fen(&self, fen: &str) -> Result<Vec<OpeningNode>, String> {
        let norm = normalize_fen(fen);
        let prefix: Vec<&str> = norm.split_whitespace().take(4).collect();
        // GLOB is case-sensitive (piece case matters) and prefix-indexable.
        let pattern = format!("{} *", prefix.join(" "));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, parent_id, move_uci, move_san, fen, eco, opening_name,
                        master_games, white_wins, draws, black_wins
                 FROM opening_tree WHERE fen GLOB ?1 ORDER BY master_games DESC, id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![pattern], Self::map_opening_node)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    fn map_opening_node(row: &rusqlite::Row) -> rusqlite::Result<OpeningNode> {
        Ok(OpeningNode {
            id: row.get(0)?,
            parent_id: row.get(1)?,
            move_uci: row.get(2)?,
            move_san: row.get(3)?,
            fen: row.get(4)?,
            eco: row.get(5)?,
            opening_name: row.get(6)?,
            master_games: row.get(7)?,
            white_wins: row.get(8)?,
            draws: row.get(9)?,
            black_wins: row.get(10)?,
        })
    }

    /// Moves available from `fen` in the opening tree, matched by normalized FEN
    /// (the standard start position yields the root moves). Ordered by games desc.
    pub fn get_opening_tree_children_for_fen(&self, fen: &str) -> Result<Vec<OpeningNode>, String> {
        const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let norm = normalize_fen(fen);
        let mut out = if norm == normalize_fen(START) {
            self.get_children(None)?
        } else {
            let mut all = Vec::new();
            for node in self.get_opening_tree_nodes_at_fen(&norm)? {
                all.extend(self.get_children(Some(&node.id))?);
            }
            all
        };
        out.sort_by(|a, b| {
            b.master_games
                .cmp(&a.master_games)
                .then_with(|| a.move_uci.cmp(&b.move_uci))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(out)
    }

    pub fn insert_opening_node(&mut self, node: &OpeningNode) -> Result<(), String> {
        let mut canonical_node = node.clone();
        canonical_node.fen = normalize_fen(&node.fen);
        let node = &canonical_node;
        self.conn
            .execute(
                "INSERT INTO opening_tree
                 (id, parent_id, move_uci, move_san, fen, eco, opening_name,
                  master_games, white_wins, draws, black_wins)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET
                    parent_id = excluded.parent_id,
                    move_uci = excluded.move_uci,
                    move_san = excluded.move_san,
                    fen = excluded.fen,
                    eco = COALESCE(excluded.eco, opening_tree.eco),
                    opening_name = COALESCE(excluded.opening_name, opening_tree.opening_name),
                    master_games = excluded.master_games,
                    white_wins = excluded.white_wins,
                    draws = excluded.draws,
                    black_wins = excluded.black_wins",
                rusqlite::params![
                    node.id,
                    node.parent_id,
                    node.move_uci,
                    node.move_san,
                    node.fen,
                    node.eco,
                    node.opening_name,
                    node.master_games,
                    node.white_wins,
                    node.draws,
                    node.black_wins
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_children(&self, parent_id: Option<&str>) -> Result<Vec<OpeningNode>, String> {
        let map_row = |row: &rusqlite::Row| {
            Ok(OpeningNode {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                move_uci: row.get(2)?,
                move_san: row.get(3)?,
                fen: row.get(4)?,
                eco: row.get(5)?,
                opening_name: row.get(6)?,
                master_games: row.get(7)?,
                white_wins: row.get(8)?,
                draws: row.get(9)?,
                black_wins: row.get(10)?,
            })
        };

        let col = "id, parent_id, move_uci, move_san, fen, eco, opening_name, \
                   master_games, white_wins, draws, black_wins";

        let nodes = if let Some(pid) = parent_id {
            let mut stmt = self
                .conn
                .prepare(&format!(
                "SELECT {col} FROM opening_tree WHERE parent_id = ?1 ORDER BY master_games DESC"
            ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![pid], map_row)
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        } else {
            let mut stmt = self
                .conn
                .prepare(&format!(
                "SELECT {col} FROM opening_tree WHERE parent_id IS NULL ORDER BY master_games DESC"
            ))
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], map_row).map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };

        Ok(nodes)
    }

    pub fn run_migrations(&mut self) -> Result<(), String> {
        let opening_lines_migrations = [
            "ALTER TABLE opening_lines ADD COLUMN srs_interval REAL DEFAULT 1.0",
            "ALTER TABLE opening_lines ADD COLUMN srs_ease REAL DEFAULT 2.5",
            "ALTER TABLE opening_lines ADD COLUMN srs_reps INTEGER DEFAULT 0",
            "ALTER TABLE opening_lines ADD COLUMN srs_due_date TEXT DEFAULT ''",
            "ALTER TABLE opening_lines ADD COLUMN side TEXT DEFAULT 'White'",
        ];
        if self.opening_lines_table_exists() {
            for sql in &opening_lines_migrations {
                if let Err(e) = self.conn.execute(sql, []) {
                    if !e.to_string().contains("duplicate column name") {
                        return Err(e.to_string());
                    }
                }
            }
        }
        let table_migrations = [
            "ALTER TABLE games ADD COLUMN accuracy_overall REAL",
            "ALTER TABLE games ADD COLUMN accuracy_opening REAL",
            "ALTER TABLE games ADD COLUMN accuracy_middlegame REAL",
            "ALTER TABLE games ADD COLUMN accuracy_endgame REAL",
            "ALTER TABLE games ADD COLUMN user_reviewed_at TEXT",
            "ALTER TABLE positions ADD COLUMN best_move TEXT",
            "ALTER TABLE positions ADD COLUMN tactical_theme TEXT",
            "ALTER TABLE positions ADD COLUMN tactical_note TEXT",
            "ALTER TABLE positions ADD COLUMN eval_cp INTEGER",
            "ALTER TABLE line_progress ADD COLUMN review_due_at TEXT",
            "ALTER TABLE line_progress ADD COLUMN review_interval_days INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE line_progress ADD COLUMN review_passes INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE line_progress ADD COLUMN mistakes_total INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE line_progress ADD COLUMN last_mistakes INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE puzzles ADD COLUMN source TEXT NOT NULL DEFAULT 'lichess'",
        ];
        for sql in &table_migrations {
            if let Err(e) = self.conn.execute(sql, []) {
                if !e.to_string().contains("duplicate column name") {
                    return Err(e.to_string());
                }
            }
        }

        // Move lichess_sync rows into the per-source game_sync ledger atomically, then drop it.
        let has_old: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='lichess_sync'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if has_old > 0 {
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT OR IGNORE INTO game_sync (source, external_id, synced_at)
                 SELECT 'lichess', game_id, synced_at FROM lichess_sync",
                [],
            )
            .map_err(|e| e.to_string())?;
            tx.execute("DROP TABLE lichess_sync", [])
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }

        Ok(())
    }

    fn table_exists(&self, name: &str) -> bool {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [name],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0)
            > 0
    }

    pub fn opening_lines_table_exists(&self) -> bool {
        self.table_exists("opening_lines")
    }

    pub fn retire_opening_lines(&mut self) -> Result<(), String> {
        if self.opening_lines_table_exists() {
            if self.table_exists("opening_lines_legacy") {
                let remaining: i64 = self
                    .conn
                    .query_row("SELECT COUNT(*) FROM opening_lines", [], |row| row.get(0))
                    .map_err(|e| e.to_string())?;
                if remaining == 0 {
                    self.conn
                        .execute("DROP TABLE opening_lines", [])
                        .map_err(|e| e.to_string())?;
                } else {
                    // Preserve any unmigrated rows in opening_lines_legacy before dropping.
                    let tx = self.conn.transaction().map_err(|e| e.to_string())?;
                    tx.execute(
                        "INSERT OR IGNORE INTO opening_lines_legacy
                         SELECT * FROM opening_lines",
                        [],
                    )
                    .map_err(|e| e.to_string())?;
                    tx.execute("DROP TABLE opening_lines", [])
                        .map_err(|e| e.to_string())?;
                    tx.commit().map_err(|e| e.to_string())?;
                }
            } else {
                self.conn
                    .execute(
                        "ALTER TABLE opening_lines RENAME TO opening_lines_legacy",
                        [],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub fn repertoire_move_count(&self) -> Result<u32, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM repertoire_moves", [], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())
    }

    fn map_rep_move(row: &rusqlite::Row) -> rusqlite::Result<RepertoireMoveRecord> {
        Ok(RepertoireMoveRecord {
            id: row.get(0)?,
            parent_id: row.get(1)?,
            child_id: row.get(2)?,
            uci: row.get(3)?,
            san: row.get(4)?,
            is_my_move: row.get::<_, i64>(5)? != 0,
            source: row.get(6)?,
            comment: row.get(7)?,
            srs_interval: row.get::<_, f64>(8)? as f32,
            srs_ease: row.get::<_, f64>(9)? as f32,
            srs_reps: row.get::<_, i64>(10)? as u32,
            srs_due_date: row.get(11)?,
            fsrs_stability: row.get(12)?,
            fsrs_difficulty: row.get(13)?,
            fsrs_last_review: row.get(14)?,
            parent_fen: row.get(15)?,
        })
    }

    const REP_MOVE_COLS: &'static str =
        "m.id, m.parent_id, m.child_id, m.uci, m.san, m.is_my_move, m.source, m.comment, \
         COALESCE(m.srs_interval, 1.0), COALESCE(m.srs_ease, 2.5), \
         COALESCE(m.srs_reps, 0), COALESCE(m.srs_due_date, ''), m.fsrs_stability, m.fsrs_difficulty, m.fsrs_last_review, n.fen";

    pub fn ensure_repertoire_node(&mut self, fen: &str, side: &str) -> Result<i64, String> {
        let norm = normalize_fen(fen);
        self.conn
            .execute(
                "INSERT INTO repertoire_nodes (fen, side) VALUES (?1, ?2)
                 ON CONFLICT(fen, side) DO NOTHING",
                rusqlite::params![norm, side],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .query_row(
                "SELECT id FROM repertoire_nodes WHERE fen = ?1 AND side = ?2",
                rusqlite::params![norm, side],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn insert_repertoire_move(
        &mut self,
        parent_id: i64,
        child_id: i64,
        uci: &str,
        san: &str,
        is_my_move: bool,
        source: &str,
    ) -> Result<(i64, bool), String> {
        let inserted = self
            .conn
            .execute(
                "INSERT INTO repertoire_moves
                 (parent_id, child_id, uci, san, is_my_move, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(parent_id, uci) DO NOTHING",
                rusqlite::params![parent_id, child_id, uci, san, is_my_move as i64, source],
            )
            .map_err(|e| e.to_string())?;
        let id: i64 = self
            .conn
            .query_row(
                "SELECT id FROM repertoire_moves WHERE parent_id = ?1 AND uci = ?2",
                rusqlite::params![parent_id, uci],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok((id, inserted > 0))
    }

    pub fn get_repertoire_moves_from(
        &self,
        fen: &str,
        side: &str,
    ) -> Result<Vec<RepertoireMoveRecord>, String> {
        let norm = normalize_fen(fen);
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {} FROM repertoire_moves m
                 JOIN repertoire_nodes n ON n.id = m.parent_id
                 WHERE n.fen = ?1 AND n.side = ?2",
                Self::REP_MOVE_COLS
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![norm, side], Self::map_rep_move)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Return repertoire moves from `fen` for `side` belonging strictly to a specific course.
    /// Useful for Focused Prep bot deviation checks when training a single course.
    pub fn get_repertoire_moves_for_course(
        &self,
        fen: &str,
        side: &str,
        course_id: &str,
    ) -> Result<Vec<RepertoireMoveRecord>, String> {
        let norm = normalize_fen(fen);
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT DISTINCT {} FROM repertoire_moves m
                 JOIN repertoire_nodes n ON n.id = m.parent_id
                 JOIN course_line_moves clm ON clm.move_id = m.id
                 JOIN course_lines cl ON cl.id = clm.line_id
                 JOIN course_chapters ch ON ch.id = cl.chapter_id
                 WHERE n.fen = ?1 AND n.side = ?2 AND ch.course_id = ?3",
                Self::REP_MOVE_COLS
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![norm, side, course_id], Self::map_rep_move)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Return opponent book moves (`is_my_move = 0`) from `fen` paired with their
    /// line-coverage weight (`COUNT(DISTINCT line_id)`, at least 1).
    /// When `course_id` is `Some(cid)`, only opponent moves belonging to that course
    /// are returned and weighted by how many lines in that course pass through them.
    pub fn get_weighted_opponent_moves(
        &self,
        fen: &str,
        side: &str,
        course_id: Option<&str>,
    ) -> Result<Vec<(RepertoireMoveRecord, u32)>, String> {
        let norm = normalize_fen(fen);
        if let Some(cid) = course_id {
            let mut stmt = self
                .conn
                .prepare(&format!(
                    "SELECT {}, COUNT(DISTINCT clm.line_id) AS weight
                     FROM repertoire_moves m
                     JOIN repertoire_nodes n ON n.id = m.parent_id
                     JOIN course_line_moves clm ON clm.move_id = m.id
                     JOIN course_lines cl ON cl.id = clm.line_id
                     JOIN course_chapters ch ON ch.id = cl.chapter_id
                     WHERE n.fen = ?1 AND n.side = ?2 AND m.is_my_move = 0 AND ch.course_id = ?3
                     GROUP BY m.id
                     ORDER BY weight DESC, m.id ASC",
                    Self::REP_MOVE_COLS
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![norm, side, cid], |row| {
                    let rec = Self::map_rep_move(row)?;
                    let w = row.get::<_, i64>(16)?.max(1) as u32;
                    Ok((rec, w))
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())
        } else {
            let mut stmt = self
                .conn
                .prepare(&format!(
                    "SELECT {}, MAX(1, COUNT(DISTINCT clm.line_id)) AS weight
                     FROM repertoire_moves m
                     JOIN repertoire_nodes n ON n.id = m.parent_id
                     LEFT JOIN course_line_moves clm ON clm.move_id = m.id
                     WHERE n.fen = ?1 AND n.side = ?2 AND m.is_my_move = 0
                     GROUP BY m.id
                     ORDER BY weight DESC, m.id ASC",
                    Self::REP_MOVE_COLS
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![norm, side], |row| {
                    let rec = Self::map_rep_move(row)?;
                    let w = row.get::<_, i64>(16)?.max(1) as u32;
                    Ok((rec, w))
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())
        }
    }

    pub fn get_due_repertoire_moves(
        &self,
        today: &str,
    ) -> Result<Vec<RepertoireMoveRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {} FROM repertoire_moves m
                 JOIN repertoire_nodes n ON n.id = m.parent_id
                 WHERE m.is_my_move = 1
                   AND (m.srs_due_date IS NULL OR m.srs_due_date = '' OR m.srs_due_date <= ?1)
                 ORDER BY CASE WHEN m.srs_due_date IS NULL OR m.srs_due_date = '' THEN 1 ELSE 0 END,
                          m.srs_due_date ASC",
                Self::REP_MOVE_COLS
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![today], Self::map_rep_move)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn get_due_repertoire_move_count(&self, today: &str) -> Result<u32, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM repertoire_moves
                 WHERE is_my_move = 1
                   AND source <> 'mistake'
                   AND (srs_due_date IS NULL OR srs_due_date = '' OR srs_due_date <= ?1)",
                rusqlite::params![today],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn get_review_due_move_count(&self, today: &str) -> Result<u32, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM repertoire_moves
                 WHERE is_my_move = 1
                   AND source <> 'mistake'
                   AND (COALESCE(srs_reps, 0) > 0 OR (fsrs_last_review IS NOT NULL AND fsrs_last_review <> ''))
                   AND (srs_due_date IS NULL OR srs_due_date = '' OR srs_due_date <= ?1)",
                rusqlite::params![today],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn get_undiscovered_move_count(&self) -> Result<u32, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM repertoire_moves
                 WHERE is_my_move = 1
                   AND source <> 'mistake'
                   AND COALESCE(srs_reps, 0) = 0
                   AND (fsrs_last_review IS NULL OR fsrs_last_review = '')
                   AND (srs_due_date IS NULL OR srs_due_date = '')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn update_repertoire_move_srs(
        &mut self,
        move_id: i64,
        interval: f32,
        ease: f32,
        reps: u32,
        due_date: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE repertoire_moves
                 SET srs_interval = ?1, srs_ease = ?2, srs_reps = ?3, srs_due_date = ?4
                 WHERE id = ?5",
                rusqlite::params![interval, ease, reps, due_date, move_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// One-time backfill for databases whose repertoire graph predates course
    /// metadata: every root-to-leaf path containing at least one user move
    /// becomes a named line in the side's Uncategorized course. Gated per side
    /// on "no course lines exist yet", so organically created courses are never
    /// touched and re-runs are no-ops. Transposition cycles are cut with a
    /// per-path visited set; depth and path-count caps bound pathological graphs.
    fn backfill_uncategorized_course_lines(&mut self) -> Result<u32, String> {
        const MAX_LINES_PER_SIDE: usize = 500;
        const MAX_PLIES: usize = 40;
        let mut created = 0u32;
        for side in ["White", "Black"] {
            let side_has_lines: i64 = self
                .conn
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM course_lines cl
                        JOIN repertoire_nodes rn ON rn.id = cl.root_node_id
                        WHERE rn.side = ?1)",
                    [side],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            if side_has_lines != 0 {
                continue;
            }

            // (edge id, parent node, child node, san, is_my_move), side-scoped.
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT m.id, m.parent_id, m.child_id, m.san, m.is_my_move
                     FROM repertoire_moves m
                     JOIN repertoire_nodes p ON p.id = m.parent_id
                     WHERE p.side = ?1
                     ORDER BY m.id",
                )
                .map_err(|e| e.to_string())?;
            let edges: Vec<(i64, i64, i64, String, bool)> = stmt
                .query_map([side], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get::<_, i64>(4)? != 0,
                    ))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?;
            drop(stmt);
            if !edges.iter().any(|(_, _, _, _, my)| *my) {
                continue;
            }

            use std::collections::{HashMap, HashSet};
            let mut children: HashMap<i64, Vec<usize>> = HashMap::new();
            let mut child_nodes: HashSet<i64> = HashSet::new();
            for (idx, edge) in edges.iter().enumerate() {
                children.entry(edge.1).or_default().push(idx);
                child_nodes.insert(edge.2);
            }
            let mut roots: Vec<i64> = edges
                .iter()
                .map(|edge| edge.1)
                .filter(|parent| !child_nodes.contains(parent))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            roots.sort_unstable();
            if roots.is_empty() {
                // Fully cyclic graph: nothing safe to walk.
                continue;
            }

            // DFS collecting root-to-leaf edge-index paths, smallest edge first.
            let mut paths: Vec<Vec<usize>> = Vec::new();
            'roots: for root in roots {
                let mut stack = vec![(root, Vec::<usize>::new(), HashSet::from([root]))];
                while let Some((node, path, visited)) = stack.pop() {
                    if paths.len() >= MAX_LINES_PER_SIDE {
                        break 'roots;
                    }
                    let extendable: Vec<usize> = children
                        .get(&node)
                        .map(|kids| {
                            kids.iter()
                                .copied()
                                .filter(|&idx| !visited.contains(&edges[idx].2))
                                .collect()
                        })
                        .unwrap_or_default();
                    if extendable.is_empty() || path.len() >= MAX_PLIES {
                        if !path.is_empty() && path.iter().any(|&idx| edges[idx].4) {
                            paths.push(path);
                        }
                        continue;
                    }
                    for &idx in extendable.iter().rev() {
                        let mut next_path = path.clone();
                        next_path.push(idx);
                        let mut next_visited = visited.clone();
                        next_visited.insert(edges[idx].2);
                        stack.push((edges[idx].2, next_path, next_visited));
                    }
                }
            }
            if paths.is_empty() {
                continue;
            }

            let chapter_id = self.ensure_uncategorized_chapter(side)?;
            for (order, path) in paths.iter().enumerate() {
                let sans: Vec<&str> = path.iter().map(|&idx| edges[idx].3.as_str()).collect();
                let title = if sans.len() <= 4 {
                    sans.join(" ")
                } else {
                    format!("{} ... {}", sans[..3].join(" "), sans[sans.len() - 1])
                };
                // Path-keyed id: transpositions can reach one leaf two ways,
                // so the leaf alone would collide.
                let key = path
                    .iter()
                    .map(|&idx| edges[idx].0.to_string())
                    .collect::<Vec<_>>()
                    .join("-");
                let line_id = format!("{chapter_id}:backfill:{key}");
                self.insert_course_line(&CourseLineRecord {
                    id: line_id.clone(),
                    chapter_id: chapter_id.clone(),
                    title,
                    description: String::new(),
                    root_node_id: edges[path[0]].1,
                    sort_order: order as i32,
                    pgn: None,
                })?;
                let line_moves: Vec<(i64, i32, bool)> = path
                    .iter()
                    .enumerate()
                    .map(|(ply, &idx)| (edges[idx].0, ply as i32, edges[idx].4))
                    .collect();
                self.set_course_line_moves(&line_id, &line_moves)?;
                created += 1;
            }
        }
        Ok(created)
    }

    pub fn update_repertoire_move_fsrs(
        &mut self,
        move_id: i64,
        stability: f64,
        difficulty: f64,
        last_review: &str,
        reps: u32,
        due_date: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE repertoire_moves
                 SET fsrs_stability = ?1, fsrs_difficulty = ?2, fsrs_last_review = ?3,
                     srs_reps = ?4, srs_due_date = ?5
                 WHERE id = ?6",
                rusqlite::params![stability, difficulty, last_review, reps, due_date, move_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Atomically persist an edge's updated FSRS schedule and its normalized review event.
    #[allow(clippy::too_many_arguments)]
    pub fn update_repertoire_move_fsrs_with_event(
        &mut self,
        move_id: i64,
        stability: f64,
        difficulty: f64,
        last_review: &str,
        reps: u32,
        due_date: &str,
        event: &ReviewEventRecord,
    ) -> Result<(), String> {
        let tx = self.conn.savepoint().map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE repertoire_moves
             SET fsrs_stability = ?1, fsrs_difficulty = ?2, fsrs_last_review = ?3,
                 srs_reps = ?4, srs_due_date = ?5
             WHERE id = ?6",
            rusqlite::params![stability, difficulty, last_review, reps, due_date, move_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO review_events
             (id, user_id, target_type, target_id, rating, source, course_id, line_id, move_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                event.id,
                event.user_id,
                event.target_type,
                event.target_id,
                event.rating,
                event.source,
                event.course_id,
                event.line_id,
                event.move_id,
                event.created_at
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Seed FSRS state for edges that have SM-2 history but no FSRS state yet.
    /// Conservative: stability = old interval, due dates untouched, last review
    /// backdated by the interval. Idempotent (WHERE fsrs_stability IS NULL).
    /// The SQL difficulty formula mirrors [`ease_to_difficulty`].
    fn migrate_sm2_to_fsrs(&mut self) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE repertoire_moves SET
                    fsrs_stability = MAX(COALESCE(srs_interval, 1.0), 0.1),
                    fsrs_difficulty = MIN(MAX(10.0 - (COALESCE(srs_ease, 2.5) - 1.3) * (9.0 / 1.7), 1.0), 10.0),
                    fsrs_last_review = date(
                        CASE WHEN COALESCE(srs_due_date, '') <> '' THEN srs_due_date ELSE date('now') END,
                        '-' || CAST(ROUND(MAX(COALESCE(srs_interval, 1.0), 1.0)) AS INTEGER) || ' days')
                 WHERE is_my_move = 1 AND fsrs_stability IS NULL
                   AND (COALESCE(srs_reps, 0) > 0 OR COALESCE(srs_due_date, '') <> '')",
                [],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_repertoire_move(
        &self,
        move_id: i64,
    ) -> Result<Option<RepertoireMoveRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {} FROM repertoire_moves m
                 JOIN repertoire_nodes n ON n.id = m.parent_id
                 WHERE m.id = ?1",
                Self::REP_MOVE_COLS
            ))
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query_map(rusqlite::params![move_id], Self::map_rep_move)
            .map_err(|e| e.to_string())?;
        match rows.next() {
            Some(Ok(r)) => Ok(Some(r)),
            Some(Err(e)) => Err(e.to_string()),
            None => Ok(None),
        }
    }

    /// Look up a repertoire node's side and (normalized) FEN by id.
    pub fn get_node_side_and_fen(&self, node_id: i64) -> Result<Option<(String, String)>, String> {
        match self.conn.query_row(
            "SELECT side, fen FROM repertoire_nodes WHERE id = ?1",
            rusqlite::params![node_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        ) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn map_course(row: &rusqlite::Row) -> rusqlite::Result<CourseRecord> {
        Ok(CourseRecord {
            id: row.get(0)?,
            title: row.get(1)?,
            description: row.get(2)?,
            side: row.get(3)?,
            source: row.get(4)?,
            tags: row.get(5)?,
            thumbnail_fen: row.get(6)?,
        })
    }

    pub fn insert_course(&mut self, course: &CourseRecord) -> Result<String, String> {
        self.conn
            .execute(
                "INSERT INTO courses (id, title, description, side, source, tags, thumbnail_fen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                    title = excluded.title,
                    description = excluded.description,
                    side = excluded.side,
                    source = excluded.source,
                    tags = excluded.tags,
                    thumbnail_fen = excluded.thumbnail_fen,
                    updated_at = CURRENT_TIMESTAMP",
                rusqlite::params![
                    course.id,
                    course.title,
                    course.description,
                    course.side,
                    course.source,
                    course.tags,
                    course.thumbnail_fen
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(course.id.clone())
    }

    pub fn get_course(&self, course_id: &str) -> Result<Option<CourseRecord>, String> {
        match self.conn.query_row(
            "SELECT id, title, description, side, source, tags, thumbnail_fen
             FROM courses WHERE id = ?1",
            [course_id],
            Self::map_course,
        ) {
            Ok(course) => Ok(Some(course)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn get_courses(&self) -> Result<Vec<CourseRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, title, description, side, source, tags, thumbnail_fen
                 FROM courses ORDER BY title COLLATE NOCASE ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], Self::map_course)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn ensure_uncategorized_chapter(&mut self, side: &str) -> Result<String, String> {
        let side_id = match side {
            "White" => "white",
            "Black" => "black",
            _ => return Err("course side must be White or Black".to_string()),
        };
        let course_id = format!("uncategorized-{side_id}");
        let chapter_id = format!("{course_id}-main");
        self.conn
            .execute(
                "INSERT INTO courses (id, title, description, side, source, tags, thumbnail_fen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO NOTHING",
                rusqlite::params![
                    course_id,
                    format!("Uncategorized {side} Repertoire"),
                    "Imported or manually added lines waiting to be organized.",
                    side,
                    "personal",
                    "uncategorized",
                    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
                ],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO course_chapters (id, course_id, title, description, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO NOTHING",
                rusqlite::params![chapter_id, course_id, "Main", "Default holding chapter.", 0],
            )
            .map_err(|e| e.to_string())?;
        Ok(chapter_id)
    }

    pub fn ensure_mistake_course_chapter(&mut self, side: &str) -> Result<String, String> {
        let side_id = match side {
            "White" => "white",
            "Black" => "black",
            _ => return Err("course side must be White or Black".to_string()),
        };
        let course_id = format!("mistakes-{side_id}");
        let chapter_id = format!("{course_id}-main");
        self.conn
            .execute(
                "INSERT INTO courses (id, title, description, side, source, tags, thumbnail_fen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO NOTHING",
                rusqlite::params![
                    course_id,
                    format!("Game Mistakes ({side})"),
                    "Corrective tactical and opening lines generated from your analyzed games.",
                    side,
                    "mistake",
                    "mistakes,tactics",
                    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
                ],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO course_chapters (id, course_id, title, description, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO NOTHING",
                rusqlite::params![
                    chapter_id,
                    course_id,
                    "Corrections",
                    "Mistake-tree drills from analyzed games.",
                    0
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(chapter_id)
    }

    pub fn rename_course(&mut self, course_id: &str, new_title: &str) -> Result<bool, String> {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            return Err("course title cannot be empty".to_string());
        }
        self.conn
            .execute(
                "UPDATE courses SET title = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
                rusqlite::params![trimmed, course_id],
            )
            .map(|count| count > 0)
            .map_err(|e| e.to_string())
    }

    pub fn delete_course(&mut self, course_id: &str) -> Result<bool, String> {
        self.conn
            .execute("DELETE FROM courses WHERE id = ?1", [course_id])
            .map(|count| count > 0)
            .map_err(|e| e.to_string())
    }

    fn map_course_chapter(row: &rusqlite::Row) -> rusqlite::Result<CourseChapterRecord> {
        Ok(CourseChapterRecord {
            id: row.get(0)?,
            course_id: row.get(1)?,
            title: row.get(2)?,
            description: row.get(3)?,
            sort_order: row.get(4)?,
        })
    }

    pub fn insert_course_chapter(
        &mut self,
        chapter: &CourseChapterRecord,
    ) -> Result<String, String> {
        self.conn
            .execute(
                "INSERT INTO course_chapters (id, course_id, title, description, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET
                    course_id = excluded.course_id,
                    title = excluded.title,
                    description = excluded.description,
                    sort_order = excluded.sort_order",
                rusqlite::params![
                    chapter.id,
                    chapter.course_id,
                    chapter.title,
                    chapter.description,
                    chapter.sort_order
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(chapter.id.clone())
    }

    pub fn get_course_chapter(
        &self,
        chapter_id: &str,
    ) -> Result<Option<CourseChapterRecord>, String> {
        match self.conn.query_row(
            "SELECT id, course_id, title, description, sort_order
             FROM course_chapters WHERE id = ?1",
            [chapter_id],
            Self::map_course_chapter,
        ) {
            Ok(chapter) => Ok(Some(chapter)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn get_course_chapters(&self, course_id: &str) -> Result<Vec<CourseChapterRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, course_id, title, description, sort_order
                 FROM course_chapters WHERE course_id = ?1
                 ORDER BY sort_order ASC, title COLLATE NOCASE ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([course_id], Self::map_course_chapter)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Return all course/chapter picker targets in a single JOIN query
    /// (avoids N+1 queries when populating chapter pickers).
    pub fn get_all_course_targets(&self) -> Result<Vec<CourseTargetRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.id, c.title, c.side, ch.id, ch.title
                 FROM courses c
                 JOIN course_chapters ch ON ch.course_id = c.id
                 ORDER BY c.title COLLATE NOCASE ASC, c.id ASC,
                          ch.sort_order ASC, ch.title COLLATE NOCASE ASC, ch.id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(CourseTargetRow {
                    course_id: row.get(0)?,
                    course_title: row.get(1)?,
                    course_side: row.get(2)?,
                    chapter_id: row.get(3)?,
                    chapter_title: row.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn delete_course_chapter(&mut self, chapter_id: &str) -> Result<bool, String> {
        self.conn
            .execute("DELETE FROM course_chapters WHERE id = ?1", [chapter_id])
            .map(|count| count > 0)
            .map_err(|e| e.to_string())
    }

    fn map_course_line(row: &rusqlite::Row) -> rusqlite::Result<CourseLineRecord> {
        Ok(CourseLineRecord {
            id: row.get(0)?,
            chapter_id: row.get(1)?,
            title: row.get(2)?,
            description: row.get(3)?,
            root_node_id: row.get(4)?,
            sort_order: row.get(5)?,
            pgn: row.get(6)?,
        })
    }

    pub fn insert_course_line(&mut self, line: &CourseLineRecord) -> Result<String, String> {
        self.conn
            .execute(
                "INSERT INTO course_lines
                    (id, chapter_id, title, description, root_node_id, sort_order, pgn)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                    chapter_id = excluded.chapter_id,
                    title = excluded.title,
                    description = excluded.description,
                    root_node_id = excluded.root_node_id,
                    sort_order = excluded.sort_order,
                    pgn = excluded.pgn",
                rusqlite::params![
                    line.id,
                    line.chapter_id,
                    line.title,
                    line.description,
                    line.root_node_id,
                    line.sort_order,
                    line.pgn
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(line.id.clone())
    }

    pub fn get_course_line(&self, line_id: &str) -> Result<Option<CourseLineRecord>, String> {
        match self.conn.query_row(
            "SELECT id, chapter_id, title, description, root_node_id, sort_order, pgn
             FROM course_lines WHERE id = ?1",
            [line_id],
            Self::map_course_line,
        ) {
            Ok(line) => Ok(Some(line)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn get_course_lines(&self, chapter_id: &str) -> Result<Vec<CourseLineRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, chapter_id, title, description, root_node_id, sort_order, pgn
                 FROM course_lines WHERE chapter_id = ?1
                 ORDER BY sort_order ASC, title COLLATE NOCASE ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([chapter_id], Self::map_course_line)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn delete_course_line(&mut self, line_id: &str) -> Result<bool, String> {
        self.conn
            .execute("DELETE FROM course_lines WHERE id = ?1", [line_id])
            .map(|count| count > 0)
            .map_err(|e| e.to_string())
    }

    pub fn set_course_line_moves(
        &mut self,
        line_id: &str,
        moves: &[(i64, i32, bool)],
    ) -> Result<(), String> {
        let tx = self.conn.savepoint().map_err(|e| e.to_string())?;
        let root_node_id = tx
            .query_row(
                "SELECT root_node_id FROM course_lines WHERE id = ?1",
                [line_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => {
                    format!("course line not found: {line_id}")
                }
                _ => e.to_string(),
            })?;
        let mut ordered = moves.to_vec();
        ordered.sort_unstable_by_key(|(_, ply_index, _)| *ply_index);
        let mut expected_parent = root_node_id;
        {
            let mut lookup = tx
                .prepare("SELECT parent_id, child_id FROM repertoire_moves WHERE id = ?1")
                .map_err(|e| e.to_string())?;
            for (move_id, _, _) in &ordered {
                let (parent_id, child_id) = lookup
                    .query_row([move_id], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                    })
                    .map_err(|e| e.to_string())?;
                if parent_id != expected_parent {
                    return Err(format!(
                        "move {move_id} does not continue course line {line_id}"
                    ));
                }
                expected_parent = child_id;
            }
        }
        tx.execute(
            "DELETE FROM course_line_moves WHERE line_id = ?1",
            [line_id],
        )
        .map_err(|e| e.to_string())?;
        {
            let mut ins = tx
                .prepare(
                    "INSERT INTO course_line_moves (line_id, move_id, ply_index, is_required)
                     VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(|e| e.to_string())?;
            for (move_id, ply_index, is_required) in moves {
                ins.execute(rusqlite::params![
                    line_id,
                    move_id,
                    ply_index,
                    *is_required as i64
                ])
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn get_course_line_moves(&self, line_id: &str) -> Result<Vec<(i64, i32, bool)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT move_id, ply_index, is_required
                 FROM course_line_moves WHERE line_id = ?1 ORDER BY ply_index ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([line_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i32>(1)?,
                    row.get::<_, i64>(2)? != 0,
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// A move is weak when its 3 most recent review events contain at least
    /// 2 failures (rating 1, Again on the FSRS scale — Hard is a success) or
    /// any bot-play deviation. Failures age out of the window as newer
    /// successful reviews land.
    fn move_is_weak(&self, move_id: i64) -> Result<bool, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT rating, source FROM review_events
                 WHERE user_id = 'default_user'
                   AND target_type = 'repertoire_move'
                   AND target_id = ?1
                 ORDER BY created_at DESC, rowid DESC LIMIT 3",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([move_id.to_string()], |row| {
                Ok((row.get::<_, i32>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut failures = 0;
        for row in rows {
            let (rating, source) = row.map_err(|e| e.to_string())?;
            if source == "bot_deviation" {
                return Ok(true);
            }
            failures += i32::from(rating <= 1);
        }
        Ok(failures >= 2)
    }

    /// Compute the full set of weak `move_id`s in a single query using a window
    /// function over each move's 3 most recent `review_events`.
    fn weak_move_ids(&self) -> Result<std::collections::HashSet<i64>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "WITH recent AS (
                    SELECT target_id,
                           rating,
                           source,
                           ROW_NUMBER() OVER (
                               PARTITION BY target_id
                               ORDER BY created_at DESC, rowid DESC
                           ) AS rn
                    FROM review_events
                    WHERE user_id = 'default_user'
                      AND target_type = 'repertoire_move'
                 )
                 SELECT target_id
                 FROM recent
                 WHERE rn <= 3
                 GROUP BY target_id
                 HAVING SUM(CASE WHEN source = 'bot_deviation' THEN 1 ELSE 0 END) > 0
                     OR SUM(CASE WHEN rating <= 1 THEN 1 ELSE 0 END) >= 2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut set = std::collections::HashSet::new();
        for r in rows {
            if let Ok(mid) = r.map_err(|e| e.to_string())?.parse::<i64>() {
                set.insert(mid);
            }
        }
        Ok(set)
    }

    fn is_move_mastered(reps: u32, fsrs_stability: Option<f64>) -> bool {
        match fsrs_stability {
            Some(stability) => reps >= 2 && stability >= MASTERY_STABILITY_DAYS,
            None => reps >= 2,
        }
    }

    fn derive_line_status(
        required: u32,
        attempted: u32,
        passed: u32,
        mastered: u32,
        due: bool,
        weak: bool,
    ) -> &'static str {
        if required == 0 || attempted == 0 {
            "Undiscovered"
        } else if weak {
            "Weak"
        } else if passed < required {
            "Learning"
        } else if due {
            "Review Due"
        } else if mastered == required {
            "Mastered"
        } else {
            "Learned"
        }
    }

    fn accumulate_progress(progress: &mut CourseProgress, status: &str) {
        progress.total_lines += 1;
        match status {
            "Undiscovered" => {}
            "Learning" => progress.discovered_lines += 1,
            "Learned" => {
                progress.discovered_lines += 1;
                progress.learned_lines += 1;
            }
            "Mastered" => {
                progress.discovered_lines += 1;
                progress.learned_lines += 1;
                progress.mastered_lines += 1;
            }
            "Review Due" => {
                progress.discovered_lines += 1;
                progress.learned_lines += 1;
                progress.due_lines += 1;
            }
            "Weak" => {
                progress.discovered_lines += 1;
                progress.weak_lines += 1;
            }
            _ => {}
        }
    }

    pub fn course_line_status(&self, line_id: &str, today: &str) -> Result<String, String> {
        let line_exists = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM course_lines WHERE id = ?1)",
                [line_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())?
            != 0;
        if !line_exists {
            return Err(format!("course line not found: {line_id}"));
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT m.id, COALESCE(m.srs_reps, 0), COALESCE(m.srs_due_date, ''), m.fsrs_stability
                 FROM course_line_moves clm
                 JOIN repertoire_moves m ON m.id = clm.move_id
                 WHERE clm.line_id = ?1 AND clm.is_required = 1 AND m.is_my_move = 1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([line_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<f64>>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;

        let mut required = 0;
        let mut attempted = 0;
        let mut passed = 0;
        let mut mastered = 0;
        let mut due = false;
        let mut move_ids = Vec::new();
        for row in rows {
            let (move_id, reps, due_date, stability) = row.map_err(|e| e.to_string())?;
            required += 1;
            attempted += u32::from(reps > 0 || !due_date.is_empty());
            passed += u32::from(reps > 0);
            mastered += u32::from(Self::is_move_mastered(reps, stability));
            due |= due_date.is_empty() || due_date.as_str() <= today;
            move_ids.push(move_id);
        }

        // Weak outranks the SRS-derived statuses (except Undiscovered):
        // repeated recent failure is the more actionable signal.
        let mut weak = false;
        if required > 0 && attempted > 0 {
            for move_id in &move_ids {
                if self.move_is_weak(*move_id)? {
                    weak = true;
                    break;
                }
            }
        }

        Ok(Self::derive_line_status(required, attempted, passed, mastered, due, weak).to_string())
    }

    /// Compute `CourseProgress` for every course in the database in two batched
    /// SQL queries (eliminates the N+1+M storm on large multi-course catalogs).
    pub fn all_courses_progress(
        &self,
        today: &str,
    ) -> Result<std::collections::HashMap<String, CourseProgress>, String> {
        use std::collections::HashMap;
        let weak_moves = self.weak_move_ids()?;
        let mut out: HashMap<String, CourseProgress> = HashMap::new();
        for course in self.get_courses()? {
            out.insert(course.id, CourseProgress::default());
        }

        // Per-line accumulators: (course_id, required, attempted, passed, mastered, due, weak)
        struct LineAcc {
            course_id: String,
            required: u32,
            attempted: u32,
            passed: u32,
            mastered: u32,
            due: bool,
            weak: bool,
        }
        let mut lines: HashMap<String, LineAcc> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT cc.course_id, cl.id,
                        m.id, COALESCE(m.srs_reps, 0), COALESCE(m.srs_due_date, ''), m.fsrs_stability,
                        clm.is_required, m.is_my_move
                 FROM course_lines cl
                 JOIN course_chapters cc ON cc.id = cl.chapter_id
                 LEFT JOIN course_line_moves clm ON clm.line_id = cl.id
                 LEFT JOIN repertoire_moves m ON m.id = clm.move_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, u32>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<f64>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (course_id, line_id, move_id, reps, due_date, stability, is_req, is_my) =
                row.map_err(|e| e.to_string())?;
            let acc = lines.entry(line_id).or_insert_with(|| LineAcc {
                course_id,
                required: 0,
                attempted: 0,
                passed: 0,
                mastered: 0,
                due: false,
                weak: false,
            });
            if let Some(mid) = move_id {
                if is_req == Some(1) && is_my == Some(1) {
                    acc.required += 1;
                    acc.attempted += u32::from(reps > 0 || !due_date.is_empty());
                    acc.passed += u32::from(reps > 0);
                    acc.mastered += u32::from(Self::is_move_mastered(reps, stability));
                    acc.due |= due_date.is_empty() || due_date.as_str() <= today;
                    if weak_moves.contains(&mid) {
                        acc.weak = true;
                    }
                }
            }
        }

        for acc in lines.into_values() {
            let status = Self::derive_line_status(
                acc.required,
                acc.attempted,
                acc.passed,
                acc.mastered,
                acc.due,
                acc.required > 0 && acc.attempted > 0 && acc.weak,
            );
            if let Some(progress) = out.get_mut(&acc.course_id) {
                Self::accumulate_progress(progress, status);
            }
        }

        Ok(out)
    }

    /// Batched chapters + lines + derived status + move count for a single course.
    pub fn course_detail_rows(
        &self,
        course_id: &str,
        today: &str,
    ) -> Result<Vec<CourseDetailRow>, String> {
        use std::collections::HashMap;
        let weak_moves = self.weak_move_ids()?;
        let chapters = self.get_course_chapters(course_id)?;
        if chapters.is_empty() {
            return Ok(Vec::new());
        }

        struct LineState {
            title: String,
            total_moves: usize,
            required: u32,
            attempted: u32,
            passed: u32,
            mastered: u32,
            due: bool,
            weak: bool,
        }
        let mut by_chapter: HashMap<String, Vec<String>> = HashMap::new();
        let mut line_states: HashMap<String, LineState> = HashMap::new();

        let mut stmt = self
            .conn
            .prepare(
                "SELECT cl.chapter_id, cl.id, cl.title,
                        m.id, COALESCE(m.srs_reps, 0), COALESCE(m.srs_due_date, ''), m.fsrs_stability,
                        clm.is_required, m.is_my_move
                 FROM course_lines cl
                 JOIN course_chapters cc ON cc.id = cl.chapter_id
                 LEFT JOIN course_line_moves clm ON clm.line_id = cl.id
                 LEFT JOIN repertoire_moves m ON m.id = clm.move_id
                 WHERE cc.course_id = ?1
                 ORDER BY cl.sort_order ASC, cl.title COLLATE NOCASE ASC, cl.id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([course_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, u32>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<f64>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (chapter_id, line_id, title, move_id, reps, due_date, stability, is_req, is_my) =
                row.map_err(|e| e.to_string())?;
            let state = line_states.entry(line_id.clone()).or_insert_with(|| {
                by_chapter
                    .entry(chapter_id)
                    .or_default()
                    .push(line_id.clone());
                LineState {
                    title,
                    total_moves: 0,
                    required: 0,
                    attempted: 0,
                    passed: 0,
                    mastered: 0,
                    due: false,
                    weak: false,
                }
            });
            if let Some(mid) = move_id {
                state.total_moves += 1;
                if is_req == Some(1) && is_my == Some(1) {
                    state.required += 1;
                    state.attempted += u32::from(reps > 0 || !due_date.is_empty());
                    state.passed += u32::from(reps > 0);
                    state.mastered += u32::from(Self::is_move_mastered(reps, stability));
                    state.due |= due_date.is_empty() || due_date.as_str() <= today;
                    if weak_moves.contains(&mid) {
                        state.weak = true;
                    }
                }
            }
        }

        let mut out = Vec::new();
        for chapter in chapters {
            out.push(CourseDetailRow {
                id: String::new(),
                title: chapter.title,
                status: String::new(),
                move_count: 0,
                is_chapter: true,
            });
            if let Some(line_ids) = by_chapter.get(&chapter.id) {
                for line_id in line_ids {
                    if let Some(st) = line_states.get(line_id) {
                        let status = Self::derive_line_status(
                            st.required,
                            st.attempted,
                            st.passed,
                            st.mastered,
                            st.due,
                            st.required > 0 && st.attempted > 0 && st.weak,
                        );
                        out.push(CourseDetailRow {
                            id: line_id.clone(),
                            title: st.title.clone(),
                            status: status.to_string(),
                            move_count: st.total_moves,
                            is_chapter: false,
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn course_progress(&self, course_id: &str, today: &str) -> Result<CourseProgress, String> {
        if self.get_course(course_id)?.is_none() {
            return Err(format!("course not found: {course_id}"));
        }
        let mut progress = CourseProgress::default();
        for row in self.course_detail_rows(course_id, today)? {
            if !row.is_chapter {
                Self::accumulate_progress(&mut progress, &row.status);
            }
        }
        Ok(progress)
    }

    pub fn get_smart_session_lines(
        &self,
        course_id: Option<&str>,
        mode: &str,
        today: &str,
        limit: usize,
    ) -> Result<Vec<String>, String> {
        let mode_norm = mode.trim().to_ascii_lowercase();
        if !matches!(mode_norm.as_str(), "review_due" | "learn_new" | "mistakes") {
            return Err(format!(
                "invalid smart session mode '{mode}' (expected: review_due, learn_new, mistakes)"
            ));
        }
        if limit == 0 {
            return Ok(Vec::new());
        }

        use std::collections::HashMap;
        let weak_moves = self.weak_move_ids()?;

        struct LineAcc {
            course_source: String,
            required: u32,
            relevant_move_ids: Vec<i64>,
            attempted: u32,
            passed: u32,
            mastered: u32,
            due: bool,
            weak: bool,
        }

        let mut ordered_ids: Vec<String> = Vec::new();
        let mut states: HashMap<String, LineAcc> = HashMap::new();

        let sql = if course_id.is_some() {
            "SELECT cl.id, c.source,
                    m.id, COALESCE(m.srs_reps, 0), COALESCE(m.srs_due_date, ''), m.fsrs_stability,
                    clm.is_required, m.is_my_move
             FROM course_lines cl
             JOIN course_chapters cc ON cc.id = cl.chapter_id
             JOIN courses c ON c.id = cc.course_id
             LEFT JOIN course_line_moves clm ON clm.line_id = cl.id
             LEFT JOIN repertoire_moves m ON m.id = clm.move_id
             WHERE c.id = ?1
             ORDER BY c.title COLLATE NOCASE ASC, c.id ASC,
                      cc.sort_order ASC, cc.title COLLATE NOCASE ASC, cc.id ASC,
                      cl.sort_order ASC, cl.title COLLATE NOCASE ASC, cl.id ASC"
        } else {
            "SELECT cl.id, c.source,
                    m.id, COALESCE(m.srs_reps, 0), COALESCE(m.srs_due_date, ''), m.fsrs_stability,
                    clm.is_required, m.is_my_move
             FROM course_lines cl
             JOIN course_chapters cc ON cc.id = cl.chapter_id
             JOIN courses c ON c.id = cc.course_id
             LEFT JOIN course_line_moves clm ON clm.line_id = cl.id
             LEFT JOIN repertoire_moves m ON m.id = clm.move_id
             ORDER BY c.title COLLATE NOCASE ASC, c.id ASC,
                      cc.sort_order ASC, cc.title COLLATE NOCASE ASC, cc.id ASC,
                      cl.sort_order ASC, cl.title COLLATE NOCASE ASC, cl.id ASC"
        };

        let mut stmt = self.conn.prepare(sql).map_err(|e| e.to_string())?;
        let map_row = |row: &rusqlite::Row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, u32>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<f64>>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, Option<i64>>(7)?,
            ))
        };
        let rows: Vec<_> = if let Some(cid) = course_id {
            stmt.query_map([cid], map_row)
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        } else {
            stmt.query_map([], map_row)
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };

        for (line_id, course_source, move_id, reps, due_date, stability, is_req, is_my) in rows {
            let acc = states.entry(line_id.clone()).or_insert_with(|| {
                ordered_ids.push(line_id.clone());
                LineAcc {
                    course_source,
                    required: 0,
                    relevant_move_ids: Vec::new(),
                    attempted: 0,
                    passed: 0,
                    mastered: 0,
                    due: false,
                    weak: false,
                }
            });
            if let Some(mid) = move_id {
                if is_req == Some(1) && is_my == Some(1) {
                    let relevant = match mode_norm.as_str() {
                        "review_due" => {
                            due_date.is_empty()
                                || due_date.as_str() <= today
                                || weak_moves.contains(&mid)
                        }
                        "learn_new" => reps == 0 || !Self::is_move_mastered(reps, stability),
                        "mistakes" => true,
                        _ => false,
                    };
                    if relevant {
                        acc.relevant_move_ids.push(mid);
                    }
                    acc.required += 1;
                    acc.attempted += u32::from(reps > 0 || !due_date.is_empty());
                    acc.passed += u32::from(reps > 0);
                    acc.mastered += u32::from(Self::is_move_mastered(reps, stability));
                    acc.due |= due_date.is_empty() || due_date.as_str() <= today;
                    if weak_moves.contains(&mid) {
                        acc.weak = true;
                    }
                }
            }
        }

        let mut ranked: Vec<(u8, String)> = Vec::new();
        for line_id in ordered_ids {
            let Some(acc) = states.get(&line_id) else {
                continue;
            };
            let status = Self::derive_line_status(
                acc.required,
                acc.attempted,
                acc.passed,
                acc.mastered,
                acc.due,
                acc.required > 0 && acc.attempted > 0 && acc.weak,
            );
            let priority = match mode_norm.as_str() {
                "review_due" => match status {
                    "Weak" => Some(0),
                    "Review Due" => Some(1),
                    _ => None,
                },
                "learn_new" => match status {
                    "Learning" => Some(0),
                    "Undiscovered" => Some(1),
                    _ => None,
                },
                "mistakes" => {
                    if acc.course_source == "mistake" {
                        match status {
                            "Weak" => Some(0),
                            "Review Due" => Some(1),
                            "Learning" => Some(2),
                            "Undiscovered" => Some(3),
                            _ => None,
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(p) = priority {
                ranked.push((p, line_id));
            }
        }

        ranked.sort_by_key(|(priority, _)| *priority);
        // Practiced lines whose spaced line review is due come first in Review Due.
        let mut candidate_ids: Vec<String> = if mode_norm == "review_due" {
            self.due_review_line_ids(course_id, today)?
        } else {
            Vec::new()
        };
        candidate_ids.extend(ranked.into_iter().map(|(_, line_id)| line_id));
        let candidates = candidate_ids
            .into_iter()
            .filter_map(|line_id| {
                states
                    .get(&line_id)
                    .map(|state| (line_id, state.relevant_move_ids.clone()))
            })
            .collect();
        Ok(select_lines_with_unique_moves(candidates, limit))
    }

    /// How many lines `get_smart_session_lines(course_id, "review_due", today, limit)`
    /// returns. Classifies lines in SQL, so it never loads the whole repertoire
    /// (hundreds of thousands of rows with long line ids) into memory. Move dedupe only
    /// reorders the session (skipped lines still fill spare slots), so the count holds.
    pub fn count_review_due_lines(
        &self,
        course_id: Option<&str>,
        today: &str,
        limit: usize,
    ) -> Result<usize, String> {
        let weak: Vec<String> = self
            .weak_move_ids()?
            .into_iter()
            .map(|id| id.to_string())
            .collect();
        let weak_list = if weak.is_empty() {
            "NULL".to_string()
        } else {
            weak.join(",")
        };
        let sql = format!(
            "SELECT line_id FROM (
                SELECT clm.line_id,
                       SUM(rq) AS required,
                       SUM(rq AND (reps > 0 OR due <> '')) AS attempted,
                       SUM(rq AND reps > 0) AS passed,
                       MAX(rq AND (due = '' OR due <= ?1)) AS is_due,
                       MAX(rq AND mid IN ({weak_list})) AS weak
                FROM (
                    SELECT clm.line_id, m.id AS mid,
                           (clm.is_required = 1 AND m.is_my_move = 1) AS rq,
                           COALESCE(m.srs_reps, 0) AS reps,
                           COALESCE(m.srs_due_date, '') AS due
                    FROM course_line_moves clm
                    JOIN repertoire_moves m ON m.id = clm.move_id
                    JOIN course_lines cl ON cl.id = clm.line_id
                    JOIN course_chapters cc ON cc.id = cl.chapter_id
                    WHERE ?2 IS NULL OR cc.course_id = ?2
                ) clm
                GROUP BY clm.line_id
             )
             WHERE required > 0 AND attempted > 0
               AND (weak OR (passed >= required AND is_due))"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mut ids: std::collections::HashSet<String> = stmt
            .query_map(rusqlite::params![today, course_id], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        ids.extend(self.due_review_line_ids(course_id, today)?);
        Ok(ids.len().min(limit))
    }

    /// Stored puzzles grouped by their theme string: (themes csv, count).
    pub fn puzzle_theme_groups(&self) -> Result<Vec<(String, u32)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT theme, COUNT(*) FROM puzzles GROUP BY theme")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }

    pub fn insert_review_event(&mut self, event: &ReviewEventRecord) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO review_events
                 (id, user_id, target_type, target_id, rating, source, course_id, line_id, move_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![
                    event.id,
                    event.user_id,
                    event.target_type,
                    event.target_id,
                    event.rating,
                    event.source,
                    event.course_id,
                    event.line_id,
                    event.move_id,
                    event.created_at
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_review_events_for_target(
        &self,
        target_type: &str,
        target_id: &str,
    ) -> Result<Vec<ReviewEventRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, user_id, target_type, target_id, rating, source,
                        course_id, line_id, move_id, created_at
                 FROM review_events
                 WHERE target_type = ?1 AND target_id = ?2
                 ORDER BY created_at DESC, rowid DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![target_type, target_id], |row| {
                Ok(ReviewEventRecord {
                    id: row.get(0)?,
                    user_id: row.get(1)?,
                    target_type: row.get(2)?,
                    target_id: row.get(3)?,
                    rating: row.get(4)?,
                    source: row.get(5)?,
                    course_id: row.get(6)?,
                    line_id: row.get(7)?,
                    move_id: row.get(8)?,
                    created_at: row.get(9)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn is_synced(&self, source: &str, external_id: &str) -> bool {
        self.conn
            .query_row(
                "SELECT 1 FROM game_sync WHERE source = ?1 AND external_id = ?2",
                rusqlite::params![source, external_id],
                |_| Ok(()),
            )
            .is_ok()
    }

    pub fn mark_synced(
        &mut self,
        source: &str,
        external_id: &str,
        synced_at: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO game_sync (source, external_id, synced_at) VALUES (?1, ?2, ?3)",
                rusqlite::params![source, external_id, synced_at],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

impl TrainingStore for SqliteStore {
    fn bootstrap(&mut self) -> Result<(), String> {
        let skip_legacy_opening_lines = self.table_exists("opening_lines_legacy");
        for stmt in schema_bootstrap_statements() {
            if skip_legacy_opening_lines
                && stmt.contains("CREATE TABLE IF NOT EXISTS opening_lines")
            {
                continue;
            }
            self.conn.execute(stmt, []).map_err(|e| e.to_string())?;
        }
        // Databases created before the FSRS or tactical migrations lack these columns;
        // CREATE TABLE IF NOT EXISTS cannot add them.
        for stmt in [
            "ALTER TABLE repertoire_moves ADD COLUMN fsrs_stability REAL",
            "ALTER TABLE repertoire_moves ADD COLUMN fsrs_difficulty REAL",
            "ALTER TABLE repertoire_moves ADD COLUMN fsrs_last_review TEXT",
            "ALTER TABLE positions ADD COLUMN best_move TEXT",
            "ALTER TABLE positions ADD COLUMN tactical_theme TEXT",
            "ALTER TABLE positions ADD COLUMN tactical_note TEXT",
            "ALTER TABLE positions ADD COLUMN eval_cp INTEGER",
            "ALTER TABLE positions ADD COLUMN analysis_run_id TEXT",
            "ALTER TABLE puzzles ADD COLUMN source TEXT NOT NULL DEFAULT 'lichess'",
        ] {
            if let Err(e) = self.conn.execute(stmt, []) {
                if !e.to_string().contains("duplicate column name") {
                    return Err(e.to_string());
                }
            }
        }
        self.init_insights_schema()?;
        self.ensure_drill_tables()?;
        self.migrate_sm2_to_fsrs()?;
        self.backfill_uncategorized_course_lines()?;
        self.init_own_puzzles()?;
        self.init_game_reviews()?;
        self.init_practice_stats()?;
        self.init_position_motifs()?;
        self.init_analysis_runs()?;
        self.init_player_stats()?;
        self.ensure_progress_tables()?;
        self.init_line_extras()?;
        self.init_drill_timing()?;
        self.migrate_fen_keys()?;
        Ok(())
    }

    fn insert_opening_line(&mut self, line: &OpeningLineRecord) -> Result<(), String> {
        let line_uci_str = serialize_line_uci(&line.line_uci);
        self.conn.execute(
            "INSERT INTO opening_lines (id, user_id, opening_name, start_fen, line_uci, source, confidence,
                                        srs_interval, srs_ease, srs_reps, srs_due_date, side)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
                confidence = excluded.confidence,
                line_uci = excluded.line_uci,
                opening_name = excluded.opening_name,
                srs_interval = excluded.srs_interval,
                srs_ease = excluded.srs_ease,
                srs_reps = excluded.srs_reps,
                srs_due_date = excluded.srs_due_date,
                side = excluded.side",
            rusqlite::params![
                line.id,
                line.user_id,
                line.opening_name,
                line.start_fen,
                line_uci_str,
                line.source,
                line.confidence,
                line.srs_interval,
                line.srs_ease,
                line.srs_reps,
                line.srs_due_date,
                line.side
            ],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn insert_position(&mut self, position: &PositionRecord) -> Result<(), String> {
        // A plain re-import (no analysis fields and no analysis run) keeps the stored
        // analysis and the run it came from; any analysis write replaces all of it,
        // including a failed ply that clears its old results under the new run.
        const PLAIN_IMPORT: &str =
            "(excluded.analysis_run_id IS NULL AND excluded.eval_cp IS NULL \
             AND excluded.centipawn_loss IS NULL AND excluded.mistake_class IS NULL)";
        let sql = format!(
                "INSERT INTO positions
                 (id, game_id, ply, fen, played_move, centipawn_loss, mistake_class,
                  best_move, tactical_theme, tactical_note, eval_cp, analysis_run_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(id) DO UPDATE SET
                    fen = excluded.fen,
                    played_move = excluded.played_move,
                    centipawn_loss = CASE WHEN {PLAIN_IMPORT} THEN positions.centipawn_loss ELSE excluded.centipawn_loss END,
                    mistake_class = CASE WHEN {PLAIN_IMPORT} THEN positions.mistake_class ELSE excluded.mistake_class END,
                    best_move = CASE WHEN {PLAIN_IMPORT} THEN positions.best_move ELSE excluded.best_move END,
                    tactical_theme = CASE WHEN {PLAIN_IMPORT} THEN positions.tactical_theme ELSE excluded.tactical_theme END,
                    tactical_note = CASE WHEN {PLAIN_IMPORT} THEN positions.tactical_note ELSE excluded.tactical_note END,
                    eval_cp = CASE WHEN {PLAIN_IMPORT} THEN positions.eval_cp ELSE excluded.eval_cp END,
                    analysis_run_id = CASE WHEN {PLAIN_IMPORT} THEN positions.analysis_run_id ELSE excluded.analysis_run_id END"
        );
        self.conn
            .execute(
                &sql,
                rusqlite::params![
                    position.id,
                    position.game_id,
                    position.ply,
                    position.fen,
                    position.played_move,
                    position.centipawn_loss,
                    position.mistake_class,
                    position.best_move,
                    position.tactical_theme,
                    position.tactical_note,
                    position.eval_cp,
                    position.analysis_run_id
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn insert_training_event(&mut self, event: &TrainingEventRecord) -> Result<(), String> {
        self.conn.execute(
            "INSERT INTO training_events (id, user_id, kind, target_id, outcome, score_delta, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                event.id,
                event.user_id,
                event.kind,
                event.target_id,
                event.outcome,
                event.score_delta,
                event.created_at
            ],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }
}

pub fn schema_bootstrap_statements() -> Vec<&'static str> {
    SQLITE_SCHEMA.to_vec()
}

pub fn serialize_line_uci(moves: &[String]) -> String {
    moves.join(" ")
}

pub fn parse_line_uci(line: &str) -> Vec<String> {
    line.split_whitespace().map(|m| m.to_string()).collect()
}

/// Add `column` (with its SQL type/default `decl`) to `table` unless it is already there.
/// Two processes can open an old database at once and both see the column missing; the
/// loser's ALTER then fails with "duplicate column name", which is treated as success.
pub(crate) fn add_column_if_missing(
    conn: &rusqlite::Connection,
    table: &str,
    column: &str,
    decl: &str,
) -> Result<(), String> {
    let has: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
            [table, column],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| e.to_string())?
        > 0;
    if has {
        return Ok(());
    }
    match conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}")) {
        Ok(()) => Ok(()),
        Err(e) if e.to_string().contains("duplicate column name") => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Normalize a FEN for transposition keys: keep board/side/castling, keep the en passant
/// square only when a capture is actually possible, and zero the clocks.
pub fn normalize_fen(fen: &str) -> String {
    use shakmaty::{CastlingMode, Chess, EnPassantMode};

    if let Ok(parsed) = fen.parse::<shakmaty::fen::Fen>() {
        if let Ok(position) = parsed.into_position::<Chess>(CastlingMode::Standard) {
            let legal_fen =
                shakmaty::fen::Fen::from_position(position, EnPassantMode::Legal).to_string();
            let fields: Vec<&str> = legal_fen.split_whitespace().take(4).collect();
            return format!("{} 0 1", fields.join(" "));
        }
    }
    // Keep this key helper tolerant of legacy/test placeholders that are not FENs.
    let fields: Vec<&str> = fen.split_whitespace().take(4).collect();
    format!("{} 0 1", fields.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_and_parses_line_uci() {
        let line = vec!["e2e4".to_string(), "c7c5".to_string(), "g1f3".to_string()];
        let serialized = serialize_line_uci(&line);
        assert_eq!(serialized, "e2e4 c7c5 g1f3");
        assert_eq!(parse_line_uci(&serialized), line);
    }

    #[test]
    fn exposes_non_empty_schema() {
        assert!(!schema_bootstrap_statements().is_empty());
    }

    #[test]
    fn sqlite_store_flow() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        store.run_migrations().unwrap();

        let game = GameRecord {
            id: "game1".to_string(),
            source: "lichess".to_string(),
            white: "player1".to_string(),
            black: "player2".to_string(),
            result: Some("1-0".to_string()),
            eco: Some("B01".to_string()),
            pgn: "1. e4 d5".to_string(),
            played_at: Some("2026-06-12".to_string()),
        };
        store.insert_game(&game).unwrap();

        let pos = PositionRecord {
            id: "pos1".to_string(),
            game_id: "game1".to_string(),
            ply: 1,
            fen: "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1".to_string(),
            played_move: "d5".to_string(),
            centipawn_loss: None,
            mistake_class: None,
            best_move: None,
            tactical_theme: None,
            tactical_note: None,
            eval_cp: None,
            analysis_run_id: None,
        };
        store.insert_position(&pos).unwrap();

        let games = store.get_games().unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "game1");

        let positions = store.get_positions_for_game("game1").unwrap();
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0].id, "pos1");
        assert_eq!(positions[0].centipawn_loss, None);

        let unreviewed = store.get_unreviewed_games_count().unwrap();
        assert_eq!(unreviewed, 1);
    }

    #[test]
    fn plain_reimport_keeps_analysis_but_an_analysis_write_replaces_it() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        store.run_migrations().unwrap();
        store
            .insert_game(&GameRecord {
                id: "g".to_string(),
                source: "pgn".to_string(),
                white: "a".to_string(),
                black: "b".to_string(),
                result: None,
                eco: None,
                pgn: "1. e4".to_string(),
                played_at: None,
            })
            .unwrap();
        let plain = PositionRecord {
            id: "g_1".to_string(),
            game_id: "g".to_string(),
            ply: 1,
            fen: "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_string(),
            played_move: "e4".to_string(),
            centipawn_loss: None,
            mistake_class: None,
            best_move: None,
            tactical_theme: None,
            tactical_note: None,
            eval_cp: None,
            analysis_run_id: None,
        };
        let analysed = PositionRecord {
            centipawn_loss: Some(12),
            mistake_class: Some("Good".to_string()),
            best_move: Some("d2d4".to_string()),
            eval_cp: Some(30),
            analysis_run_id: Some("run1".to_string()),
            ..plain.clone()
        };
        store.insert_position(&analysed).unwrap();

        // Importing the same PGN again must not erase the analysis or its provenance.
        store.insert_position(&plain).unwrap();
        let p = &store.get_positions_for_game("g").unwrap()[0];
        assert_eq!(p.centipawn_loss, Some(12));
        assert_eq!(p.eval_cp, Some(30));
        assert_eq!(p.analysis_run_id.as_deref(), Some("run1"));

        // A failed ply in a new run clears the old results and records the new run.
        let failed = PositionRecord {
            analysis_run_id: Some("run2".to_string()),
            ..plain.clone()
        };
        store.insert_position(&failed).unwrap();
        let p = &store.get_positions_for_game("g").unwrap()[0];
        assert_eq!(p.centipawn_loss, None);
        assert_eq!(p.best_move, None);
        assert_eq!(p.analysis_run_id.as_deref(), Some("run2"));
    }

    #[test]
    fn dedup_lichess_sync() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        assert!(!store.is_game_synced("abc123"));
        store.mark_game_synced("abc123", "2026-06-12").unwrap();
        assert!(store.is_game_synced("abc123"));
        store.mark_game_synced("abc123", "2026-06-12").unwrap(); // idempotent
    }

    #[test]
    fn puzzle_insert_and_fetch() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        let puzzle = PuzzleRecord {
            id: "puzzle1".to_string(),
            fen: "r1bqkb1r/pppp1ppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3".to_string(),
            solution_uci: "d8f6".to_string(),
            theme: "fork".to_string(),
            difficulty: 1400,
        };
        store.insert_puzzle(&puzzle).unwrap();

        let fetched = store
            .get_next_puzzle(1600)
            .unwrap()
            .expect("should have puzzle");
        assert_eq!(fetched.id, "puzzle1");
        assert!(store.get_next_puzzle(1000).unwrap().is_none());
    }

    #[test]
    fn opening_tree_parent_child() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        let node = OpeningNode {
            id: "root_e4".to_string(),
            parent_id: None,
            move_uci: "e2e4".to_string(),
            move_san: "e4".to_string(),
            fen: "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1".to_string(),
            eco: Some("B00".to_string()),
            opening_name: Some("King's Pawn".to_string()),
            master_games: 10000,
            white_wins: 4200,
            draws: 2800,
            black_wins: 3000,
        };
        store.insert_opening_node(&node).unwrap();

        let children = store.get_children(None).unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].move_san, "e4");
    }

    #[test]
    fn add_column_if_missing_is_idempotent_and_tolerates_a_lost_race() {
        let store = SqliteStore::new_in_memory().unwrap();
        store
            .conn
            .execute_batch("CREATE TABLE t (a INTEGER)")
            .unwrap();
        add_column_if_missing(&store.conn, "t", "b", "TEXT").unwrap();
        add_column_if_missing(&store.conn, "t", "b", "TEXT").unwrap();
        // Another process added it between our check and our ALTER: the ALTER fails
        // with "duplicate column name", which must count as success.
        let err = store
            .conn
            .execute_batch("ALTER TABLE t ADD COLUMN b TEXT")
            .unwrap_err();
        assert!(err.to_string().contains("duplicate column name"));
        let cols: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM pragma_table_info('t')", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(cols, 2);
    }

    #[test]
    fn normalize_fen_drops_clocks() {
        let fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 3 7";
        assert_eq!(
            normalize_fen(fen),
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1"
        );
    }

    #[test]
    fn normalize_fen_removes_uncapturable_en_passant_square() {
        let after_e4_ep = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
        let after_e4_no_ep = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        assert_eq!(normalize_fen(after_e4_ep), normalize_fen(after_e4_no_ep));
    }

    #[test]
    fn repertoire_tree_insert_and_lookup() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";

        let root = store.ensure_repertoire_node(start, "White").unwrap();
        let child = store.ensure_repertoire_node(after_e4, "White").unwrap();
        assert_ne!(root, child);
        // idempotent: same fen+side returns same id
        assert_eq!(store.ensure_repertoire_node(start, "White").unwrap(), root);
        // same fen, other side is a different node
        assert_ne!(store.ensure_repertoire_node(start, "Black").unwrap(), root);
        let after_e4_phantom_ep = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
        assert_eq!(
            store
                .ensure_repertoire_node(after_e4_phantom_ep, "White")
                .unwrap(),
            child
        );

        let (edge, was_new) = store
            .insert_repertoire_move(root, child, "e2e4", "e4", true, "manual")
            .unwrap();
        assert!(was_new);
        let (edge2, was_new2) = store
            .insert_repertoire_move(root, child, "e2e4", "e4", true, "pgn")
            .unwrap();
        assert_eq!(edge, edge2);
        assert!(!was_new2);

        let moves = store.get_repertoire_moves_from(start, "White").unwrap();
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].uci, "e2e4");
        assert_eq!(moves[0].san, "e4");
        assert!(moves[0].is_my_move);
        assert_eq!(moves[0].parent_fen, start);
        assert_eq!(moves[0].srs_due_date, "");
        assert!(store
            .get_repertoire_moves_from(after_e4, "White")
            .unwrap()
            .is_empty());

        // node side + fen round-trips; missing id yields None
        assert_eq!(
            store.get_node_side_and_fen(root).unwrap(),
            Some(("White".to_string(), normalize_fen(start)))
        );
        assert_eq!(store.get_node_side_and_fen(999_999).unwrap(), None);
    }

    #[test]
    fn due_moves_and_srs_update() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let a = store
            .ensure_repertoire_node("fenA w KQkq - 0 1", "White")
            .unwrap();
        let b = store
            .ensure_repertoire_node("fenB b KQkq - 0 1", "White")
            .unwrap();
        let c = store
            .ensure_repertoire_node("fenC w KQkq - 0 1", "White")
            .unwrap();
        let (mine, _) = store
            .insert_repertoire_move(a, b, "e2e4", "e4", true, "manual")
            .unwrap();
        let (_theirs, _) = store
            .insert_repertoire_move(b, c, "e7e5", "e5", false, "manual")
            .unwrap();

        // '' due date counts as due; opponent edges never appear
        let due = store.get_due_repertoire_moves("2026-07-01").unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, mine);
        assert_eq!(
            store.get_due_repertoire_move_count("2026-07-01").unwrap(),
            1
        );

        store
            .update_repertoire_move_srs(mine, 6.0, 2.6, 2, "2026-07-10")
            .unwrap();
        assert!(store
            .get_due_repertoire_moves("2026-07-01")
            .unwrap()
            .is_empty());
        let rec = store.get_repertoire_move(mine).unwrap().unwrap();
        assert!((rec.srs_interval - 6.0).abs() < 0.01);
        assert_eq!(rec.srs_reps, 2);
        assert_eq!(rec.srs_due_date, "2026-07-10");
        // due again on its due date
        assert_eq!(
            store.get_due_repertoire_moves("2026-07-10").unwrap().len(),
            1
        );
    }

    #[test]
    fn game_sync_dedup_per_source() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        assert!(!store.is_synced("chesscom", "g1"));
        store.mark_synced("chesscom", "g1", "2026-07-01").unwrap();
        assert!(store.is_synced("chesscom", "g1"));
        assert!(!store.is_synced("lichess", "g1")); // keyed by (source, id)
        store.mark_synced("chesscom", "g1", "2026-07-01").unwrap(); // idempotent
    }

    #[test]
    fn lichess_sync_migrates_to_game_sync() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        // Simulate a database created by an older binary with lichess_sync table
        store
            .conn
            .execute(
                "CREATE TABLE lichess_sync (game_id TEXT PRIMARY KEY, synced_at TEXT NOT NULL)",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO lichess_sync (game_id, synced_at) VALUES ('oldgame', '2026-06-01')",
                [],
            )
            .unwrap();
        store.run_migrations().unwrap();
        assert!(store.is_synced("lichess", "oldgame"));
        // lichess_sync table is gone
        let gone: bool = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='lichess_sync'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
            == 0;
        assert!(gone);
        store.run_migrations().unwrap(); // idempotent
    }

    #[test]
    fn retire_opening_lines_renames_table() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        assert!(store.opening_lines_table_exists());
        store.retire_opening_lines().unwrap();
        assert!(!store.opening_lines_table_exists());
        store.retire_opening_lines().unwrap(); // idempotent, no error
        assert_eq!(store.repertoire_move_count().unwrap(), 0);
    }

    fn add_test_course(
        store: &mut SqliteStore,
        root_node_id: i64,
    ) -> (CourseRecord, CourseChapterRecord, CourseLineRecord) {
        let course = CourseRecord {
            id: "course".to_string(),
            title: "Course".to_string(),
            description: "Description".to_string(),
            side: "White".to_string(),
            source: "personal".to_string(),
            tags: "e4".to_string(),
            thumbnail_fen: "startpos".to_string(),
        };
        let chapter = CourseChapterRecord {
            id: "chapter".to_string(),
            course_id: course.id.clone(),
            title: "Chapter".to_string(),
            description: String::new(),
            sort_order: 10,
        };
        let line = CourseLineRecord {
            id: "line".to_string(),
            chapter_id: chapter.id.clone(),
            title: "Line".to_string(),
            description: String::new(),
            root_node_id,
            sort_order: 20,
            pgn: Some("1. e4 e5".to_string()),
        };
        store.insert_course(&course).unwrap();
        store.insert_course_chapter(&chapter).unwrap();
        store.insert_course_line(&line).unwrap();
        (course, chapter, line)
    }

    fn add_review_event(
        store: &mut SqliteStore,
        id: &str,
        move_id: i64,
        rating: i32,
        source: &str,
        created_at: &str,
    ) {
        store
            .insert_review_event(&ReviewEventRecord {
                id: id.to_string(),
                user_id: "default_user".to_string(),
                target_type: "repertoire_move".to_string(),
                target_id: move_id.to_string(),
                rating,
                source: source.to_string(),
                course_id: None,
                line_id: None,
                move_id: Some(move_id),
                created_at: created_at.to_string(),
            })
            .unwrap();
    }

    #[test]
    fn course_line_status_derives_weak_from_recent_event_history() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let root = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let child = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let (move_id, _) = store
            .insert_repertoire_move(root, child, "e2e4", "e4", true, "manual")
            .unwrap();
        add_test_course(&mut store, root);
        store
            .set_course_line_moves("line", &[(move_id, 0, true)])
            .unwrap();
        store
            .update_repertoire_move_srs(move_id, 1.0, 2.5, 1, "2026-07-20")
            .unwrap();

        // Passed once, not due: Learned, and no events means never Weak.
        assert_eq!(
            store.course_line_status("line", "2026-07-10").unwrap(),
            "Learned"
        );

        // Two failures inside the 3-event window: Weak.
        add_review_event(&mut store, "e1", move_id, 1, "drill", "2026-07-08");
        add_review_event(&mut store, "e2", move_id, 1, "drill", "2026-07-09");
        assert_eq!(
            store.course_line_status("line", "2026-07-10").unwrap(),
            "Weak"
        );

        // Two later passes push the failures out of the window: recovers.
        add_review_event(&mut store, "e3", move_id, 5, "drill", "2026-07-11");
        add_review_event(&mut store, "e4", move_id, 5, "drill", "2026-07-12");
        assert_eq!(
            store.course_line_status("line", "2026-07-10").unwrap(),
            "Learned"
        );

        // A bot deviation inside the window marks the line Weak on its own.
        add_review_event(&mut store, "e5", move_id, 1, "bot_deviation", "2026-07-13");
        assert_eq!(
            store.course_line_status("line", "2026-07-10").unwrap(),
            "Weak"
        );

        // An undiscovered line stays Undiscovered even with failure events.
        let child2 = store
            .ensure_repertoire_node("c w - - 0 1", "White")
            .unwrap();
        let (move2, _) = store
            .insert_repertoire_move(child, child2, "e7e5", "e5", true, "manual")
            .unwrap();
        store
            .insert_course_line(&CourseLineRecord {
                id: "line2".to_string(),
                chapter_id: "chapter".to_string(),
                title: "Line 2".to_string(),
                description: String::new(),
                root_node_id: child,
                sort_order: 30,
                pgn: None,
            })
            .unwrap();
        store
            .set_course_line_moves("line2", &[(move2, 0, true)])
            .unwrap();
        add_review_event(&mut store, "f1", move2, 1, "drill", "2026-07-08");
        add_review_event(&mut store, "f2", move2, 1, "drill", "2026-07-09");
        assert_eq!(
            store.course_line_status("line2", "2026-07-10").unwrap(),
            "Undiscovered"
        );

        // Hard (rating 2) is a success on the FSRS scale: once discovered and
        // with the old failures pushed out of the window, the line is not Weak.
        store
            .update_repertoire_move_srs(move2, 1.0, 2.5, 1, "2026-07-20")
            .unwrap();
        add_review_event(&mut store, "f3", move2, 2, "drill", "2026-07-14");
        add_review_event(&mut store, "f4", move2, 2, "drill", "2026-07-15");
        assert_eq!(
            store.course_line_status("line2", "2026-07-10").unwrap(),
            "Learned"
        );
    }

    #[test]
    fn ensure_uncategorized_chapter_creates_white_and_black_fallbacks() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        for (side, course_id, chapter_id) in [
            ("White", "uncategorized-white", "uncategorized-white-main"),
            ("Black", "uncategorized-black", "uncategorized-black-main"),
        ] {
            assert_eq!(
                store.ensure_uncategorized_chapter(side).unwrap(),
                chapter_id
            );
            assert_eq!(
                store.ensure_uncategorized_chapter(side).unwrap(),
                chapter_id
            );
            assert_eq!(store.get_course(course_id).unwrap().unwrap().side, side);
            let chapters = store.get_course_chapters(course_id).unwrap();
            assert_eq!(chapters.len(), 1);
            assert_eq!(chapters[0].id, chapter_id);
        }

        assert_eq!(
            store.ensure_uncategorized_chapter("Mixed").unwrap_err(),
            "course side must be White or Black"
        );
        assert!(store.ensure_uncategorized_chapter("white").is_err());
        assert_eq!(store.get_courses().unwrap().len(), 2);
    }

    #[test]
    fn course_chapter_line_crud_round_trip() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let root = store
            .ensure_repertoire_node("root w - - 0 1", "White")
            .unwrap();
        let (mut course, mut chapter, mut line) = add_test_course(&mut store, root);

        assert_eq!(store.get_courses().unwrap(), vec![course.clone()]);
        assert_eq!(
            store.get_course_chapters(&course.id).unwrap(),
            vec![chapter.clone()]
        );
        assert_eq!(
            store.get_course_lines(&chapter.id).unwrap(),
            vec![line.clone()]
        );

        course.title = "Updated Course".to_string();
        chapter.title = "Updated Chapter".to_string();
        line.title = "Updated Line".to_string();
        store.insert_course(&course).unwrap();
        store.insert_course_chapter(&chapter).unwrap();
        store.insert_course_line(&line).unwrap();
        assert_eq!(store.get_course(&course.id).unwrap(), Some(course.clone()));
        assert_eq!(
            store.get_course_chapter(&chapter.id).unwrap(),
            Some(chapter.clone())
        );
        assert_eq!(store.get_course_line(&line.id).unwrap(), Some(line.clone()));

        assert!(store.delete_course_line(&line.id).unwrap());
        assert!(store.get_course_lines(&chapter.id).unwrap().is_empty());
        store.insert_course_line(&line).unwrap();
        assert!(store.delete_course_chapter(&chapter.id).unwrap());
        assert!(store.get_course_lines(&chapter.id).unwrap().is_empty());
        store.insert_course_chapter(&chapter).unwrap();
        store.insert_course_line(&line).unwrap();
        assert!(store.delete_course(&course.id).unwrap());
        assert!(store.get_course_chapters(&course.id).unwrap().is_empty());
        assert_eq!(store.get_course(&course.id).unwrap(), None);
    }

    #[test]
    fn line_review_schedule_mistakes_weak_lines_log_and_backup() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(
            civil_from_days(day_number("2026-12-31").unwrap() + 1),
            "2027-01-01"
        );
        assert_eq!(
            civil_from_days(day_number("2028-02-28").unwrap() + 1),
            "2028-02-29"
        );
        assert_eq!(next_review_interval(0), 1);
        assert_eq!(next_review_interval(1), 3);
        assert_eq!(next_review_interval(120), 120);
        assert_eq!(line_run_outcome("practice", true, true), "Review passed");
        assert_eq!(line_run_outcome("drill", false, false), "Drill missed");

        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let a = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        add_test_course(&mut store, a);

        // Not practiced yet: scheduling is a no-op.
        store
            .record_line_run("line", LineRunKind::Lesson, true, "2026-01-01T00:00:00Z")
            .unwrap();
        let p = store
            .schedule_line_review("line", true, "2026-01-01")
            .unwrap();
        assert!(p.review_due_at.is_none());

        // First clean practice schedules 1 day out.
        store
            .record_line_run("line", LineRunKind::Practice, true, "2026-01-02T00:00:00Z")
            .unwrap();
        let p = store
            .schedule_line_review("line", true, "2026-01-02")
            .unwrap();
        assert_eq!(p.review_due_at.as_deref(), Some("2026-01-03"));
        assert_eq!((p.review_interval_days, p.review_passes), (1, 0));
        assert_eq!(line_status_label_on(Some(&p), "2026-01-02"), "Practiced");
        assert_eq!(line_review_text(Some(&p), "2026-01-02"), "Review tomorrow");
        assert!(store
            .due_review_line_ids(None, "2026-01-02")
            .unwrap()
            .is_empty());

        // Early clean practice keeps the schedule.
        let p = store
            .schedule_line_review("line", true, "2026-01-02")
            .unwrap();
        assert_eq!(p.review_due_at.as_deref(), Some("2026-01-03"));

        // Due: shows up everywhere, then an on-time clean review moves up the ladder.
        assert_eq!(line_status_label_on(Some(&p), "2026-01-05"), "Review due");
        assert_eq!(
            store
                .due_review_line_ids(Some("course"), "2026-01-05")
                .unwrap(),
            vec!["line"]
        );
        assert_eq!(
            store.course_review_due_counts("2026-01-05").unwrap()["course"],
            1
        );
        assert_eq!(
            store
                .get_smart_session_lines(Some("course"), "review_due", "2026-01-05", 5)
                .unwrap()[0],
            "line"
        );
        assert_eq!(
            store
                .count_review_due_lines(Some("course"), "2026-01-05", 5)
                .unwrap(),
            store
                .get_smart_session_lines(Some("course"), "review_due", "2026-01-05", 5)
                .unwrap()
                .len()
        );
        let p = store
            .schedule_line_review("line", true, "2026-01-05")
            .unwrap();
        assert_eq!((p.review_interval_days, p.review_passes), (3, 1));
        assert_eq!(p.review_due_at.as_deref(), Some("2026-01-08"));
        assert_eq!(line_review_text(Some(&p), "2026-01-05"), "Review in 3 days");

        // A missed review drops back to 1 day.
        let p = store
            .schedule_line_review("line", false, "2026-01-06")
            .unwrap();
        assert_eq!(
            (p.review_interval_days, p.review_due_at.as_deref()),
            (1, Some("2026-01-07"))
        );

        // Mistakes feed weak lines.
        assert!(store.weak_line_ids("course").unwrap().is_empty());
        let p = store
            .record_line_mistakes("line", 2, "2026-01-06T10:00:00Z")
            .unwrap();
        assert_eq!((p.mistakes_total, p.last_mistakes), (2, 2));
        let p = store
            .record_line_mistakes("line", 0, "2026-01-06T11:00:00Z")
            .unwrap();
        assert_eq!((p.mistakes_total, p.last_mistakes), (2, 0));
        assert_eq!(store.weak_line_ids("course").unwrap(), vec!["line"]);

        // Continue + readable log.
        let last = store.last_active_line().unwrap().unwrap();
        assert_eq!(
            (last.course_id.as_str(), last.line_id.as_str()),
            ("course", "line")
        );
        for (kind, target, created) in [
            ("repertoire_drill", "d4 d2d4", "2026-01-06T12:00:00Z"),
            (LINE_RUN_EVENT, "line", "2026-01-06T12:00:01Z"),
        ] {
            store
                .insert_training_event(&TrainingEventRecord {
                    id: format!("e-{created}"),
                    user_id: "default_user".into(),
                    kind: kind.into(),
                    target_id: target.into(),
                    outcome: "Practiced".into(),
                    score_delta: 10.0,
                    created_at: created.into(),
                })
                .unwrap();
        }
        let log = store.recent_training_log(10).unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].kind, LINE_RUN_EVENT);
        assert!(log[0].line_title.is_some() && log[0].course_title.is_some());

        // Backup writes a readable copy.
        let dir = std::env::temp_dir().join(format!("forge-backup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("copy.db");
        // In-memory DBs can still VACUUM INTO a file.
        store.backup_to(&dest).unwrap();
        let copy = SqliteStore::new(dest.to_str().unwrap()).unwrap();
        assert!(copy.line_progress("line").unwrap().is_some());
        drop(copy);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_progress_lesson_practice_reset_and_drill_records() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let a = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        add_test_course(&mut store, a);
        let s = store.course_learning_summaries().unwrap();
        assert_eq!(s["course"].line_total, 1);
        assert_eq!(s["course"].touched, 0);
        assert!(store.drillable_line_ids("course").unwrap().is_empty());
        assert_eq!(line_status_label(None), "New");

        store
            .touch_line_progress("line", "2026-01-01T00:00:00Z")
            .unwrap();
        let s = store.course_learning_summaries().unwrap();
        assert_eq!(s["course"].touched, 1);
        assert_eq!(s["course"].lessons_done, 0);

        // A lesson with a mistake does not complete it.
        let p = store
            .record_line_run("line", LineRunKind::Lesson, false, "2026-01-02T00:00:00Z")
            .unwrap();
        assert!(!p.lesson_done());
        assert_eq!(p.lesson_runs, 1);
        let p = store
            .record_line_run("line", LineRunKind::Lesson, true, "2026-01-03T00:00:00Z")
            .unwrap();
        assert!(p.lesson_done());
        assert_eq!(p.status_label(), "Lesson done");
        assert_eq!(store.drillable_line_ids("course").unwrap(), vec!["line"]);
        // A later failed run never clears completion.
        let p = store
            .record_line_run("line", LineRunKind::Lesson, false, "2026-01-04T00:00:00Z")
            .unwrap();
        assert_eq!(p.lesson_done_at.as_deref(), Some("2026-01-03T00:00:00Z"));
        let p = store
            .record_line_run("line", LineRunKind::Practice, true, "2026-01-05T00:00:00Z")
            .unwrap();
        assert_eq!(p.status_label(), "Practiced");
        let s = store.course_learning_summaries().unwrap();
        assert_eq!((s["course"].lessons_done, s["course"].practiced), (1, 1));
        assert_eq!(
            s["course"].last_activity.as_deref(),
            Some("2026-01-05T00:00:00Z")
        );
        assert_eq!(store.line_progress_for_course("course").unwrap().len(), 1);

        assert_eq!(store.drill_best_streak("course").unwrap(), 0);
        assert_eq!(store.record_drill_streak("course", 7, "t1").unwrap(), 7);
        assert_eq!(store.record_drill_streak("course", 3, "t2").unwrap(), 7);
        assert_eq!(store.record_drill_streak("course", 9, "t3").unwrap(), 9);

        store.reset_line_progress("line").unwrap();
        assert!(store.line_progress("line").unwrap().is_none());
        assert_eq!(store.drill_best_streak("course").unwrap(), 9);
        store.touch_line_progress("line", "t").unwrap();
        store.reset_course_progress("course").unwrap();
        assert!(store.line_progress("line").unwrap().is_none());
        assert_eq!(store.drill_best_streak("course").unwrap(), 0);
        store.touch_line_progress("line", "t").unwrap();
        store.record_drill_streak("course", 2, "t").unwrap();
        store.reset_all_learning_progress().unwrap();
        assert!(store.line_progress("line").unwrap().is_none());
        assert_eq!(store.drill_best_streak("course").unwrap(), 0);
    }

    #[test]
    fn course_last_activity_uses_course_or_line_attributed_events() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let a = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let b = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let (m, _) = store
            .insert_repertoire_move(a, b, "e2e4", "e4", true, "manual")
            .unwrap();
        add_test_course(&mut store, a);
        store
            .set_course_line_moves("line", &[(m, 0, true)])
            .unwrap();
        assert!(store.course_last_activity().unwrap().is_empty());
        // Shared-edge FSRS reviews don't count as course activity.
        store
            .conn
            .execute(
                "UPDATE repertoire_moves SET fsrs_last_review = '2026-01-02T03:04:05Z' WHERE id = ?1",
                [m],
            )
            .unwrap();
        assert!(store.course_last_activity().unwrap().is_empty());
        let event = |id: &str, ts: &str, course: Option<&str>| ReviewEventRecord {
            id: id.to_string(),
            user_id: "u".to_string(),
            target_type: "move".to_string(),
            target_id: m.to_string(),
            rating: 3,
            source: "drill".to_string(),
            course_id: course.map(str::to_string),
            line_id: Some("line".to_string()),
            move_id: Some(m),
            created_at: ts.to_string(),
        };
        // A drill with no selected course is attributed through its line.
        store
            .insert_review_event(&event("e0", "2026-02-15T00:00:00Z", None))
            .unwrap();
        assert_eq!(
            store
                .course_last_activity()
                .unwrap()
                .get("course")
                .map(String::as_str),
            Some("2026-02-15T00:00:00Z")
        );
        for (id, ts) in [
            ("e1", "2026-03-01T00:00:00Z"),
            ("e2", "2026-02-01T00:00:00Z"),
        ] {
            store
                .insert_review_event(&event(id, ts, Some("course")))
                .unwrap();
        }
        assert_eq!(
            store
                .course_last_activity()
                .unwrap()
                .get("course")
                .map(String::as_str),
            Some("2026-03-01T00:00:00Z")
        );
    }

    #[test]
    fn course_line_moves_for_course_returns_ordered_sans() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let a = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let b = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let c = store
            .ensure_repertoire_node("c w - - 0 1", "White")
            .unwrap();
        let (m1, _) = store
            .insert_repertoire_move(a, b, "e2e4", "e4", true, "manual")
            .unwrap();
        let (m2, _) = store
            .insert_repertoire_move(b, c, "e7e5", "e5", false, "manual")
            .unwrap();
        add_test_course(&mut store, a);
        store
            .set_course_line_moves("line", &[(m1, 0, true), (m2, 1, false)])
            .unwrap();
        let lines = store.course_line_moves_for_course("course", None).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].root_fen, "a w - - 0 1");
        let sans: Vec<&str> = lines[0].moves.iter().map(|m| m.san.as_str()).collect();
        assert_eq!(sans, ["e4", "e5"]);
        assert_eq!(lines[0].moves[1].child_fen, "c w - - 0 1");
        let capped = store
            .course_line_moves_for_course("course", Some(1))
            .unwrap();
        assert_eq!(capped[0].moves.len(), 1);
        assert!(store
            .course_line_moves_for_course("nope", None)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn course_line_moves_keep_ordered_required_edges() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let a = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let b = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let c = store
            .ensure_repertoire_node("c w - - 0 1", "White")
            .unwrap();
        let (first, _) = store
            .insert_repertoire_move(a, b, "e2e4", "e4", true, "manual")
            .unwrap();
        let (second, _) = store
            .insert_repertoire_move(b, c, "e7e5", "e5", false, "manual")
            .unwrap();
        add_test_course(&mut store, a);

        store
            .set_course_line_moves("line", &[(second, 1, false), (first, 0, true)])
            .unwrap();
        assert_eq!(
            store.get_course_line_moves("line").unwrap(),
            vec![(first, 0, true), (second, 1, false)]
        );
        assert_eq!(store.repertoire_move_count().unwrap(), 2);

        assert!(store
            .set_course_line_moves("line", &[(i64::MAX, 0, true)])
            .is_err());
        let disconnected_root = store
            .ensure_repertoire_node("x w - - 0 1", "White")
            .unwrap();
        let (disconnected, _) = store
            .insert_repertoire_move(disconnected_root, c, "a2a3", "a3", true, "manual")
            .unwrap();
        assert!(store
            .set_course_line_moves("line", &[(first, 0, true), (disconnected, 1, true)])
            .is_err());
        assert_eq!(
            store.get_course_line_moves("line").unwrap(),
            vec![(first, 0, true), (second, 1, false)]
        );
    }

    #[test]
    fn line_status_is_review_due_when_any_required_move_is_due() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let a = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let b = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let c = store
            .ensure_repertoire_node("c w - - 0 1", "White")
            .unwrap();
        let d = store
            .ensure_repertoire_node("d b - - 0 1", "White")
            .unwrap();
        let e = store
            .ensure_repertoire_node("e w - - 0 1", "White")
            .unwrap();
        let (first, _) = store
            .insert_repertoire_move(a, b, "e2e4", "e4", true, "manual")
            .unwrap();
        let (opponent, _) = store
            .insert_repertoire_move(b, c, "e7e5", "e5", false, "manual")
            .unwrap();
        let (second, _) = store
            .insert_repertoire_move(c, d, "g1f3", "Nf3", true, "manual")
            .unwrap();
        let (optional, _) = store
            .insert_repertoire_move(d, e, "b8c6", "Nc6", true, "manual")
            .unwrap();
        add_test_course(&mut store, a);
        store
            .set_course_line_moves(
                "line",
                &[
                    (first, 0, true),
                    (opponent, 1, true),
                    (second, 2, true),
                    (optional, 3, false),
                ],
            )
            .unwrap();

        assert_eq!(
            store.course_line_status("line", "2026-07-07").unwrap(),
            "Undiscovered"
        );
        store
            .update_repertoire_move_srs(first, 1.0, 2.5, 1, "2026-07-08")
            .unwrap();
        assert_eq!(
            store.course_line_status("line", "2026-07-07").unwrap(),
            "Learning"
        );
        store
            .update_repertoire_move_srs(second, 1.0, 2.5, 1, "2026-07-08")
            .unwrap();
        assert_eq!(
            store.course_line_status("line", "2026-07-07").unwrap(),
            "Learned"
        );
        store
            .update_repertoire_move_srs(first, 1.0, 2.5, 1, "2026-07-07")
            .unwrap();
        assert_eq!(
            store.course_line_status("line", "2026-07-07").unwrap(),
            "Review Due"
        );
        store
            .update_repertoire_move_srs(first, 6.0, 2.5, 2, "2026-08-01")
            .unwrap();
        store
            .update_repertoire_move_srs(second, 6.0, 2.5, 2, "2026-08-01")
            .unwrap();
        assert_eq!(
            store.course_line_status("line", "2026-07-07").unwrap(),
            "Mastered"
        );
    }

    #[test]
    fn course_progress_follows_child_line_status() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let root = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let child = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let (move_id, _) = store
            .insert_repertoire_move(root, child, "e2e4", "e4", true, "manual")
            .unwrap();
        add_test_course(&mut store, root);
        store
            .set_course_line_moves("line", &[(move_id, 0, true)])
            .unwrap();

        assert_eq!(
            store.course_progress("course", "2026-07-10").unwrap(),
            CourseProgress {
                total_lines: 1,
                ..CourseProgress::default()
            }
        );

        store
            .update_repertoire_move_srs(move_id, 1.0, 2.5, 1, "2026-07-11")
            .unwrap();
        assert_eq!(
            store.course_progress("course", "2026-07-10").unwrap(),
            CourseProgress {
                total_lines: 1,
                discovered_lines: 1,
                learned_lines: 1,
                ..CourseProgress::default()
            }
        );

        store
            .update_repertoire_move_srs(move_id, 6.0, 2.5, 2, "2026-07-11")
            .unwrap();
        assert_eq!(
            store.course_progress("course", "2026-07-10").unwrap(),
            CourseProgress {
                total_lines: 1,
                discovered_lines: 1,
                learned_lines: 1,
                mastered_lines: 1,
                ..CourseProgress::default()
            }
        );

        store
            .update_repertoire_move_srs(move_id, 6.0, 2.5, 2, "2026-07-10")
            .unwrap();
        assert_eq!(
            store.course_progress("course", "2026-07-10").unwrap(),
            CourseProgress {
                total_lines: 1,
                discovered_lines: 1,
                learned_lines: 1,
                mastered_lines: 0,
                due_lines: 1,
                ..CourseProgress::default()
            }
        );
        assert!(store.course_progress("missing", "2026-07-10").is_err());

        // Two recent failures make the line Weak, which counts as discovered
        // and weak but no longer due/mastered.
        add_review_event(&mut store, "w1", move_id, 1, "drill", "2026-07-08");
        add_review_event(&mut store, "w2", move_id, 1, "drill", "2026-07-09");
        assert_eq!(
            store.course_progress("course", "2026-07-10").unwrap(),
            CourseProgress {
                total_lines: 1,
                discovered_lines: 1,
                weak_lines: 1,
                ..CourseProgress::default()
            }
        );
    }

    #[test]
    fn review_events_record_target_rating_and_source() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        store
            .insert_review_event(&ReviewEventRecord {
                id: "evt1".to_string(),
                user_id: "default_user".to_string(),
                target_type: "repertoire_move".to_string(),
                target_id: "42".to_string(),
                rating: 1,
                source: "drill".to_string(),
                course_id: Some("vienna".to_string()),
                line_id: Some("vienna-main".to_string()),
                move_id: Some(42),
                created_at: "2026-07-07".to_string(),
            })
            .unwrap();
        store
            .insert_review_event(&ReviewEventRecord {
                id: "evt2".to_string(),
                user_id: "default_user".to_string(),
                target_type: "puzzle".to_string(),
                target_id: "p1".to_string(),
                rating: 5,
                source: "puzzle_trainer".to_string(),
                course_id: None,
                line_id: None,
                move_id: None,
                created_at: "2026-07-08".to_string(),
            })
            .unwrap();

        let events = store
            .get_review_events_for_target("repertoire_move", "42")
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].rating, 1);
        assert_eq!(events[0].source, "drill");
        assert_eq!(events[0].course_id.as_deref(), Some("vienna"));
        assert_eq!(events[0].line_id.as_deref(), Some("vienna-main"));
        assert_eq!(events[0].move_id, Some(42));

        let puzzle_events = store.get_review_events_for_target("puzzle", "p1").unwrap();
        assert_eq!(puzzle_events.len(), 1);
        assert_eq!(puzzle_events[0].course_id, None);
        assert_eq!(puzzle_events[0].move_id, None);
    }

    #[test]
    fn backfill_creates_uncategorized_lines_for_pre_course_graphs() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        // Pre-course graph: root -> e4(my) -> {e5(opp) -> Nf3(my) [leaf],
        //                                     c5(opp) -> Nc3(my) [leaf]}
        let root = store
            .ensure_repertoire_node("start w - - 0 1", "White")
            .unwrap();
        let after_e4 = store
            .ensure_repertoire_node("e4pos b - - 0 1", "White")
            .unwrap();
        let after_e5 = store
            .ensure_repertoire_node("e5pos w - - 0 1", "White")
            .unwrap();
        let after_nf3 = store
            .ensure_repertoire_node("nf3pos b - - 0 1", "White")
            .unwrap();
        let after_c5 = store
            .ensure_repertoire_node("c5pos w - - 0 1", "White")
            .unwrap();
        let after_nc3 = store
            .ensure_repertoire_node("nc3pos b - - 0 1", "White")
            .unwrap();
        let (e4, _) = store
            .insert_repertoire_move(root, after_e4, "e2e4", "e4", true, "study")
            .unwrap();
        let (e5, _) = store
            .insert_repertoire_move(after_e4, after_e5, "e7e5", "e5", false, "study")
            .unwrap();
        let (nf3, _) = store
            .insert_repertoire_move(after_e5, after_nf3, "g1f3", "Nf3", true, "study")
            .unwrap();
        let (_c5, _) = store
            .insert_repertoire_move(after_e4, after_c5, "c7c5", "c5", false, "explorer")
            .unwrap();
        let (_nc3, _) = store
            .insert_repertoire_move(after_c5, after_nc3, "b1c3", "Nc3", true, "explorer")
            .unwrap();

        // Re-running bootstrap (as the app does at startup) backfills once.
        store.bootstrap().unwrap();
        let chapters = store.get_course_chapters("uncategorized-white").unwrap();
        assert_eq!(chapters.len(), 1);
        let lines = store.get_course_lines(&chapters[0].id).unwrap();
        assert_eq!(lines.len(), 2, "one line per leaf path");
        assert!(lines.iter().any(|l| l.title.contains("Nf3")));
        assert!(lines.iter().any(|l| l.title.contains("Nc3")));

        // Full path stored in order, with per-edge my-move flags preserved.
        let nf3_line = lines.iter().find(|l| l.title.contains("Nf3")).unwrap();
        let moves = store.get_course_line_moves(&nf3_line.id).unwrap();
        assert_eq!(moves, vec![(e4, 0, true), (e5, 1, false), (nf3, 2, true)]);
        // Lines are live: status derivation works on backfilled lines.
        assert_eq!(
            store
                .course_line_status(&nf3_line.id, "2026-07-11")
                .unwrap(),
            "Undiscovered"
        );

        // Idempotent: a third bootstrap adds nothing.
        store.bootstrap().unwrap();
        assert_eq!(store.get_course_lines(&chapters[0].id).unwrap().len(), 2);

        // No Black data: no Black uncategorized course was created.
        assert!(store.get_course("uncategorized-black").unwrap().is_none());
    }

    #[test]
    fn backfill_skips_sides_that_already_have_course_lines() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let root = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let child = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let (move_id, _) = store
            .insert_repertoire_move(root, child, "e2e4", "e4", true, "manual")
            .unwrap();
        add_test_course(&mut store, root);
        store
            .set_course_line_moves("line", &[(move_id, 0, true)])
            .unwrap();

        store.bootstrap().unwrap();
        // The organic course still has its one line and no uncategorized
        // course appeared: this side already has course lines.
        assert_eq!(store.get_course_lines("chapter").unwrap().len(), 1);
        assert!(store.get_course("uncategorized-white").unwrap().is_none());
    }

    #[test]
    fn fsrs_columns_round_trip_and_migration_preserves_due_queue() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let root = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let child = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let (move_id, _) = store
            .insert_repertoire_move(root, child, "e2e4", "e4", true, "manual")
            .unwrap();

        // New edge: no FSRS state yet.
        let edge = store.get_repertoire_move(move_id).unwrap().unwrap();
        assert_eq!(edge.fsrs_stability, None);

        // Simulate SM-2 history (interval 6, ease 2.5, 2 reps, due 2026-07-15),
        // then re-run bootstrap: the migration must seed FSRS state without
        // touching the due date, and be idempotent.
        store
            .update_repertoire_move_srs(move_id, 6.0, 2.5, 2, "2026-07-15")
            .unwrap();
        store.bootstrap().unwrap();
        let migrated = store.get_repertoire_move(move_id).unwrap().unwrap();
        assert_eq!(migrated.srs_due_date, "2026-07-15");
        assert_eq!(migrated.fsrs_stability, Some(6.0));
        let difficulty = migrated.fsrs_difficulty.unwrap();
        assert!((1.0..=10.0).contains(&difficulty));
        assert!((difficulty - ease_to_difficulty(2.5)).abs() < 1e-6);
        // last_review backdated by the interval: 2026-07-15 - 6 days.
        assert_eq!(migrated.fsrs_last_review.as_deref(), Some("2026-07-09"));

        let before = migrated.clone();
        store.bootstrap().unwrap();
        assert_eq!(store.get_repertoire_move(move_id).unwrap().unwrap(), before);

        // Direct FSRS write updates both FSRS state and shared columns.
        store
            .update_repertoire_move_fsrs(move_id, 9.5, 4.2, "2026-07-16", 3, "2026-07-26")
            .unwrap();
        let updated = store.get_repertoire_move(move_id).unwrap().unwrap();
        assert_eq!(updated.fsrs_stability, Some(9.5));
        assert_eq!(updated.fsrs_last_review.as_deref(), Some("2026-07-16"));
        assert_eq!(updated.srs_reps, 3);
        assert_eq!(updated.srs_due_date, "2026-07-26");
    }

    #[test]
    fn ease_to_difficulty_is_monotone_and_clamped() {
        assert!((ease_to_difficulty(1.3) - 10.0).abs() < 1e-6);
        assert!((ease_to_difficulty(3.0) - 1.0).abs() < 1e-6);
        assert!(ease_to_difficulty(2.0) > ease_to_difficulty(2.5));
        assert_eq!(ease_to_difficulty(0.5), 10.0); // clamped low ease
        assert_eq!(ease_to_difficulty(9.9), 1.0); // clamped high ease
    }

    #[test]
    fn get_puzzle_rating_reads_real_score_delta_and_latest_same_day_row() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        assert_eq!(store.get_puzzle_rating("default_user").unwrap(), 1500);
        store
            .insert_training_event(&TrainingEventRecord {
                id: "p1".to_string(),
                user_id: "default_user".to_string(),
                kind: "puzzle".to_string(),
                target_id: "seed_1".to_string(),
                outcome: "Correct".to_string(),
                score_delta: 1510.0,
                created_at: "2026-07-11".to_string(),
            })
            .unwrap();
        store
            .insert_training_event(&TrainingEventRecord {
                id: "p2".to_string(),
                user_id: "default_user".to_string(),
                kind: "puzzle".to_string(),
                target_id: "seed_2".to_string(),
                outcome: "Correct".to_string(),
                score_delta: 1520.0,
                created_at: "2026-07-11".to_string(),
            })
            .unwrap();
        assert_eq!(store.get_puzzle_rating("default_user").unwrap(), 1520);
    }

    #[test]
    fn fsrs_stability_governs_mastered_and_batched_progress_matches_single() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let root = store
            .ensure_repertoire_node("a w - - 0 1", "White")
            .unwrap();
        let child = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let (move_id, _) = store
            .insert_repertoire_move(root, child, "e2e4", "e4", true, "manual")
            .unwrap();
        add_test_course(&mut store, root);
        store
            .set_course_line_moves("line", &[(move_id, 0, true)])
            .unwrap();

        // 2 reps with low FSRS stability (5.0 days < 14.0): Learned, NOT Mastered.
        store
            .update_repertoire_move_fsrs(move_id, 5.0, 5.0, "2026-07-10", 2, "2026-07-15")
            .unwrap();
        assert_eq!(
            store.course_line_status("line", "2026-07-11").unwrap(),
            "Learned"
        );

        // High FSRS stability (20.0 days >= 14.0) + 2 reps: Mastered.
        store
            .update_repertoire_move_fsrs(move_id, 20.0, 4.5, "2026-07-10", 2, "2026-07-30")
            .unwrap();
        assert_eq!(
            store.course_line_status("line", "2026-07-11").unwrap(),
            "Mastered"
        );

        let all = store.all_courses_progress("2026-07-11").unwrap();
        assert_eq!(
            all.get("course").copied().unwrap(),
            store.course_progress("course", "2026-07-11").unwrap()
        );
    }

    #[test]
    fn insert_opening_node_updates_parent_with_children_without_fk_error() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let parent = OpeningNode {
            id: "root_e2e4".to_string(),
            parent_id: None,
            move_uci: "e2e4".to_string(),
            move_san: "e4".to_string(),
            fen: "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1".to_string(),
            eco: None,
            opening_name: None,
            master_games: 1000,
            white_wins: 400,
            draws: 300,
            black_wins: 300,
        };
        let child = OpeningNode {
            id: "root_e2e4_e7e5".to_string(),
            parent_id: Some("root_e2e4".to_string()),
            move_uci: "e7e5".to_string(),
            move_san: "e5".to_string(),
            fen: "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2".to_string(),
            eco: None,
            opening_name: None,
            master_games: 500,
            white_wins: 200,
            draws: 150,
            black_wins: 150,
        };
        store.insert_opening_node(&parent).unwrap();
        store.insert_opening_node(&child).unwrap();
        let mut updated_parent = parent;
        updated_parent.eco = Some("C20".to_string());
        store.insert_opening_node(&updated_parent).unwrap();
        let roots = store.get_children(None).unwrap();
        assert_eq!(roots[0].eco.as_deref(), Some("C20"));
    }

    #[test]
    fn eval_cp_round_trip_and_migration() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        store.run_migrations().unwrap();

        store
            .insert_game(&GameRecord {
                id: "g_eval".to_string(),
                source: "pgn".to_string(),
                white: "You".to_string(),
                black: "Opp".to_string(),
                result: Some("1-0".to_string()),
                eco: Some("C20".to_string()),
                pgn: "1. e4 e5".to_string(),
                played_at: Some("2026-07-15".to_string()),
            })
            .unwrap();

        let mut pos = PositionRecord {
            id: "g_eval_1".to_string(),
            game_id: "g_eval".to_string(),
            ply: 1,
            fen: "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_string(),
            played_move: "e2e4".to_string(),
            centipawn_loss: Some(12),
            mistake_class: Some("Good".to_string()),
            best_move: Some("e2e4".to_string()),
            tactical_theme: None,
            tactical_note: None,
            eval_cp: Some(35),
            analysis_run_id: None,
        };
        store.insert_position(&pos).unwrap();
        let fetched = store.get_positions_for_game("g_eval").unwrap();
        assert_eq!(fetched.len(), 1);
        assert_eq!(fetched[0].eval_cp, Some(35));

        pos.eval_cp = Some(-180);
        store.insert_position(&pos).unwrap();
        let updated = store.get_positions_for_game("g_eval").unwrap();
        assert_eq!(updated[0].eval_cp, Some(-180));
    }

    #[test]
    fn review_due_and_undiscovered_move_counts() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        let n1 = store
            .ensure_repertoire_node("n1 w - - 0 1", "White")
            .unwrap();
        let n2 = store
            .ensure_repertoire_node("n2 b - - 0 1", "White")
            .unwrap();
        let n3 = store
            .ensure_repertoire_node("n3 w - - 0 1", "White")
            .unwrap();
        let n4 = store
            .ensure_repertoire_node("n4 b - - 0 1", "White")
            .unwrap();
        let n5 = store
            .ensure_repertoire_node("n5 b - - 0 1", "White")
            .unwrap();

        // 1. Undiscovered user move
        let (_undisc, _) = store
            .insert_repertoire_move(n1, n2, "e2e4", "e4", true, "manual")
            .unwrap();
        // 2. Opponent move (never counted)
        let (_opp, _) = store
            .insert_repertoire_move(n2, n3, "e7e5", "e5", false, "manual")
            .unwrap();
        // 3. Reviewed + due today (via srs_reps > 0)
        let (rev_due, _) = store
            .insert_repertoire_move(n3, n4, "g1f3", "Nf3", true, "manual")
            .unwrap();
        store
            .update_repertoire_move_srs(rev_due, 2.0, 2.5, 1, "2026-07-10")
            .unwrap();
        // 4. Reviewed via FSRS (reps == 0 after Again, but fsrs_last_review set + due today)
        let (fsrs_again, _) = store
            .insert_repertoire_move(n3, n5, "f1c4", "Bc4", true, "manual")
            .unwrap();
        store
            .update_repertoire_move_fsrs(fsrs_again, 0.5, 6.0, "2026-07-09", 0, "2026-07-10")
            .unwrap();
        // 5. Reviewed + scheduled in future (neither due nor undiscovered)
        let (future, _) = store
            .insert_repertoire_move(n1, n4, "d2d4", "d4", true, "manual")
            .unwrap();
        store
            .update_repertoire_move_srs(future, 10.0, 2.5, 2, "2026-07-25")
            .unwrap();
        // 6. Mistake-source user move (excluded from both counts)
        let (_mistake, _) = store
            .insert_repertoire_move(n1, n5, "c2c4", "c4", true, "mistake")
            .unwrap();

        assert_eq!(store.get_undiscovered_move_count().unwrap(), 1);
        assert_eq!(store.get_review_due_move_count("2026-07-10").unwrap(), 2);
        // Backward-compatible count includes undiscovered + review-due (excludes mistake & future)
        assert_eq!(
            store.get_due_repertoire_move_count("2026-07-10").unwrap(),
            3
        );
    }

    #[test]
    fn smart_session_selector_prefers_lines_with_uncovered_moves() {
        let selected = select_lines_with_unique_moves(
            vec![
                ("due-shared-1".to_string(), vec![10]),
                ("due-shared-2".to_string(), vec![10]),
                ("due-shared-3".to_string(), vec![10]),
                ("different-due".to_string(), vec![20]),
            ],
            2,
        );

        assert_eq!(selected, vec!["due-shared-1", "different-due"]);
    }

    #[test]
    fn smart_session_selector_keeps_a_due_line_with_no_due_moves() {
        // A whole-line review is due first, but none of its moves is due on its own.
        let selected = select_lines_with_unique_moves(
            vec![
                ("line-review-due".to_string(), vec![]),
                ("move-due".to_string(), vec![10]),
            ],
            1,
        );
        assert_eq!(selected, vec!["line-review-due"]);
    }

    #[test]
    fn smart_session_selector_fills_remaining_slots_with_skipped_lines() {
        let selected = select_lines_with_unique_moves(
            vec![
                ("first".to_string(), vec![1]),
                ("duplicate".to_string(), vec![1]),
                ("new".to_string(), vec![2]),
            ],
            3,
        );

        assert_eq!(selected, vec!["first", "new", "duplicate"]);
        assert!(select_lines_with_unique_moves(vec![("line".into(), vec![1])], 0).is_empty());
    }

    #[test]
    fn smart_session_lines_ranks_weak_due_learning_undiscovered_and_mistakes() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        let r = store
            .ensure_repertoire_node("r w - - 0 1", "White")
            .unwrap();
        let a = store
            .ensure_repertoire_node("a b - - 0 1", "White")
            .unwrap();
        let b = store
            .ensure_repertoire_node("b b - - 0 1", "White")
            .unwrap();
        let c = store
            .ensure_repertoire_node("c b - - 0 1", "White")
            .unwrap();
        let d = store
            .ensure_repertoire_node("d w - - 0 1", "White")
            .unwrap();
        let e = store
            .ensure_repertoire_node("e b - - 0 1", "White")
            .unwrap();
        let f = store
            .ensure_repertoire_node("f b - - 0 1", "White")
            .unwrap();

        let (m_due, _) = store
            .insert_repertoire_move(r, a, "e2e4", "e4", true, "manual")
            .unwrap();
        let (m_weak, _) = store
            .insert_repertoire_move(r, b, "d2d4", "d4", true, "manual")
            .unwrap();
        let (m_learn1, _) = store
            .insert_repertoire_move(r, c, "c2c4", "c4", true, "manual")
            .unwrap();
        let (m_learn_opp, _) = store
            .insert_repertoire_move(c, d, "e7e5", "e5", false, "manual")
            .unwrap();
        let (m_learn2, _) = store
            .insert_repertoire_move(d, e, "b1c3", "Nc3", true, "manual")
            .unwrap();
        let (m_undisc, _) = store
            .insert_repertoire_move(r, f, "g1f3", "Nf3", true, "manual")
            .unwrap();

        store
            .insert_course(&CourseRecord {
                id: "c_open".to_string(),
                title: "Openings".to_string(),
                description: String::new(),
                side: "White".to_string(),
                source: "personal".to_string(),
                tags: String::new(),
                thumbnail_fen: String::new(),
            })
            .unwrap();
        store
            .insert_course_chapter(&CourseChapterRecord {
                id: "ch_open".to_string(),
                course_id: "c_open".to_string(),
                title: "Main".to_string(),
                description: String::new(),
                sort_order: 0,
            })
            .unwrap();

        for (id, title, order, moves) in [
            ("l_due", "Due Line", 0, vec![(m_due, 0, true)]),
            ("l_weak", "Weak Line", 1, vec![(m_weak, 0, true)]),
            (
                "l_learning",
                "Learning Line",
                2,
                vec![
                    (m_learn1, 0, true),
                    (m_learn_opp, 1, false),
                    (m_learn2, 2, true),
                ],
            ),
            (
                "l_undisc",
                "Undiscovered Line",
                3,
                vec![(m_undisc, 0, true)],
            ),
        ] {
            store
                .insert_course_line(&CourseLineRecord {
                    id: id.to_string(),
                    chapter_id: "ch_open".to_string(),
                    title: title.to_string(),
                    description: String::new(),
                    root_node_id: r,
                    sort_order: order,
                    pgn: None,
                })
                .unwrap();
            store.set_course_line_moves(id, &moves).unwrap();
        }

        // Three lines share the same due move; the weak line has a different move.
        for (id, order) in [("l_due_shared_2", 4), ("l_due_shared_3", 5)] {
            store
                .insert_course_line(&CourseLineRecord {
                    id: id.to_string(),
                    chapter_id: "ch_open".to_string(),
                    title: id.to_string(),
                    description: String::new(),
                    root_node_id: r,
                    sort_order: order,
                    pgn: None,
                })
                .unwrap();
            store
                .set_course_line_moves(id, &[(m_due, 0, true)])
                .unwrap();
        }

        // l_due -> Review Due
        store
            .update_repertoire_move_srs(m_due, 1.0, 2.5, 1, "2026-07-10")
            .unwrap();
        // l_weak -> Weak (attempted + 2 failures)
        store
            .update_repertoire_move_srs(m_weak, 1.0, 2.5, 1, "2026-07-20")
            .unwrap();
        add_review_event(&mut store, "sw1", m_weak, 1, "drill", "2026-07-08");
        add_review_event(&mut store, "sw2", m_weak, 1, "drill", "2026-07-09");
        // l_learning -> Learning (first move passed, second still unattempted)
        store
            .update_repertoire_move_srs(m_learn1, 1.0, 2.5, 1, "2026-07-20")
            .unwrap();

        // Add a mistake course line
        let m_ch = store.ensure_mistake_course_chapter("White").unwrap();
        let (m_err, _) = store
            .insert_repertoire_move(r, e, "b2b3", "b3", true, "mistake")
            .unwrap();
        store
            .insert_course_line(&CourseLineRecord {
                id: "l_mistake".to_string(),
                chapter_id: m_ch,
                title: "Blunder Fix".to_string(),
                description: String::new(),
                root_node_id: r,
                sort_order: 0,
                pgn: None,
            })
            .unwrap();
        store
            .set_course_line_moves("l_mistake", &[(m_err, 0, true)])
            .unwrap();

        let review = store
            .get_smart_session_lines(Some("c_open"), "review_due", "2026-07-10", 10)
            .unwrap();
        assert_eq!(
            review,
            vec![
                "l_weak".to_string(),
                "l_due".to_string(),
                "l_due_shared_2".to_string(),
                "l_due_shared_3".to_string(),
            ]
        );
        let limited_review = store
            .get_smart_session_lines(Some("c_open"), "review_due", "2026-07-10", 2)
            .unwrap();
        assert_eq!(
            limited_review,
            vec!["l_weak".to_string(), "l_due".to_string()]
        );
        assert!(limited_review.contains(&"l_due".to_string()));
        for limit in [1, 2, 10] {
            assert_eq!(
                store
                    .count_review_due_lines(Some("c_open"), "2026-07-10", limit)
                    .unwrap(),
                store
                    .get_smart_session_lines(Some("c_open"), "review_due", "2026-07-10", limit)
                    .unwrap()
                    .len()
            );
        }
        assert_eq!(
            store
                .count_review_due_lines(None, "2026-07-10", 10)
                .unwrap(),
            4
        );

        let learn = store
            .get_smart_session_lines(Some("c_open"), "learn_new", "2026-07-10", 10)
            .unwrap();
        assert_eq!(
            learn,
            vec!["l_learning".to_string(), "l_undisc".to_string()]
        );

        let limited = store
            .get_smart_session_lines(Some("c_open"), "learn_new", "2026-07-10", 1)
            .unwrap();
        assert_eq!(limited, vec!["l_learning".to_string()]);

        let mistakes = store
            .get_smart_session_lines(None, "mistakes", "2026-07-10", 10)
            .unwrap();
        assert_eq!(mistakes, vec!["l_mistake".to_string()]);

        assert!(store
            .get_smart_session_lines(None, "unknown_mode", "2026-07-10", 10)
            .is_err());
    }

    #[test]
    fn rename_course_updates_title_and_validates() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        let root = store
            .ensure_repertoire_node("root w - - 0 1", "White")
            .unwrap();
        let (course, _, _) = add_test_course(&mut store, root);

        assert!(store
            .rename_course(&course.id, "  Vienna Gambit  ")
            .unwrap());
        assert_eq!(
            store.get_course(&course.id).unwrap().unwrap().title,
            "Vienna Gambit"
        );
        assert!(!store.rename_course("nonexistent", "Title").unwrap());
        assert!(store.rename_course(&course.id, "   ").is_err());
    }

    #[test]
    fn get_next_puzzle_matching_theme_maps_hints_and_falls_back() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();

        store
            .insert_puzzle(&PuzzleRecord {
                id: "p_br".to_string(),
                fen: "6k1/5ppp/8/8/8/8/5PPP/4R1K1 w - - 0 1".to_string(),
                solution_uci: "e1e8".to_string(),
                theme: "backRankMate middlegame".to_string(),
                difficulty: 1200,
            })
            .unwrap();
        store
            .insert_puzzle(&PuzzleRecord {
                id: "p_fork".to_string(),
                fen: "r1bqkb1r/pppp1ppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3"
                    .to_string(),
                solution_uci: "d8f6".to_string(),
                theme: "fork short".to_string(),
                difficulty: 1300,
            })
            .unwrap();

        let br = store
            .get_next_puzzle_matching_theme(1500, Some("back_rank_weakness"), None)
            .unwrap()
            .unwrap();
        assert_eq!(br.id, "p_br");

        let fk = store
            .get_next_puzzle_matching_theme(1500, Some("fork"), None)
            .unwrap()
            .unwrap();
        assert_eq!(fk.id, "p_fork");

        // Excluding the only matching back-rank puzzle falls back to another puzzle.
        let fb = store
            .get_next_puzzle_matching_theme(1500, Some("back_rank_weakness"), Some("p_br"))
            .unwrap()
            .unwrap();
        assert_eq!(fb.id, "p_fork");

        // Unmatched theme falls back to any eligible puzzle.
        let any = store
            .get_next_puzzle_matching_theme(1500, Some("smothered"), None)
            .unwrap();
        assert!(any.is_some());
    }

    #[test]
    fn puzzle_getters_and_review_events_by_type_order() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        for id in ["b", "a"] {
            store
                .insert_puzzle(&PuzzleRecord {
                    id: id.into(),
                    fen: "8/8/8/8/8/8/8/K6k w - - 0 1".into(),
                    solution_uci: "a1a2".into(),
                    theme: "t".into(),
                    difficulty: 1200,
                })
                .unwrap();
        }
        let all = store.get_all_puzzles().unwrap();
        assert_eq!(
            all.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(store.get_puzzle("a").unwrap().is_some());
        assert!(store.get_puzzle("zzz").unwrap().is_none());

        let ev = |id: &str, ty: &str, at: &str| ReviewEventRecord {
            id: id.into(),
            user_id: "u".into(),
            target_type: ty.into(),
            target_id: "a".into(),
            rating: 3,
            source: "t".into(),
            course_id: None,
            line_id: None,
            move_id: None,
            created_at: at.into(),
        };
        store
            .insert_review_event(&ev("e2", "puzzle", "2026-02-01"))
            .unwrap();
        store
            .insert_review_event(&ev("e1", "puzzle", "2026-01-01T10:00:00Z"))
            .unwrap();
        store
            .insert_review_event(&ev("e3", "puzzle", "2026-02-01"))
            .unwrap();
        store
            .insert_review_event(&ev("x", "repertoire_move", "2026-01-01"))
            .unwrap();
        let got = store.get_review_events_by_type("puzzle").unwrap();
        assert_eq!(
            got.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["e1", "e2", "e3"]
        );
    }

    #[test]
    fn opening_tree_children_for_fen_uses_normalized_match() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        assert_eq!(store.opening_tree_count().unwrap(), 0);
        let mk = |id: &str, parent: Option<&str>, uci: &str, fen: &str, games: i64| OpeningNode {
            id: id.into(),
            parent_id: parent.map(str::to_string),
            move_uci: uci.into(),
            move_san: uci.into(),
            fen: fen.into(),
            eco: None,
            opening_name: None,
            master_games: games,
            white_wins: 0,
            draws: 0,
            black_wins: 0,
        };
        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        store
            .insert_opening_node(&mk("r1", None, "e2e4", after_e4, 10))
            .unwrap();
        store
            .insert_opening_node(&mk("r2", None, "d2d4", "x b - - 0 1", 20))
            .unwrap();
        store
            .insert_opening_node(&mk("c1", Some("r1"), "e7e5", "y w - - 0 2", 5))
            .unwrap();
        assert_eq!(store.opening_tree_count().unwrap(), 3);
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 3 7";
        let roots = store.get_opening_tree_children_for_fen(start).unwrap();
        assert_eq!(
            roots.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
            ["r2", "r1"]
        );
        let deeper = store
            .get_opening_tree_children_for_fen(
                "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 9 9",
            )
            .unwrap();
        assert_eq!(deeper.len(), 1);
        assert_eq!(deeper[0].move_uci, "e7e5");
        // Case-sensitive: swapped piece case must not match.
        assert!(store
            .get_opening_tree_children_for_fen(
                "RNBQKBNR/PPPPPPPP/8/8/4p3/8/pppp1ppp/rnbqkbnr b KQkq e3 0 1"
            )
            .unwrap()
            .is_empty());
    }

    #[test]
    fn weighted_opponent_moves_and_course_scope_filtering() {
        let mut store = SqliteStore::new_in_memory().unwrap();
        store.bootstrap().unwrap();
        store.run_migrations().unwrap();

        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        let after_e5 = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2";
        let after_c5 = "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2";

        let n_start = store.ensure_repertoire_node(start, "White").unwrap();
        let n_e4 = store.ensure_repertoire_node(after_e4, "White").unwrap();
        let n_e5 = store.ensure_repertoire_node(after_e5, "White").unwrap();
        let n_c5 = store.ensure_repertoire_node(after_c5, "White").unwrap();

        let (m_e4, _) = store
            .insert_repertoire_move(n_start, n_e4, "e2e4", "e4", true, "manual")
            .unwrap();
        let (m_e5, _) = store
            .insert_repertoire_move(n_e4, n_e5, "e7e5", "e5", false, "manual")
            .unwrap();
        let (m_c5, _) = store
            .insert_repertoire_move(n_e4, n_c5, "c7c5", "c5", false, "manual")
            .unwrap();

        // Course 1 (Vienna): 2 lines passing through 1...e5
        store
            .insert_course(&CourseRecord {
                id: "c-vienna".into(),
                title: "Vienna".into(),
                description: String::new(),
                side: "White".into(),
                source: "personal".into(),
                tags: String::new(),
                thumbnail_fen: start.into(),
            })
            .unwrap();
        store
            .insert_course_chapter(&CourseChapterRecord {
                id: "ch-v".into(),
                course_id: "c-vienna".into(),
                title: "Main".into(),
                description: String::new(),
                sort_order: 0,
            })
            .unwrap();
        for lid in ["l-v1", "l-v2"] {
            store
                .insert_course_line(&CourseLineRecord {
                    id: lid.into(),
                    chapter_id: "ch-v".into(),
                    title: lid.into(),
                    description: String::new(),
                    root_node_id: n_start,
                    sort_order: 0,
                    pgn: None,
                })
                .unwrap();
            store
                .set_course_line_moves(lid, &[(m_e4, 0, true), (m_e5, 1, false)])
                .unwrap();
        }

        // Course 2 (Anti-Sicilian): 1 line passing through 1...c5
        store
            .insert_course(&CourseRecord {
                id: "c-sic".into(),
                title: "Anti-Sicilian".into(),
                description: String::new(),
                side: "White".into(),
                source: "personal".into(),
                tags: String::new(),
                thumbnail_fen: start.into(),
            })
            .unwrap();
        store
            .insert_course_chapter(&CourseChapterRecord {
                id: "ch-s".into(),
                course_id: "c-sic".into(),
                title: "Main".into(),
                description: String::new(),
                sort_order: 0,
            })
            .unwrap();
        store
            .insert_course_line(&CourseLineRecord {
                id: "l-s1".into(),
                chapter_id: "ch-s".into(),
                title: "l-s1".into(),
                description: String::new(),
                root_node_id: n_start,
                sort_order: 0,
                pgn: None,
            })
            .unwrap();
        store
            .set_course_line_moves("l-s1", &[(m_e4, 0, true), (m_c5, 1, false)])
            .unwrap();

        // All courses weighted: e5 has weight 2, c5 has weight 1
        let all = store
            .get_weighted_opponent_moves(after_e4, "White", None)
            .unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0.uci, "e7e5");
        assert_eq!(all[0].1, 2);
        assert_eq!(all[1].0.uci, "c7c5");
        assert_eq!(all[1].1, 1);

        // Course-scoped to Vienna: ONLY e5 (weight 2) is returned
        let vienna_only = store
            .get_weighted_opponent_moves(after_e4, "White", Some("c-vienna"))
            .unwrap();
        assert_eq!(vienna_only.len(), 1);
        assert_eq!(vienna_only[0].0.uci, "e7e5");
        assert_eq!(vienna_only[0].1, 2);

        // Course-scoped moves at startpos for Vienna returns e2e4
        let vienna_start = store
            .get_repertoire_moves_for_course(start, "White", "c-vienna")
            .unwrap();
        assert_eq!(vienna_start.len(), 1);
        assert_eq!(vienna_start[0].uci, "e2e4");
    }
}
