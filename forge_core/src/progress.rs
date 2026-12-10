//! Pure aggregations behind the Progress page: puzzle rating, game accuracy and
//! results, repertoire review pass rate, lines mastered, training time per day
//! (with streaks and the calendar heatmap) and time-management insights from the
//! PGN `%clk` comments. Everything takes plain rows and returns plain data, so the
//! controller only fetches rows and draws.
//!
//! Dates are UTC `YYYY-MM-DD` strings (the same clock the event tables use).
//!
//! # Training-time rule
//! Minutes per day are derived from the timestamps of `training_events` (minus
//! `mistake_tree`, which is logged when an analysis finishes, not while training) and
//! `review_events`, plus drill runs (a timestamp at the start and one per minute of the
//! run's recorded duration). Timestamps are de-duplicated and sorted; each event is credited
//! with the time until the next event when that gap is under [`GAP_CAP_SECS`] (5 minutes;
//! a longer pause counts as a break), and the last event of a session is credited
//! [`TAIL_SECS`] (1 minute). The credit goes to the day of the event it starts at.

use crate::fsrs::{replay_reviews, Rating};
use crate::phase::{phases_for_game, GamePhase};
use db_manager::{civil_from_days, day_number, MASTERY_STABILITY_DAYS};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const GAP_CAP_SECS: i64 = 300;
pub const TAIL_SECS: i64 = 60;
/// A move is "low on time" when the clock after it is under this share of the base time.
pub const LOW_TIME_SHARE: f64 = 0.10;
/// Minimum analysed moves in each bucket before the blunder-rate comparison is trusted.
const MIN_MOVES_FOR_RATE: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    Weeks4,
    Months3,
    All,
}

impl Range {
    pub fn from_key(key: &str) -> Self {
        match key {
            "3m" => Self::Months3,
            "all" => Self::All,
            _ => Self::Weeks4,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Weeks4 => "4w",
            Self::Months3 => "3m",
            Self::All => "all",
        }
    }
    pub fn days(self) -> Option<i64> {
        match self {
            Self::Weeks4 => Some(28),
            Self::Months3 => Some(91),
            Self::All => None,
        }
    }
}

/// First day (inclusive) shown for `range` ending today; `None` = no lower bound.
pub fn range_start(today: &str, range: Range) -> Option<i64> {
    let t = day_number(today)?;
    range.days().map(|d| t - d + 1)
}

fn in_range(day: i64, start: Option<i64>, today: i64) -> bool {
    day <= today && start.is_none_or(|s| day >= s)
}

fn day_of(ts: &str) -> Option<i64> {
    day_number(ts)
}

/// Seconds since the epoch for `YYYY-MM-DDTHH:MM:SS...`; a bare date counts as midnight.
pub fn epoch_secs(ts: &str) -> Option<i64> {
    let day = day_number(ts)?;
    let (h, m, s) = match ts.get(11..19) {
        Some(t) => {
            let mut it = t.split(':');
            (
                it.next()?.parse::<i64>().ok()?,
                it.next()?.parse::<i64>().ok()?,
                it.next()?.parse::<i64>().ok()?,
            )
        }
        None => (0, 0, 0),
    };
    Some(day * 86_400 + h * 3600 + m * 60 + s)
}

/// 0 = Monday.
fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

// ---------------------------------------------------------------- puzzle rating

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PuzzleTrend {
    /// (fractional day number, rating after the attempt), oldest first.
    pub points: Vec<(f64, f64)>,
    /// Solved or not, one per point.
    pub results: Vec<bool>,
    pub attempts: u32,
    pub solved: u32,
    pub start_rating: Option<f64>,
    pub end_rating: Option<f64>,
}

impl PuzzleTrend {
    pub fn delta(&self) -> Option<f64> {
        Some(self.end_rating? - self.start_rating?)
    }
}

/// `events` = (timestamp, rating after the attempt, solved), any order.
pub fn puzzle_trend(events: &[(String, f64, bool)], today: &str, range: Range) -> PuzzleTrend {
    let Some(t) = day_number(today) else {
        return PuzzleTrend::default();
    };
    let start = range_start(today, range);
    let mut sorted: Vec<&(String, f64, bool)> = events.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = PuzzleTrend::default();
    let mut before: Option<f64> = None;
    for (ts, rating, solved) in sorted {
        let (Some(day), Some(secs)) = (day_of(ts), epoch_secs(ts)) else {
            continue;
        };
        if !in_range(day, start, t) {
            if start.is_some_and(|s| day < s) {
                before = Some(*rating);
            }
            continue;
        }
        out.points.push((secs as f64 / 86_400.0, *rating));
        out.results.push(*solved);
        out.attempts += 1;
        out.solved += u32::from(*solved);
    }
    out.end_rating = out.points.last().map(|p| p.1);
    out.start_rating = before.or_else(|| out.points.first().map(|p| p.1));
    out
}

