//! Large puzzle libraries: the Lichess open puzzle database (CC0 CSV, optionally
//! zstd-compressed) and the user's own Lichess puzzle history.
//!
//! Stored representation (identical to `lichess_puzzle_to_record` in the app):
//! `id = "lichess_<PuzzleId>"`, `fen` = the position to solve (solver to move),
//! `solution_uci` = space-joined UCI moves starting with the solver's move,
//! `theme` = comma-joined Lichess theme keys, `difficulty` = Lichess rating.
//!
//! In the CSV the FEN is the position *before* the opponent's move and the first
//! entry of `Moves` is that opponent move, so conversion plays it first.

use crate::fsrs;
use crate::puzzle_themes::{primary_theme_key, rated_update};
use crate::service::uuid_now;
use crate::tree;
use db_manager::{
    PuzzleRecord, ReviewEventRecord, SqliteStore, TrainingEventRecord, TrainingStore,
};
use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, EnPassantMode, Position};
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

const USER: &str = "default_user";

/// Setting key: newest synced Lichess puzzle activity date (epoch ms).
pub const SETTING_ACTIVITY_SYNCED: &str = "puzzle_activity_synced_until";

// ---------------------------------------------------------------- conversion

/// Play `uci` on `pos`, returning a readable error.
fn play_uci(pos: &mut Chess, uci: &str) -> Result<(), String> {
    let m = uci
        .parse::<Uci>()
        .map_err(|e| format!("bad UCI {uci}: {e}"))?
        .to_move(pos)
        .map_err(|e| format!("illegal move {uci}: {e}"))?;
    pos.play_unchecked(&m);
    Ok(())
}

fn parse_fen(fen: &str) -> Result<Chess, String> {
    fen.parse::<Fen>()
        .map_err(|e| format!("bad FEN: {e}"))?
        .into_position(CastlingMode::Standard)
        .map_err(|e| format!("invalid position: {e}"))
}

/// Convert one row of the Lichess puzzle CSV into the stored representation.
/// `moves` is space-separated UCI; its first move is the opponent's.
pub fn csv_to_record(
    id: &str,
    fen: &str,
    moves: &str,
    rating: i32,
    themes: &str,
) -> Result<PuzzleRecord, String> {
    let mut it = moves.split_whitespace();
    let first = it.next().ok_or("empty Moves")?;
    let solution: Vec<&str> = it.collect();
    if solution.is_empty() {
        return Err("no solver move after the opponent move".into());
    }
    let mut pos = parse_fen(fen)?;
    play_uci(&mut pos, first)?;
    let solve_fen = Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string();
    for m in &solution {
        play_uci(&mut pos, m)?;
    }
    Ok(PuzzleRecord {
        id: format!("lichess_{id}"),
        fen: solve_fen,
        solution_uci: solution.join(" "),
        theme: themes.split_whitespace().collect::<Vec<_>>().join(","),
        difficulty: rating,
    })
}

// ------------------------------------------------------------------ sampling

/// Stratified reservoir sampler (algorithm R per stratum). Keeps at most `cap`
/// uniformly chosen items for every key, in a single pass.
pub struct StratifiedReservoir<K: Ord + Clone, T> {
    cap: usize,
    rng: u64,
    strata: BTreeMap<K, (Vec<T>, u64)>,
}

impl<K: Ord + Clone, T> StratifiedReservoir<K, T> {
    pub fn new(cap: usize, seed: u64) -> Self {
        Self {
            cap: cap.max(1),
            rng: seed | 1,
            strata: BTreeMap::new(),
        }
    }

