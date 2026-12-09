//! Opening Insights glue: Lichess explorer access (token, 1 s spacing, 429
//! back-off, 30-day DB cache), the repertoire/game queries the pure logic in
//! `insights` needs, and engine/adoption helpers for the gap list.

use crate::insights::*;
use crate::service::{uci_to_san, ForgeService};
use crate::tree;
use db_manager::insights::EXPLORER_CACHE_MAX_AGE_SECS;
use db_manager::{GameRecord, SqliteStore};
use lichess_client::LichessClient;
use serde::{Deserialize, Serialize};
use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Position};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const SPEEDS: [&str; 3] = ["blitz", "rapid", "classical"];
const MIN_GAP_MS: u64 = 1100;
const RATE_LIMIT_WAIT_SECS: u64 = 60;
pub const SETTING_MIN_PCT: &str = "insights_min_pct";
pub const SETTING_MAX_REQUESTS: &str = "insights_max_requests";
pub const SETTING_RATING: &str = "insights_rating";
const SETTING_RATING_CACHE: &str = "insights_rating_cache";

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

/// Sleep in short slices; false if `cancel` was raised meanwhile.
fn sleep_cancellable(total: Duration, cancel: &AtomicBool) -> bool {
    let end = Instant::now() + total;
    while Instant::now() < end {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100).min(end - Instant::now()));
    }
    !cancel.load(Ordering::Relaxed)
}

/// Every Lichess call of this module is spaced at least `MIN_GAP_MS` apart,
/// process-wide. False when cancelled while waiting.
fn throttle(cancel: &AtomicBool) -> bool {
    let wait = {
        let last = LAST_REQUEST.lock().unwrap_or_else(|e| e.into_inner());
        last.map(|t| Duration::from_millis(MIN_GAP_MS).saturating_sub(t.elapsed()))
            .unwrap_or_default()
    };
    let ok = sleep_cancellable(wait, cancel);
    if ok {
        *LAST_REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
    ok
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("runtime: {e}"))
}

/// Run one network call, waiting 60 s and retrying once on HTTP 429.
fn with_rate_limit_retry<T>(
    cancel: &AtomicBool,
    mut call: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    if !throttle(cancel) {
        return Err("cancelled".into());
    }
    match call() {
        Err(e) if e.contains("429") => {
            if !sleep_cancellable(Duration::from_secs(RATE_LIMIT_WAIT_SECS), cancel) {
                return Err("cancelled".into());
            }
            if !throttle(cancel) {
                return Err("cancelled".into());
            }
            call()
        }
        other => other,
    }
}

// ---------------------------------------------------------------- settings