// ------------------------------------------------------------ accuracy + results

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Win,
    Draw,
    Loss,
}

/// Result of a finished game from the user's side; `None` when unfinished or the
/// user's side is unknown.
pub fn outcome_for(result: &str, user_is_white: Option<bool>) -> Option<Outcome> {
    match (result.trim(), user_is_white) {
        ("1/2-1/2", _) => Some(Outcome::Draw),
        ("1-0", Some(true)) | ("0-1", Some(false)) => Some(Outcome::Win),
        ("0-1", Some(true)) | ("1-0", Some(false)) => Some(Outcome::Loss),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GameRow {
    pub date: String,
    pub outcome: Option<Outcome>,
    /// overall, opening, middlegame, endgame.
    pub accuracy: [Option<f64>; 4],
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AccuracyTrend {
    /// One series per phase: (day number, accuracy), oldest first.
    pub series: [Vec<(f64, f64)>; 4],
    /// Analysed games behind each overall point (same order as `series[0]`).
    pub games_per_point: Vec<u32>,
    pub average: [Option<f64>; 4],
    pub games: u32,
    pub analysed: u32,
    pub wins: u32,
    pub draws: u32,
    pub losses: u32,
}

pub fn accuracy_trend(games: &[GameRow], today: &str, range: Range) -> AccuracyTrend {
    let mut out = AccuracyTrend::default();
    let Some(t) = day_number(today) else {
        return out;
    };
    let start = range_start(today, range);
    let mut rows: Vec<(i64, &GameRow)> = games
        .iter()
        .filter_map(|g| day_of(&g.date).map(|d| (d, g)))
        .filter(|(d, _)| in_range(*d, start, t))
        .collect();
    rows.sort_by_key(|(d, _)| *d);
    let mut sums = [0.0f64; 4];
    let mut counts = [0u32; 4];
    // One chart point per day (that day's mean): several games on one day would
    // otherwise stack at one x and draw a vertical zig-zag.
    let mut per_day: [BTreeMap<i64, (f64, u32)>; 4] = Default::default();
    for (day, g) in rows {
        out.games += 1;
        match g.outcome {
            Some(Outcome::Win) => out.wins += 1,
            Some(Outcome::Draw) => out.draws += 1,
            Some(Outcome::Loss) => out.losses += 1,
            None => {}
        }
        if g.accuracy[0].is_some() {
            out.analysed += 1;
        }
        for (i, acc) in g.accuracy.iter().enumerate() {
            if let Some(v) = acc {
                let e = per_day[i].entry(day).or_insert((0.0, 0));
                e.0 += v;
                e.1 += 1;
                sums[i] += v;
                counts[i] += 1;
            }
        }
    }
    out.games_per_point = per_day[0].values().map(|(_, n)| *n).collect();
    for (i, days) in per_day.iter().enumerate() {
        out.series[i] = days
            .iter()
            .map(|(d, (sum, n))| (*d as f64, sum / f64::from(*n)))
            .collect();
    }
    for i in 0..4 {
        out.average[i] = (counts[i] > 0).then(|| sums[i] / f64::from(counts[i]));
    }
    out
}

// ------------------------------------------------ repertoire pass rate + mastery

#[derive(Debug, Clone, PartialEq)]
pub struct WeekBar {
    /// Monday of the week, `YYYY-MM-DD`.
    pub week_start: String,
    pub reviews: u32,
    pub passes: u32,
}

impl WeekBar {
    pub fn rate(&self) -> Option<f64> {
        (self.reviews > 0).then(|| f64::from(self.passes) / f64::from(self.reviews))
    }
}

/// Weekly repertoire review pass rate. `events` = (timestamp, FSRS rating 1..=4); the
/// caller passes only real reviews (source `drill`). A review passes when the rating
/// is Hard or better (the move was recalled). Empty weeks inside the range appear
/// with zero reviews so the chart has no holes.
pub fn review_pass_weekly(events: &[(String, i32)], today: &str, range: Range) -> Vec<WeekBar> {
    let Some(t) = day_number(today) else {
        return Vec::new();
    };
    let mut start = range_start(today, range);
    let mut by_week: BTreeMap<i64, (u32, u32)> = BTreeMap::new();
    let days: Vec<(i64, i32)> = events
        .iter()
        .filter_map(|(ts, r)| day_of(ts).map(|d| (d, *r)))
        .collect();
    if start.is_none() {
        start = days.iter().map(|(d, _)| *d).min();
    }
    let Some(start) = start else {
        return Vec::new();
    };
    for (d, r) in days {
        if d < start || d > t {
            continue;
        }
        let e = by_week.entry(d - weekday(d)).or_default();
        e.0 += 1;
        e.1 += u32::from(r >= 2);
    }
    let first = start - weekday(start);
    let last = t - weekday(t);
    let mut out = Vec::new();
    let mut w = first;
    while w <= last && out.len() < 60 {
        let (reviews, passes) = by_week.get(&w).copied().unwrap_or((0, 0));
        out.push(WeekBar {
            week_start: civil_from_days(w),
            reviews,
            passes,
        });
        w += 7;
    }
    out
}

fn rating_of(v: i32) -> Option<Rating> {
    match v {
        1 => Some(Rating::Again),
        2 => Some(Rating::Hard),
        3 => Some(Rating::Good),
        4 => Some(Rating::Easy),
        _ => None,
    }
}

/// Day number on which each repertoire move first counted as mastered (2+ reviews and
/// FSRS stability of at least [`MASTERY_STABILITY_DAYS`]), found by replaying its review
/// history. `events` = (move id, timestamp, rating).
pub fn move_mastery_days(events: &[(i64, String, i32)]) -> HashMap<i64, i64> {
    let mut per_move: HashMap<i64, Vec<(String, Rating)>> = HashMap::new();
    for (mv, ts, r) in events {
        if let Some(rating) = rating_of(*r) {
            per_move.entry(*mv).or_default().push((ts.clone(), rating));
        }
    }
    let mut out = HashMap::new();
    for (mv, mut hist) in per_move {
        hist.sort_by(|a, b| a.0.cmp(&b.0));
        for k in 1..=hist.len() {
            let Some(card) = replay_reviews(&hist[..k]) else {
                continue;
            };
            if card.reps >= 2 && card.stability >= MASTERY_STABILITY_DAYS {
                if let Some(d) = day_of(&hist[k - 1].0) {
                    out.insert(mv, d);
                }
                break;
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MasteredTrend {
    /// (day number, lines mastered by the end of that day), one point per day in range.
    pub points: Vec<(f64, f64)>,
    pub now: u32,
    pub lines_tracked: u32,
}

/// Lines mastered over time. A line counts from the day its last required move became
/// mastered (see [`move_mastery_days`]). `lines` = required user moves per line.
/// Mastery that predates the review history (old SM-2 data) cannot be placed in time
/// and is not counted here.
pub fn mastered_trend(
    lines: &[Vec<i64>],
    mastery_days: &HashMap<i64, i64>,
    today: &str,
    range: Range,
) -> MasteredTrend {
    let mut out = MasteredTrend::default();
    let Some(t) = day_number(today) else {
        return out;
    };
    let mut line_days: Vec<i64> = Vec::new();
    for moves in lines.iter().filter(|m| !m.is_empty()) {
        out.lines_tracked += 1;
        let days: Option<Vec<i64>> = moves.iter().map(|m| mastery_days.get(m).copied()).collect();
        if let Some(d) = days.and_then(|d| d.into_iter().max()) {
            line_days.push(d);
        }
    }
    line_days.sort_unstable();
    out.now = line_days.iter().filter(|d| **d <= t).count() as u32;
    let first_day = line_days.first().copied().unwrap_or(t);
    let start = range_start(today, range).unwrap_or(first_day.min(t - 6));
    let start = start.min(t);
    let mut d = start;
    while d <= t {
        let n = line_days.iter().filter(|x| **x <= d).count();
        out.points.push((d as f64, n as f64));
        d += 1;
    }
    out
}

// ----------------------------------------------------------------- training time

/// Minutes of training per day (key `YYYY-MM-DD`), per the rule in the module docs.
pub fn daily_minutes(timestamps: &[String]) -> BTreeMap<String, f64> {
    let mut secs: Vec<i64> = timestamps.iter().filter_map(|t| epoch_secs(t)).collect();
    secs.sort_unstable();
    secs.dedup();
    let mut per_day: BTreeMap<i64, i64> = BTreeMap::new();
    for (i, s) in secs.iter().enumerate() {
        // A gap under the cap is working time; a longer one is a break, so only the tail counts.
        let credit = match secs.get(i + 1) {
            Some(next) if next - s < GAP_CAP_SECS => next - s,
            _ => TAIL_SECS,
        };
        *per_day.entry(s.div_euclid(86_400)).or_default() += credit;
    }
    per_day
        .into_iter()
        .map(|(d, s)| (civil_from_days(d), s as f64 / 60.0))
        .collect()
}

/// (current streak, best streak) in days with any activity. The current streak is still
/// alive when today has no activity yet but yesterday had.
pub fn streaks(active_days: &BTreeSet<i64>, today: &str) -> (u32, u32) {
    let Some(t) = day_number(today) else {
        return (0, 0);
    };
    let mut best = 0u32;
    let mut run = 0u32;
    let mut prev: Option<i64> = None;
    for &d in active_days {
        run = if prev == Some(d - 1) { run + 1 } else { 1 };
        best = best.max(run);
        prev = Some(d);
    }
    let mut cur = 0u32;
    let mut d = if active_days.contains(&t) { t } else { t - 1 };
    while active_days.contains(&d) {
        cur += 1;
        d -= 1;
    }
    (cur, best)
}

pub fn active_days(minutes: &BTreeMap<String, f64>) -> BTreeSet<i64> {
    minutes
        .iter()
        .filter(|(_, m)| **m > 0.0)
        .filter_map(|(d, _)| day_number(d))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeatCell {
    pub week: usize,
    /// 0 = Monday.
    pub weekday: usize,
    pub date: String,
    pub minutes: f64,
    /// 0 (none) to 4.
    pub level: u8,
    /// False for days after today.
    pub visible: bool,
}

pub fn heat_level(minutes: f64) -> u8 {
    match minutes {
        m if m < 0.5 => 0,
        m if m < 10.0 => 1,
        m if m < 20.0 => 2,
        m if m < 40.0 => 3,
        _ => 4,
    }
}

/// Calendar grid (columns = Monday-based weeks) for the range; "all" covers the
/// earliest activity up to 26 weeks back. Returns the cells and the week count.
pub fn heatmap(
    minutes: &BTreeMap<String, f64>,
    today: &str,
    range: Range,
) -> (Vec<HeatCell>, usize) {
    let Some(t) = day_number(today) else {
        return (Vec::new(), 0);
    };
    let first_active = minutes.keys().filter_map(|d| day_number(d)).min();
    let start = match range {
        Range::All => first_active.unwrap_or(t).max(t - 26 * 7),
        r => range_start(today, r).unwrap_or(t),
    };
    let first_monday = start - weekday(start);
    let last_monday = t - weekday(t);
    let weeks = ((last_monday - first_monday) / 7 + 1) as usize;
    let mut cells = Vec::with_capacity(weeks * 7);
    for w in 0..weeks {
        for wd in 0..7usize {
            let day = first_monday + (w as i64) * 7 + wd as i64;
            let date = civil_from_days(day);
            let m = minutes.get(&date).copied().unwrap_or(0.0);
            cells.push(HeatCell {
                week: w,
                weekday: wd,
                level: heat_level(m),
                minutes: m,
                visible: day <= t,
                date,
            });
        }
    }
    (cells, weeks)
}

// ------------------------------------------------------------ time management

/// All `[%clk h:mm:ss(.f)]` values in movetext order, in milliseconds.
pub fn extract_clocks(pgn: &str) -> Vec<u64> {
    let mut out = Vec::new();
    let mut rest = pgn;
    while let Some(i) = rest.find("[%clk ") {
        rest = &rest[i + 6..];
        let Some(end) = rest.find(']') else {
            break;
        };
        if let Some(ms) = parse_clock(rest[..end].trim()) {
            out.push(ms);
        }
        rest = &rest[end..];
    }
    out
}

fn parse_clock(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (
            h.parse::<f64>().ok()?,
            m.parse::<f64>().ok()?,
            s.parse::<f64>().ok()?,
        ),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    Some(((h * 3600.0 + m * 60.0 + sec) * 1000.0).round() as u64)
}

/// (base seconds, increment seconds) from a `TimeControl` header such as `600`,
/// `300+3` or `600+0`. Daily (`1/86400`) and `-` give `None`.
pub fn parse_time_control(tc: &str) -> Option<(u64, u64)> {
    let tc = tc.trim();
    if tc.is_empty() || tc.contains('/') || tc == "-" || tc == "?" {
        return None;
    }
    let mut it = tc.split('+');
    let base = it.next()?.trim().parse::<u64>().ok()?;
    let inc = it
        .next()
        .map_or(Some(0), |i| i.trim().parse::<u64>().ok())?;
    (base > 0).then_some((base, inc))
}

#[derive(Debug, Clone)]
pub struct ClockGame {
    pub pgn: String,
    pub user_white: bool,
    /// (1-based ply, mistake class) of the analysed positions; empty if not analysed.
    pub classes: Vec<(u32, Option<String>)>,
    /// Position before each chronological ply, to classify clock moves consistently.
    pub fens: Vec<String>,
    /// Number of moves in the game (from the PGN parser), to check the clocks line up.
    pub move_count: usize,
    pub time_control: Option<String>,
}

/// Index a shared phase for the fixed-size time-stat buckets.
pub fn phase_index(phase: GamePhase) -> usize {
    match phase {
        GamePhase::Opening => 0,
        GamePhase::Middlegame => 1,
        GamePhase::Endgame => 2,
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TimeStats {
    pub games_with_clocks: u32,
    pub games_low_time: u32,
    /// Average seconds per user move: opening, middlegame, endgame.
    pub avg_secs: [Option<f64>; 3],
    pub moves_by_phase: [u32; 3],
    pub low_moves: u32,
    pub low_blunders: u32,
    pub normal_moves: u32,
    pub normal_blunders: u32,
}

impl TimeStats {
    pub fn low_blunder_rate(&self) -> Option<f64> {
        (self.low_moves > 0).then(|| f64::from(self.low_blunders) / f64::from(self.low_moves))
    }
    pub fn normal_blunder_rate(&self) -> Option<f64> {
        (self.normal_moves > 0)
            .then(|| f64::from(self.normal_blunders) / f64::from(self.normal_moves))
    }
    pub fn low_time_share(&self) -> Option<f64> {
        (self.games_with_clocks > 0)
            .then(|| f64::from(self.games_low_time) / f64::from(self.games_with_clocks))
    }
}

/// Time-spent and low-time statistics for the user's moves. Games whose clock count
/// does not match the move count, or without a usable time control, are skipped.
/// "Low on time" = the clock after the move is under 10% of the base time; a blunder
/// is a move classified `Blunder`. Time spent per move = previous own clock + increment
/// - clock after the move (the first move is measured from the base time).
pub fn analyze_clocks(games: &[ClockGame]) -> TimeStats {
    let mut st = TimeStats::default();
    let mut spent_sum = [0.0f64; 3];
    for g in games {
        let Some((base, inc)) = g.time_control.as_deref().and_then(parse_time_control) else {
            continue;
        };
        let clocks = extract_clocks(&g.pgn);
        if clocks.is_empty() || clocks.len() != g.move_count {
            continue;
        }
        let base_ms = base * 1000;
        let inc_ms = inc * 1000;
        let threshold = (base_ms as f64 * LOW_TIME_SHARE) as u64;
        let mut prev = base_ms;
        let mut went_low = false;
        st.games_with_clocks += 1;
        let game_phases = if g.fens.len() == clocks.len() {
            phases_for_game(&g.fens.iter().map(String::as_str).collect::<Vec<_>>())
        } else {
            vec![GamePhase::Opening; clocks.len()]
        };
        for (i, &after) in clocks.iter().enumerate() {
            let ply = (i + 1) as u32;
            if (i % 2 == 0) != g.user_white {
                continue;
            }
            let spent = (prev + inc_ms).saturating_sub(after);
            prev = after;
            let ph = phase_index(game_phases.get(i).copied().unwrap_or(GamePhase::Opening));
            spent_sum[ph] += spent as f64 / 1000.0;
            st.moves_by_phase[ph] += 1;
            let low = after < threshold;
            went_low |= low;
            if let Some((_, Some(class))) = g.classes.iter().find(|(p, _)| *p == ply) {
                let blunder = class == "Blunder";
                if low {
                    st.low_moves += 1;
                    st.low_blunders += u32::from(blunder);
                } else {
                    st.normal_moves += 1;
                    st.normal_blunders += u32::from(blunder);
                }
            }
        }
        st.games_low_time += u32::from(went_low);
    }
    #[allow(clippy::needless_range_loop)]
    for ph in 0..3 {
        st.avg_secs[ph] =
            (st.moves_by_phase[ph] > 0).then(|| spent_sum[ph] / f64::from(st.moves_by_phase[ph]));
    }
    st
}

/// One deterministic sentence of advice from [`TimeStats`] (no LLM).
pub fn time_takeaway(st: &TimeStats) -> String {
    if st.games_with_clocks == 0 {
        return "No clock data yet: games imported with %clk comments (Chess.com, or Lichess with \
                clocks) unlock time-management insights."
            .to_string();
    }
    let pct = |v: f64| (v * 100.0).round() as i32;
    if let (Some(low), Some(normal)) = (st.low_blunder_rate(), st.normal_blunder_rate()) {
        if st.low_moves >= MIN_MOVES_FOR_RATE
            && st.normal_moves >= MIN_MOVES_FOR_RATE
            && low > normal * 1.5
            && low > 0.0
        {
            return format!(
                "You blunder {}% of moves when under 10% of your time versus {}% otherwise: \
                 budget your clock so the last minutes stay calm.",
                pct(low),
                pct(normal)
            );
        }
    }
    if let (Some(share), true) = (st.low_time_share(), st.games_low_time > 0) {
        return format!(
            "You dropped below 10% of your time in {}% of games ({} of {}): play the opening \
             faster to bank time for the middlegame.",
            pct(share),
            st.games_low_time,
            st.games_with_clocks
        );
    }
    if let (Some(open), Some(mid)) = (st.avg_secs[0], st.avg_secs[1]) {
        if open > mid * 1.3 && st.moves_by_phase[0] >= 5 {
            return format!(
                "You spend {open:.0}s per move in the opening but {mid:.0}s in the middlegame: \
                 save thinking time for the critical middlegame moves."
            );
        }
    }
    "Your clock use looks balanced: you never ran low on time in the games with clock data."
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "2026-12-08"; // a Tuesday

    #[test]
    fn weekday_and_range() {
        assert_eq!(weekday(day_number(TODAY).unwrap()), 1);
        assert_eq!(weekday(day_number("2026-12-07").unwrap()), 0);
        assert_eq!(Range::from_key("3m"), Range::Months3);
        assert_eq!(Range::from_key("junk"), Range::Weeks4);
        assert_eq!(
            range_start(TODAY, Range::Weeks4),
            Some(day_number("2026-11-11").unwrap())
        );
        assert_eq!(range_start(TODAY, Range::All), None);
    }

    #[test]
    fn puzzle_trend_uses_baseline_before_range() {
        let ev = vec![
            ("2026-01-01T10:00:00Z".to_string(), 1400.0, true),
            ("2026-12-01T10:00:00Z".to_string(), 1450.0, true),
            ("2026-12-02T10:00:00Z".to_string(), 1430.0, false),
            ("2026-12-09T10:00:00Z".to_string(), 9999.0, true), // future: ignored
        ];
        let t = puzzle_trend(&ev, TODAY, Range::Weeks4);
        assert_eq!(t.attempts, 2);
        assert_eq!(t.solved, 1);
        assert_eq!(t.start_rating, Some(1400.0));
        assert_eq!(t.end_rating, Some(1430.0));
        assert_eq!(t.delta(), Some(30.0));
        let all = puzzle_trend(&ev, TODAY, Range::All);
        assert_eq!(all.attempts, 3);
        assert_eq!(all.start_rating, Some(1400.0));
        assert!(puzzle_trend(&[], TODAY, Range::All).delta().is_none());
    }

    #[test]
    fn outcomes_follow_user_side() {
        assert_eq!(outcome_for("1-0", Some(true)), Some(Outcome::Win));
        assert_eq!(outcome_for("1-0", Some(false)), Some(Outcome::Loss));
        assert_eq!(outcome_for("1/2-1/2", None), Some(Outcome::Draw));
        assert_eq!(outcome_for("1-0", None), None);
        assert_eq!(outcome_for("*", Some(true)), None);
    }

    #[test]
    fn accuracy_trend_averages_and_counts() {
        let games = vec![
            GameRow {
                date: "2026-12-01".into(),
                outcome: Some(Outcome::Win),
                accuracy: [Some(80.0), Some(90.0), Some(70.0), None],
            },
            GameRow {
                date: "2026-12-05".into(),
                outcome: Some(Outcome::Loss),
                accuracy: [Some(60.0), Some(70.0), None, None],
            },
            GameRow {
                date: "2026-12-06".into(),
                outcome: Some(Outcome::Draw),
                accuracy: [None; 4],
            },
            GameRow {
                date: "2026-01-06".into(),
                outcome: Some(Outcome::Win),
                accuracy: [Some(99.0), None, None, None],
            },
        ];
        let t = accuracy_trend(&games, TODAY, Range::Weeks4);
        assert_eq!((t.games, t.analysed), (3, 2));
        assert_eq!((t.wins, t.draws, t.losses), (1, 1, 1));
        assert_eq!(t.average[0], Some(70.0));
        assert_eq!(t.average[1], Some(80.0));
        assert_eq!(t.average[2], Some(70.0));
        assert_eq!(t.average[3], None);
        assert_eq!(t.series[0].len(), 2);
        assert_eq!(accuracy_trend(&games, TODAY, Range::All).games, 4);
        // Two games on one day become one point at their mean.
        let mut same_day = games.clone();
        same_day[1].date = "2026-12-01".into();
        let t = accuracy_trend(&same_day, TODAY, Range::Weeks4);
        assert_eq!(t.series[0].len(), 1);
        assert_eq!(t.series[0][0].1, 70.0);
    }

    #[test]
    fn weekly_pass_rate_fills_empty_weeks() {
        let ev = vec![
            ("2026-11-16T10:00:00Z".to_string(), 3), // Monday 11-16 week
            ("2026-11-17T10:00:00Z".to_string(), 1),
            ("2026-12-07T10:00:00Z".to_string(), 2), // current week
            ("2026-12-08T10:00:00Z".to_string(), 4),
            ("2026-12-08T11:00:00Z".to_string(), 1),
        ];
        let w = review_pass_weekly(&ev, TODAY, Range::Weeks4);
        let starts: Vec<&str> = w.iter().map(|b| b.week_start.as_str()).collect();
        assert_eq!(
            starts,
            [
                "2026-11-09",
                "2026-11-16",
                "2026-11-23",
                "2026-11-30",
                "2026-12-07"
            ]
        );
        assert_eq!((w[1].reviews, w[1].passes), (2, 1));
        assert_eq!(w[1].rate(), Some(0.5));
        assert_eq!(w[2].rate(), None);
        assert_eq!((w[4].reviews, w[4].passes), (3, 2));
        assert!(review_pass_weekly(&[], TODAY, Range::All).is_empty());
        assert_eq!(review_pass_weekly(&ev, TODAY, Range::All).len(), 4); // starts at the first event
    }

    #[test]
    fn mastery_replay_needs_stable_history() {
        // Many spaced "Easy" reviews push stability past the mastery threshold.
        let mut ev = Vec::new();
        for d in [1, 3, 8, 20, 45, 90, 150] {
            ev.push((
                7i64,
                format!("2026-{:02}-{:02}T10:00:00Z", 1 + d / 28, 1 + d % 28),
                4,
            ));
        }
        ev.push((9, "2026-12-01T10:00:00Z".to_string(), 1));
        let m = move_mastery_days(&ev);
        assert!(m.contains_key(&7), "move 7 should reach mastery: {m:?}");
        assert!(!m.contains_key(&9));
        let mastered_day = m[&7];
        // A line needs all its required moves mastered.
        let lines = vec![vec![7], vec![7, 9], vec![]];
        let tr = mastered_trend(&lines, &m, TODAY, Range::All);
        assert_eq!(tr.lines_tracked, 2);
        assert_eq!(tr.now, 1);
        assert_eq!(tr.points.last().unwrap().1, 1.0);
        let before = tr.points.iter().find(|p| p.0 < mastered_day as f64);
        assert!(before.is_none_or(|p| p.1 == 0.0));
    }

    #[test]
    fn minutes_follow_the_gap_rule() {
        let ts: Vec<String> = [
            "2026-12-08T10:00:00Z",
            "2026-12-08T10:00:00Z", // duplicate (puzzle logs two rows at once)
            "2026-12-08T10:01:00Z", // +60s
            "2026-12-08T10:03:00Z", // +120s
            "2026-12-08T11:00:00Z", // long gap: previous event gets only the tail
            "2026-12-07T23:59:30Z", // lone event the day before: tail only
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let m = daily_minutes(&ts);
        // 10:00->10:01 60 + 10:01->10:03 120 + 10:03 tail 60 + 11:00 tail 60 = 300s
        assert_eq!(m["2026-12-08"], 5.0);
        // 23:59:30 -> next is 10:00 next day: gap capped to tail 60s, credited to 12-07.
        assert_eq!(m["2026-12-07"], 1.0);
        assert!(daily_minutes(&[]).is_empty());
    }

    #[test]
    fn streaks_current_and_best() {
        let days: BTreeSet<i64> = [
            "2026-12-01",
            "2026-12-02",
            "2026-12-03",
            "2026-12-06",
            "2026-12-07",
        ]
        .iter()
        .map(|d| day_number(d).unwrap())
        .collect();
        // Today (12-08) idle but yesterday active: current streak 2, best 3.
        assert_eq!(streaks(&days, TODAY), (2, 3));
        assert_eq!(streaks(&days, "2026-12-10"), (0, 3));
        assert_eq!(streaks(&BTreeSet::new(), TODAY), (0, 0));
        let mut with_today = days.clone();
        with_today.insert(day_number(TODAY).unwrap());
        assert_eq!(streaks(&with_today, TODAY), (3, 3));
    }

    #[test]
    fn heatmap_grid_shape() {
        let mut m = BTreeMap::new();
        m.insert("2026-12-08".to_string(), 25.0);
        m.insert("2026-12-02".to_string(), 3.0);
        let (cells, weeks) = heatmap(&m, TODAY, Range::Weeks4);
        assert_eq!(weeks, 5);
        assert_eq!(cells.len(), 35);
        let today = cells.iter().find(|c| c.date == TODAY).unwrap();
        assert_eq!((today.week, today.weekday, today.level), (4, 1, 3));
        assert_eq!(
            cells.iter().find(|c| c.date == "2026-12-02").unwrap().level,
            1
        );
        // Wednesday after today is hidden.
        assert!(
            !cells
                .iter()
                .find(|c| c.date == "2026-12-09")
                .unwrap()
                .visible
        );
        assert_eq!(cells[0].weekday, 0);
        assert_eq!(heat_level(0.2), 0);
        assert_eq!(heat_level(45.0), 4);
    }

    #[test]
    fn clock_parsing() {
        assert_eq!(
            extract_clocks(
                "1. e4 { [%clk 0:10:00] } e5 {[%clk 0:09:58.4]} 2. Nf3 { [%clk 1:00:01] }"
            ),
            vec![600_000, 598_400, 3_601_000]
        );
        assert_eq!(parse_time_control("600"), Some((600, 0)));
        assert_eq!(parse_time_control("300+3"), Some((300, 3)));
        assert_eq!(parse_time_control("1/86400"), None);
        assert_eq!(parse_time_control("-"), None);
    }

    fn clock_game(
        clks: &[&str],
        white: bool,
        tc: &str,
        classes: Vec<(u32, Option<String>)>,
    ) -> ClockGame {
        let fens = vec![
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_string();
            clks.len()
        ];
        clock_game_with_fens(clks, white, tc, classes, fens)
    }

    fn clock_game_with_fens(
        clks: &[&str],
        white: bool,
        tc: &str,
        classes: Vec<(u32, Option<String>)>,
        fens: Vec<String>,
    ) -> ClockGame {
        let mut pgn = String::new();
        for (i, c) in clks.iter().enumerate() {
            pgn.push_str(&format!("m{i} {{ [%clk {c}] }} "));
        }
        ClockGame {
            pgn,
            user_white: white,
            classes,
            fens,
            move_count: clks.len(),
            time_control: Some(tc.to_string()),
        }
    }

    #[test]
    fn time_stats_spent_and_low_time() {
        // 100s base, no increment. White (user) moves at plies 1, 3, 5.
        let g = clock_game_with_fens(
            &[
                "0:01:30", "0:01:38", "0:01:20", "0:01:30", "0:00:13", "0:01:00",
            ],
            true,
            "100",
            vec![
                (1, Some("Best".into())),
                (3, Some("Good".into())),
                (5, Some("Blunder".into())),
            ],
            vec![
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".into(),
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR b KQkq - 0 1".into(),
                "8/8/8/8/8/4k3/4P3/4K3 w - - 0 1".into(),
                "8/8/8/8/8/4k3/4P3/4K3 b - - 0 1".into(),
                "8/8/8/8/8/4k3/4P3/4K3 w - - 0 1".into(),
                "8/8/8/8/8/4k3/4P3/4K3 b - - 0 1".into(),
            ],
        );
        let st = analyze_clocks(&[g]);
        assert_eq!(st.games_with_clocks, 1);
        assert_eq!(st.games_low_time, 0); // no move was below 10% of 100s
                                          // The first clocked move is in the opening; after the fixture's ending
                                          // position, the next two user moves share the endgame bucket.
        assert_eq!(st.avg_secs[0], Some(10.0));
        assert!((st.avg_secs[2].unwrap() - 38.5).abs() < 1e-9);
        assert_eq!(st.moves_by_phase, [1, 0, 2]);
        assert_eq!(st.avg_secs[1], None);
        assert_eq!((st.low_moves, st.low_blunders), (0, 0));
        assert_eq!((st.normal_moves, st.normal_blunders), (3, 1));
        assert_eq!(st.low_blunder_rate(), None);
    }

    #[test]
    fn increment_and_mismatched_games() {
        // 60+2: first move leaves 58s -> spent 4s; second own move 55s -> 58+2-55 = 5s.
        let g = clock_game(
            &["0:00:58", "0:01:00", "0:00:55", "0:01:00"],
            true,
            "60+2",
            vec![],
        );
        let st = analyze_clocks(std::slice::from_ref(&g));
        assert!((st.avg_secs[0].unwrap() - 4.5).abs() < 1e-9);
        let mut bad = g;
        bad.move_count = 7;
        assert_eq!(analyze_clocks(&[bad]).games_with_clocks, 0);
        let mut daily = clock_game(&["0:00:58"], true, "1/86400", vec![]);
        daily.time_control = Some("1/86400".into());
        assert_eq!(analyze_clocks(&[daily]).games_with_clocks, 0);
    }

    #[test]
    fn takeaway_templates() {
        assert!(time_takeaway(&TimeStats::default()).starts_with("No clock data yet"));
        let blunder_heavy = TimeStats {
            games_with_clocks: 4,
            games_low_time: 2,
            low_moves: 10,
            low_blunders: 3,
            normal_moves: 100,
            normal_blunders: 4,
            ..Default::default()
        };
        assert_eq!(
            time_takeaway(&blunder_heavy),
            "You blunder 30% of moves when under 10% of your time versus 4% otherwise: budget \
             your clock so the last minutes stay calm."
        );
        let low_only = TimeStats {
            games_with_clocks: 4,
            games_low_time: 1,
            ..Default::default()
        };
        assert!(time_takeaway(&low_only).contains("25% of games (1 of 4)"));
        let slow_opening = TimeStats {
            games_with_clocks: 2,
            avg_secs: [Some(20.0), Some(8.0), None],
            moves_by_phase: [10, 10, 0],
            ..Default::default()
        };
        assert!(time_takeaway(&slow_opening).contains("20s per move in the opening"));
        let calm = TimeStats {
            games_with_clocks: 2,
            avg_secs: [Some(5.0), Some(8.0), None],
            moves_by_phase: [10, 10, 0],
            ..Default::default()
        };
        assert!(time_takeaway(&calm).starts_with("Your clock use looks balanced"));
    }
}