    fn next_u64(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// How many items this stratum has been offered so far.
    pub fn seen(&self, key: &K) -> u64 {
        self.strata.get(key).map_or(0, |s| s.1)
    }

    /// Offer an item; `make` only runs if the item is kept.
    pub fn offer(&mut self, key: K, make: impl FnOnce() -> T) {
        let r = self.next_u64();
        let cap = self.cap;
        let entry = self.strata.entry(key).or_insert_with(|| (Vec::new(), 0));
        entry.1 += 1;
        if entry.0.len() < cap {
            entry.0.push(make());
        } else {
            let j = (r % entry.1) as usize;
            if j < cap {
                entry.0[j] = make();
            }
        }
    }

    pub fn strata_count(&self) -> usize {
        self.strata.len()
    }

    pub fn kept(&self) -> usize {
        self.strata.values().map(|s| s.0.len()).sum()
    }

    /// Final selection of at most `max_total` items. Beyond that limit the
    /// strata are drained round-robin so every theme and rating band keeps an
    /// equal share rather than the first strata winning.
    pub fn into_selection(self, max_total: usize) -> Vec<T> {
        let total = self.kept();
        let mut lists: Vec<std::vec::IntoIter<T>> = self
            .strata
            .into_values()
            .map(|(v, _)| v.into_iter())
            .collect();
        let mut out = Vec::with_capacity(total.min(max_total));
        while out.len() < max_total && out.len() < total {
            for l in lists.iter_mut() {
                if out.len() >= max_total {
                    break;
                }
                if let Some(x) = l.next() {
                    out.push(x);
                }
            }
        }
        out
    }
}

/// Themes that describe length, phase or outcome rather than the tactic; they
/// only decide the stratum when a puzzle has nothing else.
const TAG_THEMES: &[&str] = &[
    "short",
    "long",
    "veryLong",
    "oneMove",
    "advantage",
    "crushing",
    "equality",
    "master",
    "masterVsMaster",
    "superGM",
    "opening",
    "middlegame",
    "endgame",
];

/// Rating bucket: 100-point steps from 400 to 3000 (outside values clamp).
pub fn rating_bucket(rating: i32) -> i32 {
    (rating.clamp(400, 3000) / 100) * 100
}

// ------------------------------------------------------------------- options

#[derive(Debug, Clone)]
pub struct ImportOptions {
    /// Hard cap on puzzles added by one import.
    pub max_total: usize,
    /// Reservoir size per (theme, 100-point rating bucket) stratum.
    pub per_bucket: usize,
    pub min_rating: i32,
    pub max_rating: i32,
    /// Only puzzles with at least one of these theme keys (empty = all).
    pub themes: Vec<String>,
    pub max_rating_deviation: i32,
    pub min_popularity: i32,
    pub min_nb_plays: i32,
    pub seed: u64,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            max_total: 60_000,
            per_bucket: 150,
            min_rating: 400,
            max_rating: 3500,
            themes: Vec::new(),
            max_rating_deviation: 90,
            min_popularity: 85,
            min_nb_plays: 300,
            seed: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ImportProgress {
    pub phase: ImportPhase,
    pub lines: u64,
    pub passed_filter: u64,
    /// 0.0..=100.0 of the (compressed) input read, or of rows written.
    pub percent: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ImportPhase {
    #[default]
    Scanning,
    Writing,
}

impl ImportProgress {
    pub fn status_line(&self) -> String {
        match self.phase {
            ImportPhase::Scanning => format!(
                "Scanning puzzle database: {:.0}% ({} rows, {} pass the quality filter)",
                self.percent, self.lines, self.passed_filter
            ),
            ImportPhase::Writing => format!("Saving puzzles: {:.0}%", self.percent),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ImportSummary {
    pub rows_scanned: u64,
    pub passed_filter: u64,
    pub already_stored: u64,
    pub strata: usize,
    pub unreadable: u64,
    pub inserted: usize,
    pub elapsed: Duration,
    /// Theme key -> puzzles inserted by this import (primary theme).
    pub by_theme: BTreeMap<String, u32>,
}

impl ImportSummary {
    pub fn describe(&self) -> String {
        format!(
            "Imported {} new puzzles ({} rows scanned, {} passed the filter, {} already stored, {} themes x rating bands) in {:.1}s.",
            self.inserted,
            self.rows_scanned,
            self.passed_filter,
            self.already_stored,
            self.strata,
            self.elapsed.as_secs_f32()
        )
    }
}

// ------------------------------------------------------------------ importer

/// A row kept by the sampler (owned; only built when the reservoir keeps it).
struct Kept {
    id: String,
    fen: String,
    moves: String,
    rating: i32,
    themes: String,
}

struct CountingReader<R> {
    inner: R,
    count: Rc<Cell<u64>>,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count.set(self.count.get() + n as u64);
        Ok(n)
    }
}

/// Parsed numeric/text columns of one CSV line (borrowed).
struct Row<'a> {
    id: &'a str,
    fen: &'a str,
    moves: &'a str,
    rating: i32,
    rd: i32,
    popularity: i32,
    plays: i32,
    themes: &'a str,
}

fn parse_row(line: &str) -> Option<Row<'_>> {
    let mut f = line.split(',');
    let id = f.next()?;
    let fen = f.next()?;
    let moves = f.next()?;
    let rating = f.next()?.parse().ok()?;
    let rd = f.next()?.parse().ok()?;
    let popularity = f.next()?.parse().ok()?;
    let plays = f.next()?.parse().ok()?;
    let themes = f.next()?;
    Some(Row {
        id,
        fen,
        moves,
        rating,
        rd,
        popularity,
        plays,
        themes,
    })
}

/// Pick the stratum theme: the least-filled candidate (so rare themes are not
/// crowded out by common co-occurring tags), tags only as a fallback, and only
/// the user's requested themes when a theme filter is active.
fn stratum_theme<'a>(
    themes: &'a str,
    filter: &[String],
    bucket: i32,
    res: &StratifiedReservoir<(String, i32), Kept>,
) -> Option<&'a str> {
    let all = || themes.split_whitespace();
    let mut cands: Vec<&str> = if filter.is_empty() {
        all().filter(|t| !TAG_THEMES.contains(t)).collect()
    } else {
        all()
            .filter(|t| filter.iter().any(|f| f.eq_ignore_ascii_case(t)))
            .collect()
    };
    if cands.is_empty() && filter.is_empty() {
        let joined = themes.split_whitespace().collect::<Vec<_>>().join(",");
        return primary_theme_key(&joined).and_then(|k| all().find(|t| *t == k));
    }
    // Least-seen stratum first; ties go to the earliest-listed theme.
    cands.sort_by_key(|t| res.seen(&((*t).to_string(), bucket)));
    cands.first().copied()
}

/// Stream `path` (`.csv` or `.csv.zst`), sample a stratified selection of
/// quality puzzles that are not stored yet, and insert them in batched
/// transactions. Never holds more than the sample in memory.
pub fn import_puzzle_db(
    db: &mut SqliteStore,
    path: &Path,
    opts: &ImportOptions,
    progress: &mut dyn FnMut(&ImportProgress),
) -> Result<ImportSummary, String> {
    let started = Instant::now();
    let file =
        std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let total_bytes = file.metadata().map(|m| m.len()).unwrap_or(0).max(1);
    let counter = Rc::new(Cell::new(0u64));
    let counted = CountingReader {
        inner: file,
        count: counter.clone(),
    };
    let compressed = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zst"));
    let reader: Box<dyn Read> = if compressed {
        let mut dec =
            zstd::stream::read::Decoder::new(counted).map_err(|e| format!("zstd error: {e}"))?;
        dec.window_log_max(31)
            .map_err(|e| format!("zstd error: {e}"))?;
        Box::new(dec)
    } else {
        Box::new(counted)
    };
    let mut reader = BufReader::with_capacity(1 << 20, reader);

    let existing = db.all_puzzle_ids()?;
    let mut res: StratifiedReservoir<(String, i32), Kept> =
        StratifiedReservoir::new(opts.per_bucket, opts.seed);
    let mut summary = ImportSummary::default();
    let mut line = String::new();
    let mut last_report = Instant::now();
    let pct = |c: &Rc<Cell<u64>>| (c.get() as f64 / total_bytes as f64 * 100.0).min(100.0) as f32;

    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("read error after {} rows: {e}", summary.rows_scanned))?;
        if n == 0 {
            break;
        }
        let text = line.trim_end();
        let Some(row) = parse_row(text) else {
            continue; // header or malformed line
        };
        summary.rows_scanned += 1;
        if summary.rows_scanned % 20_000 == 0 && last_report.elapsed() > Duration::from_millis(250)
        {
            last_report = Instant::now();
            progress(&ImportProgress {
                phase: ImportPhase::Scanning,
                lines: summary.rows_scanned,
                passed_filter: summary.passed_filter,
                percent: pct(&counter),
            });
        }
        if row.rd > opts.max_rating_deviation
            || row.popularity < opts.min_popularity
            || row.plays < opts.min_nb_plays
            || row.rating < opts.min_rating
            || row.rating > opts.max_rating
        {
            continue;
        }
        let bucket = rating_bucket(row.rating);
        let Some(theme) = stratum_theme(row.themes, &opts.themes, bucket, &res) else {
            continue;
        };
        summary.passed_filter += 1;
        if existing.contains(&format!("lichess_{}", row.id)) {
            summary.already_stored += 1;
            continue;
        }
        let key = (theme.to_string(), bucket);
        res.offer(key, || Kept {
            id: row.id.to_string(),
            fen: row.fen.to_string(),
            moves: row.moves.to_string(),
            rating: row.rating,
            themes: row.themes.to_string(),
        });
    }

    summary.strata = res.strata_count();
    let selected = res.into_selection(opts.max_total);
    let mut records = Vec::with_capacity(selected.len());
    for k in &selected {
        match csv_to_record(&k.id, &k.fen, &k.moves, k.rating, &k.themes) {
            Ok(r) => records.push(r),
            Err(_) => summary.unreadable += 1,
        }
    }
    let total = records.len().max(1);
    let mut done = 0usize;
    for chunk in records.chunks(5_000) {
        summary.inserted += db.insert_puzzles_bulk(chunk, "lichess")?;
        for r in chunk {
            if let Some(t) = primary_theme_key(&r.theme) {
                *summary.by_theme.entry(t.to_string()).or_insert(0) += 1;
            }
        }
        done += chunk.len();
        progress(&ImportProgress {
            phase: ImportPhase::Writing,
            lines: summary.rows_scanned,
            passed_filter: summary.passed_filter,
            percent: done as f32 / total as f32 * 100.0,
        });
    }
    summary.elapsed = started.elapsed();
    Ok(summary)
}