pub fn setting_f64(db: &SqliteStore, key: &str, default: f64) -> f64 {
    db.get_setting(key)
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

// ----------------------------------------------------------------- rating

#[derive(Debug, Clone)]
pub struct RatingInfo {
    pub rating: i32,
    pub source: String,
}

/// Rating used to pick explorer buckets: manual override, else the Lichess
/// account's blitz/rapid/classical rating (cached in settings), else 1500.
pub fn resolve_rating(
    db: &SqliteStore,
    token: &str,
    username: &str,
    manual: Option<i32>,
    cancel: &AtomicBool,
) -> RatingInfo {
    if let Some(r) = manual.filter(|r| *r > 0) {
        return RatingInfo {
            rating: r,
            source: "manual".into(),
        };
    }
    let username = username.trim();
    if !username.is_empty() {
        let fetched = runtime().and_then(|rt| {
            let client = LichessClient::new(token);
            with_rate_limit_retry(cancel, || rt.block_on(client.fetch_user_ratings(username)))
        });
        if let Ok(perfs) = fetched {
            if let Some(r) = blended_rating(&perfs) {
                let _ = db.conn.execute(
                    "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    rusqlite::params![SETTING_RATING_CACHE, r.to_string()],
                );
                return RatingInfo {
                    rating: r,
                    source: format!("Lichess account {username}"),
                };
            }
        }
        if let Some(r) = db
            .get_setting(SETTING_RATING_CACHE)
            .ok()
            .flatten()
            .and_then(|v| v.parse::<i32>().ok())
        {
            return RatingInfo {
                rating: r,
                source: format!("Lichess account {username} (cached)"),
            };
        }
    }
    RatingInfo {
        rating: 1500,
        source: "default (no username)".into(),
    }
}

// ------------------------------------------------------------- user games

fn parse_pos(fen: &str) -> Option<Chess> {
    fen.parse::<Fen>()
        .ok()?
        .into_position(CastlingMode::Standard)
        .ok()
}

/// `(fen before move, uci)` for each ply of a stored game.
pub fn game_plies(db: &SqliteStore, game: &GameRecord) -> Vec<(String, String)> {
    if let Ok(pos) = db.get_positions_for_game(&game.id) {
        if !pos.is_empty() {
            return pos.into_iter().map(|p| (p.fen, p.played_move)).collect();
        }
    }
    let parsed = pgn_processor::parse_pgn(&game.pgn);
    pgn_processor::game_to_fen_and_uci_from_fen(
        &parsed.moves,
        parsed.headers.get("FEN").map(String::as_str),
    )
    .unwrap_or_default()
}

fn game_accuracy(db: &SqliteStore, id: &str) -> Option<f32> {
    db.conn
        .query_row(
            "SELECT accuracy_overall FROM games WHERE id = ?1",
            [id],
            |r| r.get::<_, Option<f64>>(0),
        )
        .ok()
        .flatten()
        .map(|v| v as f32)
}

// ------------------------------------------------------------- gap finder

#[derive(Debug, Clone)]
pub struct GapOptions {
    pub side: String,
    pub course_id: Option<String>,
    pub min_move_pct: f64,
    pub max_requests: u32,
    pub ratings: Vec<u32>,
    pub token: String,
}

#[derive(Debug, Clone)]
pub struct GapRun {
    pub report: GapReport,
    pub range_label: String,
    /// Normalized gap FEN -> number of the user's games (this side) that reached it.
    pub reach: HashMap<String, u32>,
    pub games_total: u32,
}

struct LiveSource<'a> {
    db: &'a SqliteStore,
    side: String,
    course_id: Option<String>,
    client: LichessClient,
    rt: tokio::runtime::Runtime,
    params: String,
    ratings: Vec<u32>,
    budget: u32,
    requests: u32,
    cancel: &'a AtomicBool,
}

impl GapSource for LiveSource<'_> {
    fn repertoire_uci(&mut self, fen: &str) -> Result<Vec<String>, String> {
        let moves = match &self.course_id {
            Some(c) => self
                .db
                .get_repertoire_moves_for_course(fen, &self.side, c)?,
            None => self.db.get_repertoire_moves_from(fen, &self.side)?,
        };
        let mut out: Vec<String> = moves
            .into_iter()
            .filter(|m| m.source != "mistake")
            .map(|m| m.uci)
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    fn explorer(&mut self, fen: &str) -> Result<Option<ExplorerStats>, String> {
        if let Some(json) =
            self.db
                .explorer_cache_get(fen, &self.params, EXPLORER_CACHE_MAX_AGE_SECS)?
        {
            if let Ok(stats) = serde_json::from_str::<ExplorerStats>(&json) {
                return Ok(Some(stats));
            }
        }
        if self.cancel.load(Ordering::Relaxed) || self.requests >= self.budget {
            return Ok(None);
        }
        let client = &self.client;
        let rt = &self.rt;
        let ratings = &self.ratings;
        let resp = match with_rate_limit_retry(self.cancel, || {
            rt.block_on(client.explorer_lichess_stats(fen, ratings, &SPEEDS, 12))
        }) {
            Ok(r) => r,
            Err(e) if e == "cancelled" => return Ok(None),
            Err(e) => return Err(e),
        };
        self.requests += 1;
        let stats = ExplorerStats::from_response(&resp);
        if let Ok(json) = serde_json::to_string(&stats) {
            let _ = self.db.explorer_cache_put(fen, &self.params, &json);
        }
        Ok(Some(stats))
    }

    fn requests_used(&self) -> u32 {
        self.requests
    }
}

/// Run the gap finder for one side. Blocking: call from a worker thread.
pub fn run_gap_finder(
    db: &SqliteStore,
    opts: &GapOptions,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&GapProgress) -> bool,
) -> Result<GapRun, String> {
    let side = if opts.side.eq_ignore_ascii_case("black") {
        Color::Black
    } else {
        Color::White
    };
    let side_name = if side == Color::White {
        "White"
    } else {
        "Black"
    };
    let mut src = LiveSource {
        db,
        side: side_name.to_string(),
        course_id: opts.course_id.clone(),
        client: LichessClient::new(&opts.token),
        rt: runtime()?,
        params: format!(
            "lichess|r={}|s={}|m=12",
            opts.ratings
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(","),
            SPEEDS.join(",")
        ),
        ratings: opts.ratings.clone(),
        budget: opts.max_requests,
        requests: 0,
        cancel,
    };
    let mut params = GapParams::new(side);
    params.min_move_pct = opts.min_move_pct;
    let mut report = find_gaps(&mut src, &params, progress);
    if cancel.load(Ordering::Relaxed) {
        report.cancelled = true;
    }

    // How often the user's own games (this side) went through each gap position.
    let mut fen_lists: Vec<Vec<String>> = Vec::new();
    for g in db.get_games()? {
        if tree::user_side_for_game(&g.white, &g.black).as_deref() == Some(side_name) {
            fen_lists.push(game_plies(db, &g).into_iter().map(|(f, _)| f).collect());
        }
    }
    let counts = position_game_counts(&fen_lists);
    let reach = report
        .gaps
        .iter()
        .map(|g| {
            (
                g.fen.clone(),
                counts
                    .get(&db_manager::normalize_fen(&g.fen))
                    .copied()
                    .unwrap_or(0),
            )
        })
        .collect();
    Ok(GapRun {
        report,
        range_label: bucket_label(&opts.ratings),
        reach,
        games_total: fen_lists.len() as u32,
    })
}

// ----------------------------------------------- engine move / adoption

#[derive(Debug, Clone)]
pub struct EngineSuggestion {
    pub uci: String,
    pub san: String,
    /// Evaluation from the user's point of view, e.g. `+0.35` or `M3`.
    pub eval_text: String,
}

fn fen_after(fen: &str, uci: &str) -> Result<String, String> {
    let pos = parse_pos(fen).ok_or_else(|| format!("bad FEN '{fen}'"))?;
    let m = uci
        .parse::<Uci>()
        .map_err(|e| format!("bad UCI: {e}"))?
        .to_move(&pos)
        .map_err(|e| format!("illegal move: {e}"))?;
    let next = pos.play(&m).map_err(|e| e.to_string())?;
    Ok(Fen::from_position(next, EnPassantMode::Legal).to_string())
}

/// Stockfish's answer for the user after the opponent's gap move.
pub fn engine_reply(svc: &ForgeService, gap: &Gap, depth: u32) -> Result<EngineSuggestion, String> {
    let after = fen_after(&gap.fen, &gap.uci)?;
    let rep = svc.evaluate_fen(&after, depth, 1)?;
    let uci = rep.bestmove_uci.clone();
    if uci.is_empty() || uci == "(none)" {
        return Err("engine returned no move".into());
    }
    let san = rep
        .bestmove_san
        .clone()
        .or_else(|| uci_to_san(&after, &uci))
        .unwrap_or_else(|| uci.clone());
    let eval_text = rep
        .lines
        .first()
        .map(|l| {
            if l.score_display.starts_with('M') {
                l.score_display.clone()
            } else {
                format!("{:+.2}", l.score_cp as f64 / 100.0)
            }
        })
        .unwrap_or_default();
    Ok(EngineSuggestion {
        uci,
        san,
        eval_text,
    })
}