/// Default location of the downloaded database.
pub fn default_puzzle_db_path() -> std::path::PathBuf {
    std::path::PathBuf::from(r"D:\gf-content\puzzles\lichess_db_puzzle.csv.zst")
}

// ------------------------------------------------------------ puzzle history

/// One line of `GET /api/puzzle/activity` (fields we use).
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityEntry {
    /// Epoch milliseconds of the attempt.
    pub date: i64,
    pub win: bool,
    pub puzzle_id: String,
    /// Position to solve (solver to move), as Lichess reports it.
    pub fen: String,
    pub solution: Vec<String>,
    pub themes: Vec<String>,
    pub rating: i32,
}

/// Epoch milliseconds -> `YYYY-MM-DDTHH:MM:SSZ` (the app's event timestamp format).
pub fn ms_to_timestamp(ms: i64) -> String {
    let secs = (ms.max(0) / 1000) as u64;
    let (y, m, d) = tree::days_to_ymd(secs / 86400);
    let rem = secs % 86400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Stored puzzle for an activity entry; checks the solution replays from the FEN.
pub fn activity_to_record(e: &ActivityEntry) -> Result<PuzzleRecord, String> {
    if e.solution.is_empty() {
        return Err("empty solution".into());
    }
    let mut pos = parse_fen(&e.fen)?;
    for m in &e.solution {
        play_uci(&mut pos, m)?;
    }
    Ok(PuzzleRecord {
        id: format!("lichess_{}", e.puzzle_id),
        fen: e.fen.clone(),
        solution_uci: e.solution.join(" "),
        theme: e.themes.join(","),
        difficulty: e.rating,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivitySummary {
    pub attempts_seen: usize,
    pub puzzles_added: usize,
    pub events_added: usize,
    /// Attempts already recorded (re-sync) or whose puzzle could not be read.
    pub already_synced: usize,
    pub unreadable: usize,
    /// Newest attempt date handled (epoch ms), 0 if none.
    pub newest_date: i64,
}

/// Store the puzzles of `entries` and record each attempt as a puzzle review
/// event (FSRS) plus a training event (Elo-style puzzle rating), oldest first.
/// Idempotent: an attempt is identified by puzzle id + date.
pub fn apply_activity(
    db: &mut SqliteStore,
    entries: &[ActivityEntry],
) -> Result<ActivitySummary, String> {
    let mut sorted: Vec<&ActivityEntry> = entries.iter().collect();
    sorted.sort_by_key(|e| e.date);
    let mut summary = ActivitySummary {
        attempts_seen: sorted.len(),
        ..Default::default()
    };
    let known: HashSet<String> = db.all_puzzle_ids()?;
    let mut new_puzzles: Vec<PuzzleRecord> = Vec::new();
    let mut queued: HashSet<String> = HashSet::new();
    for e in &sorted {
        match activity_to_record(e) {
            Ok(r) => {
                if !known.contains(&r.id) && queued.insert(r.id.clone()) {
                    new_puzzles.push(r);
                }
            }
            Err(_) => summary.unreadable += 1,
        }
    }
    summary.puzzles_added = db.insert_puzzles_bulk(&new_puzzles, "lichess")?;

    let mut rating = db.get_puzzle_rating(USER)?;
    let mut prior = db.get_review_events_by_type("puzzle")?.len();
    db.run_in_savepoint(|db| {
        for e in &sorted {
            summary.newest_date = summary.newest_date.max(e.date);
            let pid = format!("lichess_{}", e.puzzle_id);
            let event_id = format!("puzzle-lh-{}-{}", e.puzzle_id, e.date);
            if db.review_event_exists(&event_id)? {
                summary.already_synced += 1;
                continue;
            }
            if db.get_puzzle(&pid)?.is_none() {
                continue; // unreadable puzzle, counted above
            }
            let ts = ms_to_timestamp(e.date);
            let (new_rating, _) = rated_update(rating, e.rating, e.win, prior);
            rating = new_rating;
            prior += 1;
            db.insert_training_event(&TrainingEventRecord {
                id: format!("evt_lh_{}_{}_{}", e.puzzle_id, e.date, uuid_now()),
                user_id: USER.to_string(),
                kind: "puzzle".to_string(),
                target_id: pid.clone(),
                outcome: if e.win { "Correct" } else { "Failed" }.to_string(),
                score_delta: new_rating as f32,
                created_at: ts.clone(),
            })?;
            db.insert_review_event(&ReviewEventRecord {
                id: event_id,
                user_id: USER.to_string(),
                target_type: "puzzle".to_string(),
                target_id: pid,
                rating: fsrs::puzzle_rating(e.win, None, fsrs::PUZZLE_HESITATION_SECS) as i32,
                source: "lichess_history".to_string(),
                course_id: None,
                line_id: None,
                move_id: None,
                created_at: ts,
            })?;
            summary.events_added += 1;
        }
        Ok(())
    })?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // Real rows from lichess_db_puzzle.csv (Lichess puzzle database, CC0).
    const ROW1: &str = "00008,r6k/pp2r2p/4Rp1Q/3p4/8/1N1P2R1/PqP2bPP/7K b - - 0 24,f2g3 e6e7 b2b1 b3c1 b1c1 h6c1,1771,75,95,13890,crushing hangingPiece long middlegame,https://lichess.org/787zsVup/black#47,";
    const ROW2: &str = "0000D,5rk1/1p3ppp/pq3b2/8/8/1P1Q1N2/P4PPP/3R2K1 w - - 2 27,d3d6 f8d8 d6d8 f6d8,1572,74,89,3036,advantage endgame short,https://lichess.org/F8M8OS71#53,";

    #[test]
    fn converts_csv_row_playing_the_opponent_move_first() {
        let f: Vec<&str> = ROW1.split(',').collect();
        let r = csv_to_record(f[0], f[1], f[2], f[3].parse().unwrap(), f[7]).unwrap();
        assert_eq!(r.id, "lichess_00008");
        // After Black's f2g3 (opponent, capturing... ) it is White to move.
        assert!(r.fen.contains(" w "), "{}", r.fen);
        assert_eq!(r.solution_uci, "e6e7 b2b1 b3c1 b1c1 h6c1");
        assert_eq!(r.theme, "crushing,hangingPiece,long,middlegame");
        assert_eq!(r.difficulty, 1771);
        // The stored position reaches the same place as playing the CSV line.
        let mut pos = parse_fen(f[1]).unwrap();
        play_uci(&mut pos, "f2g3").unwrap();
        assert_eq!(
            r.fen,
            Fen::from_position(pos, EnPassantMode::Legal).to_string()
        );
    }

    #[test]
    fn second_row_and_bad_rows() {
        let f: Vec<&str> = ROW2.split(',').collect();
        let r = csv_to_record(f[0], f[1], f[2], 1572, f[7]).unwrap();
        assert_eq!(r.solution_uci, "f8d8 d6d8 f6d8");
        assert!(r.fen.contains(" b "), "{}", r.fen);
        assert!(csv_to_record("x", f[1], "d3d6", 1500, "").is_err());
        assert!(csv_to_record("x", f[1], "a1a8 b1b2", 1500, "").is_err());
        assert!(csv_to_record("x", "garbage", "e2e4 e7e5", 1500, "").is_err());
    }

    #[test]
    fn row_parser_reads_columns() {
        let r = parse_row(ROW1).unwrap();
        assert_eq!(
            (r.rating, r.rd, r.popularity, r.plays),
            (1771, 75, 95, 13890)
        );
        assert!(parse_row("PuzzleId,FEN,Moves,Rating,RatingDeviation,Popularity,NbPlays,Themes,GameUrl,OpeningTags").is_none());
    }

    #[test]
    fn reservoir_caps_each_stratum_and_is_roughly_uniform() {
        let mut r: StratifiedReservoir<&str, u32> = StratifiedReservoir::new(10, 42);
        for i in 0..1000u32 {
            r.offer("big", || i);
        }
        for i in 0..3u32 {
            r.offer("small", || 5000 + i);
        }
        assert_eq!(r.seen(&"big"), 1000);
        assert_eq!(r.kept(), 13);
        let all = r.into_selection(100);
        assert_eq!(all.len(), 13);
        let big: Vec<u32> = all.iter().copied().filter(|v| *v < 5000).collect();
        assert_eq!(big.len(), 10);
        // Not just the first 10 items: later items must have a chance.
        assert!(big.iter().any(|v| *v >= 10), "{big:?}");
    }

    #[test]
    fn selection_limit_is_round_robin_across_strata() {
        let mut r: StratifiedReservoir<u32, u32> = StratifiedReservoir::new(50, 7);
        for k in 0..4u32 {
            for i in 0..50u32 {
                r.offer(k, || k * 100 + i);
            }
        }
        let sel = r.into_selection(40);
        assert_eq!(sel.len(), 40);
        for k in 0..4u32 {
            assert_eq!(sel.iter().filter(|v| **v / 100 == k).count(), 10);
        }
    }

    #[test]
    fn rating_buckets_clamp() {
        assert_eq!(rating_bucket(399), 400);
        assert_eq!(rating_bucket(1771), 1700);
        assert_eq!(rating_bucket(2999), 2900);
        assert_eq!(rating_bucket(3400), 3000);
    }

    fn csv_line(id: &str, rating: i32, rd: i32, pop: i32, plays: i32, themes: &str) -> String {
        let f: Vec<&str> = ROW1.split(',').collect();
        format!(
            "{id},{},{},{rating},{rd},{pop},{plays},{themes},https://lichess.org/x,\n",
            f[1], f[2]
        )
    }

    #[test]
    fn import_filters_samples_and_skips_stored_ids() {
        let dir = std::env::temp_dir().join(format!("gf_puzzle_import_{}", uuid_now()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.csv");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "PuzzleId,FEN,Moves,Rating,RatingDeviation,Popularity,NbPlays,Themes,GameUrl,OpeningTags").unwrap();
        f.write_all(csv_line("aaaaa", 1500, 80, 90, 500, "fork short").as_bytes())
            .unwrap();
        f.write_all(csv_line("bbbbb", 1510, 80, 90, 500, "fork short").as_bytes())
            .unwrap();
        f.write_all(csv_line("ccccc", 1520, 200, 90, 500, "pin").as_bytes())
            .unwrap(); // RD too high
        f.write_all(csv_line("ddddd", 1530, 80, 10, 500, "pin").as_bytes())
            .unwrap(); // unpopular
        f.write_all(csv_line("eeeee", 2400, 80, 99, 9999, "mateIn2 long").as_bytes())
            .unwrap();
        drop(f);

        let mut db = SqliteStore::new_in_memory().unwrap();
        db.bootstrap().unwrap();
        db.insert_puzzles_bulk(
            &[PuzzleRecord {
                id: "lichess_bbbbb".into(),
                fen: "x".into(),
                solution_uci: "x".into(),
                theme: "fork".into(),
                difficulty: 1510,
            }],
            "lichess",
        )
        .unwrap();
        let mut ticks = 0;
        let s = import_puzzle_db(&mut db, &path, &ImportOptions::default(), &mut |_| {
            ticks += 1
        })
        .unwrap();
        assert_eq!(s.rows_scanned, 5);
        assert_eq!(s.passed_filter, 3);
        assert_eq!(s.already_stored, 1);
        assert_eq!(s.inserted, 2);
        assert!(ticks >= 1);
        assert!(db.get_puzzle("lichess_aaaaa").unwrap().is_some());
        assert!(db.get_puzzle("lichess_ccccc").unwrap().is_none());

        // Theme filter keeps only matching themes.
        let opts = ImportOptions {
            themes: vec!["mateIn2".into()],
            ..Default::default()
        };
        let s2 = import_puzzle_db(&mut db, &path, &opts, &mut |_| {}).unwrap();
        assert_eq!(s2.inserted, 0, "eeeee was stored by the first run");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn timestamp_format_matches_app_events() {
        assert_eq!(ms_to_timestamp(1_796_166_880_580), "2026-12-01T23:14:40Z");
        assert_eq!(ms_to_timestamp(0), "1970-01-01T00:00:00Z");
    }

    fn entry(id: &str, date: i64, win: bool) -> ActivityEntry {
        ActivityEntry {
            date,
            win,
            puzzle_id: id.into(),
            fen: "r4r2/1pp2p1k/p2p3p/b2n1P2/2qP2Q1/2P1R3/P4PPP/2R4K w - - 1 1".into(),
            solution: vec!["e3h3".into(), "c4d3".into(), "h3d3".into()],
            themes: vec!["middlegame".into(), "short".into(), "crushing".into()],
            rating: 2187,
        }
    }

    #[test]
    fn activity_sync_is_idempotent_and_records_review_events() {
        let mut db = SqliteStore::new_in_memory().unwrap();
        db.bootstrap().unwrap();
        let entries = vec![
            entry("1XuvU", 1_796_166_880_580, false),
            entry("1XuvU", 1_796_000_000_000, true),
            ActivityEntry {
                solution: vec!["a1a8".into()],
                ..entry("bad00", 1_796_100_000_000, true)
            },
        ];
        let s = apply_activity(&mut db, &entries).unwrap();
        assert_eq!(s.attempts_seen, 3);
        assert_eq!(s.puzzles_added, 1);
        assert_eq!(s.events_added, 2);
        assert_eq!(s.unreadable, 1);
        assert_eq!(s.newest_date, 1_796_166_880_580);
        let evs = db
            .get_review_events_for_target("puzzle", "lichess_1XuvU")
            .unwrap();
        assert_eq!(evs.len(), 2);
        let p = db.get_puzzle("lichess_1XuvU").unwrap().unwrap();
        assert_eq!(p.solution_uci, "e3h3 c4d3 h3d3");
        assert_eq!(p.theme, "middlegame,short,crushing");
        // Re-sync adds nothing.
        let again = apply_activity(&mut db, &entries).unwrap();
        assert_eq!(again.events_added, 0);
        assert_eq!(again.already_synced, 2);
        assert_eq!(
            db.get_review_events_for_target("puzzle", "lichess_1XuvU")
                .unwrap()
                .len(),
            2
        );
    }
}