/// Add the opponent's gap move and (when known) the user's answer to the
/// repertoire graph. Returns the number of new edges.
pub fn add_gap_to_repertoire(
    svc: &mut ForgeService,
    gap: &Gap,
    side: &str,
    answer_uci: Option<&str>,
) -> Result<u32, String> {
    let r = svc.adopt_explorer_move(&gap.path_uci, &gap.uci, side, None)?;
    let mut new_edges = r.new_edges;
    if let Some(a) = answer_uci {
        let mut path = gap.path_uci.clone();
        path.push(gap.uci.clone());
        new_edges += svc.adopt_explorer_move(&path, a, side, None)?.new_edges;
    }
    Ok(new_edges)
}

// -------------------------------------------------------- results by line

struct DbGraph<'a> {
    db: &'a SqliteStore,
    cache: RefCell<HashMap<(String, String), Vec<MatchEdge>>>,
}

impl RepGraph for DbGraph<'_> {
    fn edges(&self, fen: &str, side: &str) -> Vec<MatchEdge> {
        let key = (fen.to_string(), side.to_string());
        if let Some(e) = self.cache.borrow().get(&key) {
            return e.clone();
        }
        let edges: Vec<MatchEdge> = self
            .db
            .get_repertoire_moves_from(fen, side)
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.source != "mistake")
            .map(|m| MatchEdge {
                uci: m.uci,
                move_id: m.id,
            })
            .collect();
        self.cache.borrow_mut().insert(key, edges.clone());
        edges
    }
}

#[derive(Debug, Clone)]
pub struct LineResults {
    pub groups: Vec<LineGroup>,
    pub games_total: u32,
    pub games_without_side: u32,
}

fn lines_for_edge(db: &SqliteStore, move_id: i64) -> Vec<LineRef> {
    let Ok(mut stmt) = db.conn.prepare_cached(
        "SELECT cl.id, c.title, cl.title FROM course_line_moves clm
         JOIN course_lines cl ON cl.id = clm.line_id
         JOIN course_chapters ch ON ch.id = cl.chapter_id
         JOIN courses c ON c.id = ch.course_id
         WHERE clm.move_id = ?1",
    ) else {
        return Vec::new();
    };
    stmt.query_map([move_id], |r| {
        Ok(LineRef {
            key: r.get(0)?,
            course_title: r.get(1)?,
            line_title: r.get(2)?,
        })
    })
    .map(|rows| rows.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

/// Map every game of the user onto the repertoire and group by course line.
pub fn compute_line_results(db: &SqliteStore) -> Result<LineResults, String> {
    let graph = DbGraph {
        db,
        cache: RefCell::new(HashMap::new()),
    };
    let mut edge_lines: HashMap<i64, Vec<LineRef>> = HashMap::new();
    let mut rows = Vec::new();
    let mut without_side = 0u32;
    let games = db.get_games()?;
    let total = games.len() as u32;
    for g in games {
        let Some(side) = tree::user_side_for_game(&g.white, &g.black) else {
            without_side += 1;
            continue;
        };
        let ucis: Vec<String> = game_plies(db, &g).into_iter().map(|(_, u)| u).collect();
        let m = match_game(&graph, &side, &ucis);
        for id in &m.matched_edge_ids {
            edge_lines
                .entry(*id)
                .or_insert_with(|| lines_for_edge(db, *id));
        }
        let line = pick_line(&m.matched_edge_ids, &edge_lines);
        let result = g.result.clone().unwrap_or_else(|| "*".to_string());
        rows.push((
            GameRow {
                game_id: g.id.clone(),
                opponent: if side == "White" {
                    g.black.clone()
                } else {
                    g.white.clone()
                },
                side: side.clone(),
                score: user_score(&result, &side),
                result,
                accuracy: game_accuracy(db, &g.id),
                matched_plies: m.matched_plies,
                deviator: m.deviator,
                deviation_label: m.deviation_label,
            },
            line,
        ));
    }
    Ok(LineResults {
        groups: group_by_line(rows),
        games_total: total,
        games_without_side: without_side,
    })
}

// ------------------------------------------------------------ model games

#[derive(Debug, Clone)]
pub struct LineEnd {
    pub course_title: String,
    pub line_title: String,
    pub side: String,
    pub fen: String,
}

/// Course lines (optionally filtered by course/line title) with the position at
/// the end of each line.
pub fn list_line_ends(
    db: &SqliteStore,
    filter: &str,
    limit: usize,
) -> Result<Vec<LineEnd>, String> {
    let like = format!("%{}%", filter.trim());
    let mut stmt = db
        .conn
        .prepare(
            "SELECT c.title, cl.title, n.side, n.fen
             FROM course_lines cl
             JOIN course_chapters ch ON ch.id = cl.chapter_id
             JOIN courses c ON c.id = ch.course_id
             JOIN course_line_moves clm ON clm.line_id = cl.id
               AND clm.ply_index = (SELECT MAX(ply_index) FROM course_line_moves WHERE line_id = cl.id)
             JOIN repertoire_moves m ON m.id = clm.move_id
             JOIN repertoire_nodes n ON n.id = m.child_id
             WHERE c.title LIKE ?1 OR cl.title LIKE ?1
             ORDER BY c.title COLLATE NOCASE, ch.sort_order, cl.sort_order, cl.title COLLATE NOCASE
             LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params![like, limit as i64], |r| {
            Ok(LineEnd {
                course_title: r.get(0)?,
                line_title: r.get(1)?,
                side: r.get(2)?,
                fen: r.get(3)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MasterGameRow {
    pub id: String,
    pub white: String,
    pub black: String,
    pub white_rating: Option<i32>,
    pub black_rating: Option<i32>,
    pub year: Option<i32>,
    /// `1-0`, `0-1` or `1/2-1/2`.
    pub result: String,
}

pub fn master_result(winner: Option<&str>) -> &'static str {
    match winner {
        Some("white") => "1-0",
        Some("black") => "0-1",
        _ => "1/2-1/2",
    }
}

/// Top masters games at `fen` (cached 30 days like the other explorer data).
pub fn masters_games(
    db: &SqliteStore,
    token: &str,
    fen: &str,
    cancel: &AtomicBool,
) -> Result<Vec<MasterGameRow>, String> {
    const PARAMS: &str = "masters-games|v1";
    if let Some(json) = db.explorer_cache_get(fen, PARAMS, EXPLORER_CACHE_MAX_AGE_SECS)? {
        if let Ok(rows) = serde_json::from_str::<Vec<MasterGameRow>>(&json) {
            return Ok(rows);
        }
    }
    let rt = runtime()?;
    let client = LichessClient::new(token);
    let resp = with_rate_limit_retry(cancel, || rt.block_on(client.explorer_masters_games(fen)))?;
    let rows: Vec<MasterGameRow> = resp
        .top_games
        .iter()
        .map(|g| MasterGameRow {
            id: g.id.clone(),
            white: g.white.name.clone(),
            black: g.black.name.clone(),
            white_rating: g.white.rating,
            black_rating: g.black.rating,
            year: g.year,
            result: master_result(g.winner.as_deref()).to_string(),
        })
        .collect();
    if let Ok(json) = serde_json::to_string(&rows) {
        let _ = db.explorer_cache_put(fen, PARAMS, &json);
    }
    Ok(rows)
}

/// Download a masters game PGN and store it like any imported game; returns the game id.
pub fn import_master_game(
    svc: &mut ForgeService,
    token: &str,
    master_id: &str,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let rt = runtime()?;
    let client = LichessClient::new(token);
    let pgn = with_rate_limit_retry(cancel, || {
        rt.block_on(client.explorer_master_pgn(master_id))
    })?;
    svc.ingest_pgn_game(&pgn, "masters")
}

/// Distinct normalized FENs from a list.
pub fn distinct_fens<'a>(fens: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    fens.into_iter().map(db_manager::normalize_fen).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    #[test]
    fn master_results_map_winner() {
        assert_eq!(master_result(Some("white")), "1-0");
        assert_eq!(master_result(Some("black")), "0-1");
        assert_eq!(master_result(None), "1/2-1/2");
    }

    #[test]
    fn fen_after_applies_move() {
        let f = fen_after(START, "e2e4").expect("fen");
        assert!(f.contains(" b KQkq"), "{f}");
        assert!(fen_after(START, "e2e5").is_err());
    }

    fn store() -> SqliteStore {
        use db_manager::TrainingStore;
        let mut db = SqliteStore::new_in_memory().expect("db");
        db.bootstrap().expect("bootstrap");
        db
    }

    #[test]
    fn line_results_group_games_and_report_deviation() {
        let mut db = store();
        let chapter = db.ensure_uncategorized_chapter("White").expect("chapter");
        tree::import_uci_line_as_course_line(
            &mut db,
            START,
            &["e2e4".into(), "c7c5".into(), "g1f3".into()],
            "White",
            "test",
            &chapter,
            "Open Sicilian",
        )
        .expect("line");
        let pgn_dev =
            "[White \"You\"]\n[Black \"Opp\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 1-0";
        let pgn_book =
            "[White \"You\"]\n[Black \"Opp2\"]\n[Result \"0-1\"]\n\n1. e4 c5 2. Nf3 d6 0-1";
        let mut svc = ForgeService::from_store(db, ":memory:", "");
        svc.ingest_pgn_game(pgn_dev, "test").expect("g1");
        svc.ingest_pgn_game(pgn_book, "test").expect("g2");
        let r = compute_line_results(&svc.db).expect("results");
        assert_eq!(r.games_total, 2);
        let in_line: Vec<_> = r.groups.iter().filter(|g| g.line.is_some()).collect();
        assert_eq!(in_line.len(), 1);
        assert_eq!(
            in_line[0].line.as_ref().expect("line").line_title,
            "Open Sicilian"
        );
        assert_eq!(in_line[0].games.len(), 2);
        let dev = in_line[0]
            .games
            .iter()
            .find(|g| g.opponent == "Opp")
            .expect("dev");
        assert_eq!(dev.deviator, Deviator::Opponent);
        assert_eq!(dev.deviation_label.as_deref(), Some("1...e5"));
        assert_eq!(dev.score, Some(1.0));
        let book = in_line[0]
            .games
            .iter()
            .find(|g| g.opponent == "Opp2")
            .expect("book");
        assert_eq!(book.deviator, Deviator::BookEnd);
        assert_eq!(book.matched_plies, 3);
        assert_eq!(in_line[0].score_pct(), Some(50.0));
    }

    #[test]
    fn line_ends_list_the_final_position() {
        let mut db = store();
        let chapter = db.ensure_uncategorized_chapter("White").expect("chapter");
        tree::import_uci_line_as_course_line(
            &mut db,
            START,
            &["e2e4".into(), "e7e5".into()],
            "White",
            "test",
            &chapter,
            "Open Game",
        )
        .expect("line");
        let ends = list_line_ends(&db, "open", 10).expect("ends");
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].line_title, "Open Game");
        assert!(ends[0]
            .fen
            .starts_with("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w"));
        assert!(list_line_ends(&db, "zzz", 10).expect("ends").is_empty());
    }

    #[test]
    fn distinct_fens_ignore_move_counters() {
        let s = distinct_fens([
            START,
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 3 7",
        ]);
        assert_eq!(s.len(), 1);
    }
}
