//! Daily training plan: a short session built from the user's own data. This module is
//! pure (inputs in, steps out); the controller gathers the inputs and records which
//! steps were finished from the day's real activity.
//!
//! Candidates: due repertoire line reviews, puzzles on one theme, one endgame drill, and
//! one recent unreviewed game. Each gets an explicit, explainable priority
//!
//! ```text
//! score = frequency x loss x forgetting / minutes-per-item
//! ```
//!
//! where every factor is a documented proxy built from data the app already has (see
//! [`Factors`]); there is no learned "learning gain" term and no bandit, because one
//! player does not produce enough data for either. Steps are ordered by score and the
//! plan's minutes are filled greedily in that order, keeping variety: no activity takes
//! more than [`MAX_ACTIVITY_SHARE`] of the minutes while anything else can use them.
//! Minutes per item come from the user's own measured averages, falling back to fixed
//! estimates (1.5 min per line, 1 min per puzzle, 4 min drill, 6 min game).

use crate::puzzle_themes::{theme_name, THEMES};

pub const PLAN_MINUTES_CHOICES: [u32; 3] = [10, 20, 40];
pub const DEFAULT_PLAN_MINUTES: u32 = 20;
pub const SETTING_PLAN_MINUTES: &str = "plan_minutes";

pub const STEP_REVIEWS: &str = "reviews";
pub const STEP_PUZZLES: &str = "puzzles";
pub const STEP_ENDGAME: &str = "endgame";
pub const STEP_GAME: &str = "game";

/// Fallback minutes per line review (about 6 answers of 15 s).
pub const FALLBACK_LINE_MIN: f64 = 1.5;
/// Fallback minutes per puzzle.
pub const FALLBACK_PUZZLE_MIN: f64 = 1.0;
const ENDGAME_MIN: f64 = 4.0;
const GAME_MIN: f64 = 6.0;
/// A line review is about this many answers, to turn seconds per answer into minutes.
const LINE_ANSWERS: f64 = 6.0;
/// Smallest plan length that still includes a game review.
const GAME_MIN_PLAN: u32 = 20;
const MIN_PUZZLES: u32 = 3;
/// No activity takes more than this share of the minutes while others can use them.
pub const MAX_ACTIVITY_SHARE: f64 = 0.6;
/// Timed answers needed before the measured average replaces the fixed estimate.
pub const MIN_TIMING_SAMPLES: u32 = 5;

/// Stand-ins when a factor has no data, so a missing factor neither wins nor loses.
pub const NEUTRAL_FREQUENCY: f64 = 0.25;
pub const NEUTRAL_LOSS_PAWNS: f64 = 1.0;
pub const NEUTRAL_FORGETTING: f64 = 0.3;
/// Smallest frequency a theme with no game mistakes gets (so it can still be ranked).
const MIN_FREQUENCY: f64 = 0.05;
/// Share of the user's mistakes a freshly played, unreviewed game stands for.
const GAME_FREQUENCY: f64 = 0.5;
/// Mistakes after this ply (move 30) count as late-game for the endgame drill.
const LATE_PLY: i64 = 60;
/// Mistakes up to this ply count as opening mistakes for line reviews.
const OPENING_PLY: i64 = 30;
/// Due lines at which line reviews count as fully frequent.
const DUE_LINES_FULL: f64 = 20.0;

/// Snap a stored/typed value to one of the allowed plan lengths.
pub fn normalize_minutes(m: u32) -> u32 {
    if PLAN_MINUTES_CHOICES.contains(&m) {
        m
    } else {
        DEFAULT_PLAN_MINUTES
    }
}

/// FSRS retrievability `R = (1 + t / (9 S))^-1`: the chance an item is still
/// remembered `t` days after its last review when its stability is `S` days
/// (R = 0.5 at t = 9 S). Unknown or
/// non-positive stability means nothing is retained once any time has passed.
pub fn retrievability(days_since_review: f64, stability: f64) -> f64 {
    let t = days_since_review.max(0.0);
    if stability <= 0.0 {
        return if t > 0.0 { 0.0 } else { 1.0 };
    }
    1.0 / (1.0 + t / (9.0 * stability))
}

/// Mean `1 - R` over (stability, days since last review) pairs; None when empty.
pub fn mean_forgetting(states: &[(f64, f64)]) -> Option<f64> {
    if states.is_empty() {
        return None;
    }
    let sum: f64 = states
        .iter()
        .map(|(s, t)| 1.0 - retrievability(*t, *s))
        .sum();
    Some(sum / states.len() as f64)
}

/// One of the user's mistakes in a reviewed game.
#[derive(Debug, Clone, PartialEq)]
pub struct MistakeRow {
    pub ply: i64,
    /// Tactical motif tag from the game analysis (`hanging_piece`), may be empty.
    pub motif: String,
    pub loss_cp: f64,
}

/// Aggregates of the user's game mistakes used as the frequency and loss factors.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mistakes {
    pub total: u32,
    pub avg_loss_cp: Option<f64>,
    /// Average loss of mistakes in the opening (first 15 moves).
    pub opening_loss_cp: Option<f64>,
    /// Mistakes after move 30 and their average loss.
    pub late_count: u32,
    pub late_loss_cp: Option<f64>,
}

fn mean(v: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = v.fold((0.0, 0u32), |(s, n), x| (s + x, n + 1));
    (n > 0).then(|| sum / f64::from(n))
}

pub fn summarize_mistakes(rows: &[MistakeRow]) -> Mistakes {
    let late: Vec<f64> = rows
        .iter()
        .filter(|r| r.ply > LATE_PLY)
        .map(|r| r.loss_cp)
        .collect();
    Mistakes {
        total: rows.len() as u32,
        avg_loss_cp: mean(rows.iter().map(|r| r.loss_cp)),
        opening_loss_cp: mean(
            rows.iter()
                .filter(|r| r.ply <= OPENING_PLY)
                .map(|r| r.loss_cp),
        ),
        late_count: late.len() as u32,
        late_loss_cp: mean(late.iter().copied()),
    }
}

/// What is known about one puzzle theme.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThemeEvidence {
    pub key: String,
    pub name: String,
    /// Past puzzle attempts on the theme and how many failed.
    pub attempts: u32,
    pub failures: u32,
    /// Game mistakes with this motif and their average loss.
    pub mistakes: u32,
    pub mistake_loss_cp: Option<f64>,
}

/// The factors behind one candidate's priority, each in plain units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Factors {
    /// 0..=1: how often the concept shows up (share of game mistakes, or due lines).
    pub frequency: f64,
    /// Average loss in pawns when it goes wrong.
    pub loss_pawns: f64,
    /// 0..=1: `1 - R` for scheduled items, failure rate for themes and drills.
    pub forgetting: f64,
    /// Minutes one item takes (measured average, or the fixed fallback).
    pub minutes_per_item: f64,
}

impl Factors {
    /// Priority per minute of training.
    pub fn score(&self) -> f64 {
        self.frequency * self.loss_pawns * self.forgetting / self.minutes_per_item.max(0.1)
    }
}

fn pawns(cp: Option<f64>) -> f64 {
    cp.map_or(NEUTRAL_LOSS_PAWNS, |c| (c / 100.0).clamp(0.1, 10.0))
}

impl ThemeEvidence {
    fn factors(&self, total_mistakes: u32, minutes_per_item: f64) -> Factors {
        Factors {
            frequency: if total_mistakes == 0 {
                NEUTRAL_FREQUENCY
            } else {
                (f64::from(self.mistakes) / f64::from(total_mistakes)).max(MIN_FREQUENCY)
            },
            loss_pawns: pawns(self.mistake_loss_cp.filter(|_| self.mistakes > 0)),
            forgetting: if self.attempts >= 2 {
                (f64::from(self.failures) / f64::from(self.attempts)).max(MIN_FREQUENCY)
            } else {
                NEUTRAL_FORGETTING
            },
            minutes_per_item,
        }
    }
}

/// Evidence per tactic theme that has stored puzzles and either a failed puzzle after
/// 2+ attempts or a game mistake with that motif.
pub fn theme_evidence(
    attempts: &[(String, bool)],
    stored: &[(String, u32)],
    mistakes: &[MistakeRow],
) -> Vec<ThemeEvidence> {
    let usable = |key: &str| {
        stored
            .iter()
            .any(|(k, n)| *n > 0 && k.eq_ignore_ascii_case(key))
    };
    let is_tactic = |key: &str| {
        THEMES
            .iter()
            .any(|(k, _, g)| k.eq_ignore_ascii_case(key) && matches!(*g, "Tactics" | "Checkmates"))
    };
    let mut map: std::collections::BTreeMap<String, ThemeEvidence> = Default::default();
    let mut loss_sum: std::collections::BTreeMap<String, f64> = Default::default();
    for (csv, solved) in attempts {
        for key in csv.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            if is_tactic(key) && usable(key) {
                let e = map.entry(key.to_string()).or_insert_with(|| ThemeEvidence {
                    key: key.to_string(),
                    name: theme_name(key),
                    ..Default::default()
                });
                e.attempts += 1;
                e.failures += u32::from(!*solved);
            }
        }
    }
    for m in mistakes {
        let Some(key) = motif_to_theme_key(&m.motif).filter(|k| usable(k)) else {
            continue;
        };
        let e = map.entry(key.clone()).or_insert_with(|| ThemeEvidence {
            key: key.clone(),
            name: theme_name(&key),
            ..Default::default()
        });
        e.mistakes += 1;
        *loss_sum.entry(key).or_default() += m.loss_cp;
    }
    for (k, e) in map.iter_mut() {
        if e.mistakes > 0 {
            e.mistake_loss_cp = loss_sum.get(k).map(|s| s / f64::from(e.mistakes));
        }
    }
    map.into_values()
        .filter(|e| e.mistakes >= 1 || (e.attempts >= 2 && e.failures >= 1))
        .collect()
}

/// The theme with the highest priority (ties: more mistakes, more attempts, then key).
pub fn best_theme(evidence: Vec<ThemeEvidence>, total_mistakes: u32) -> Option<ThemeEvidence> {
    evidence.into_iter().max_by(|a, b| {
        let sa = a.factors(total_mistakes, 1.0).score();
        let sb = b.factors(total_mistakes, 1.0).score();
        sa.total_cmp(&sb)
            .then(a.mistakes.cmp(&b.mistakes))
            .then(a.attempts.cmp(&b.attempts))
            .then(b.key.cmp(&a.key))
    })
}

/// How well an endgame drill is known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mastery {
    #[default]
    NotMastered,
    PassedWithHelp,
    Mastered,
}

impl Mastery {
    fn forgetting(self) -> f64 {
        match self {
            Mastery::NotMastered => 0.8,
            Mastery::PassedWithHelp => 0.5,
            Mastery::Mastered => 0.15,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanInputs {
    pub minutes: u32,
    /// Lines with a repertoire review due now.
    pub due_lines: u32,
    /// Mean `1 - R` of the due moves, if their FSRS state is known.
    pub review_forgetting: Option<f64>,
    /// The highest-priority puzzle theme, if any.
    pub theme: Option<ThemeEvidence>,
    /// The user's game mistakes, summarised.
    pub mistakes: Mistakes,
    /// (drill id, title).
    pub endgame: Option<(String, String)>,
    pub endgame_mastery: Mastery,
    /// (game id, label) of a recent game that was never analysed.
    pub review_game: Option<(String, String)>,
    /// Measured seconds per solved puzzle / per drill answer; None = no data yet.
    pub avg_puzzle_secs: Option<f64>,
    pub avg_drill_secs: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanStep {
    pub key: &'static str,
    pub title: String,
    /// One line saying why this step is in the plan.
    pub why: String,
    pub est_min: u32,
    /// Items to finish (line reviews, puzzles, drills, games).
    pub goal: u32,
    /// Theme key / drill id / game id the Start button presets; empty for none.
    pub target: String,
    /// The priority this step was ranked by.
    pub score: f64,
}

/// A planned activity before minutes are assigned.
struct Candidate {
    key: &'static str,
    factors: Factors,
    min_items: u32,
    /// None = as many as the time allows.
    max_items: Option<u32>,
    /// Items assigned so far.
    items: u32,
}

impl Candidate {
    fn cost(&self, items: u32) -> u32 {
        (f64::from(items) * self.factors.minutes_per_item - 1e-9)
            .ceil()
            .max(0.0) as u32
    }
    fn can_grow(&self) -> bool {
        self.max_items.is_none_or(|m| self.items < m)
    }
}

fn percent(x: f64) -> u32 {
    (x * 100.0).round().clamp(0.0, 100.0) as u32
}

/// Turn a measured average into minutes per item, or the fixed fallback.
fn line_minutes(avg_drill_secs: Option<f64>) -> f64 {
    avg_drill_secs.map_or(FALLBACK_LINE_MIN, |s| {
        (s * LINE_ANSWERS / 60.0).clamp(0.5, 6.0)
    })
}

fn puzzle_minutes(avg_puzzle_secs: Option<f64>) -> f64 {
    avg_puzzle_secs.map_or(FALLBACK_PUZZLE_MIN, |s| (s / 60.0).clamp(0.25, 5.0))
}

pub fn build_plan(inp: &PlanInputs) -> Vec<PlanStep> {
    let minutes = normalize_minutes(inp.minutes);
    let total = inp.mistakes.total;
    let mut cands: Vec<Candidate> = Vec::new();

    if inp.due_lines > 0 {
        cands.push(Candidate {
            key: STEP_REVIEWS,
            factors: Factors {
                frequency: (f64::from(inp.due_lines) / DUE_LINES_FULL).min(1.0),
                loss_pawns: pawns(inp.mistakes.opening_loss_cp),
                forgetting: inp.review_forgetting.unwrap_or(NEUTRAL_FORGETTING),
                minutes_per_item: line_minutes(inp.avg_drill_secs),
            },
            min_items: 1,
            max_items: Some(inp.due_lines),
            items: 0,
        });
    }
    let theme_factors = match &inp.theme {
        Some(t) => t.factors(total, puzzle_minutes(inp.avg_puzzle_secs)),
        None => Factors {
            frequency: NEUTRAL_FREQUENCY,
            loss_pawns: NEUTRAL_LOSS_PAWNS,
            forgetting: NEUTRAL_FORGETTING,
            minutes_per_item: puzzle_minutes(inp.avg_puzzle_secs),
        },
    };
    cands.push(Candidate {
        key: STEP_PUZZLES,
        factors: theme_factors,
        min_items: MIN_PUZZLES,
        max_items: None,
        items: 0,
    });
    if inp.endgame.is_some() {
        cands.push(Candidate {
            key: STEP_ENDGAME,
            factors: Factors {
                frequency: if total == 0 {
                    NEUTRAL_FREQUENCY
                } else {
                    (f64::from(inp.mistakes.late_count) / f64::from(total)).max(MIN_FREQUENCY)
                },
                loss_pawns: pawns(inp.mistakes.late_loss_cp),
                forgetting: inp.endgame_mastery.forgetting(),
                minutes_per_item: ENDGAME_MIN,
            },
            min_items: 1,
            max_items: Some(1),
            items: 0,
        });
    }
    if inp.review_game.is_some() && minutes >= GAME_MIN_PLAN {
        cands.push(Candidate {
            key: STEP_GAME,
            factors: Factors {
                frequency: GAME_FREQUENCY,
                loss_pawns: pawns(inp.mistakes.avg_loss_cp),
                forgetting: 1.0,
                minutes_per_item: GAME_MIN,
            },
            min_items: 1,
            max_items: Some(1),
            items: 0,
        });
    }
    // Highest priority first; candidates were pushed in a fixed order, so ties are stable.
    cands.sort_by(|a, b| b.factors.score().total_cmp(&a.factors.score()));

    // Everything that fits gets its minimum, lowest priority dropped first. The puzzle
    // step is never dropped: it is what an empty plan falls back to.
    while cands.iter().map(|c| c.cost(c.min_items)).sum::<u32>() > minutes && cands.len() > 1 {
        let drop = cands
            .iter()
            .rposition(|c| c.key != STEP_PUZZLES)
            .unwrap_or(cands.len() - 1);
        cands.remove(drop);
    }

    // If even the last activity's usual minimum overruns the budget (slow puzzles on a
    // short plan), let it take fewer items, down to one, so the plan fits.
    if let [only] = cands.as_mut_slice() {
        while only.min_items > 1 && only.cost(only.min_items) > minutes {
            only.min_items -= 1;
        }
    }

    // Greedy fill in priority order. Each takes what is left after reserving the
    // minimums of the lower-ranked ones, up to the variety cap.
    let cap = if cands.len() > 1 {
        (f64::from(minutes) * MAX_ACTIVITY_SHARE).floor() as u32
    } else {
        minutes
    };
    let mut remaining = minutes;
    for i in 0..cands.len() {
        let reserve: u32 = cands[i + 1..].iter().map(|c| c.cost(c.min_items)).sum();
        let c = &mut cands[i];
        let min_cost = c.cost(c.min_items);
        let limit = remaining.saturating_sub(reserve).min(cap).max(min_cost);
        let mut items = c.min_items;
        c.items = items;
        while c.can_grow() && c.cost(items + 1) <= limit {
            items += 1;
            c.items = items;
        }
        c.items = items;
        remaining = remaining.saturating_sub(c.cost(items));
    }
    // Leftover minutes (rounding, or small activities that ran out of items): first
    // within the cap, then past it only because nothing else can use the time.
    for respect_cap in [true, false] {
        loop {
            let mut grew = false;
            for c in cands.iter_mut() {
                let extra = c.cost(c.items + 1).saturating_sub(c.cost(c.items));
                let over = respect_cap && c.cost(c.items + 1) > cap;
                if c.can_grow() && extra <= remaining && !over {
                    c.items += 1;
                    remaining -= extra;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
    }

    cands.iter().map(|c| step_for(c, inp)).collect()
}

fn step_for(c: &Candidate, inp: &PlanInputs) -> PlanStep {
    let est_min = c.cost(c.items);
    let score = c.factors.score();
    let total = inp.mistakes.total;
    match c.key {
        STEP_REVIEWS => {
            let lines = c.items;
            let mut why = format!("{} due line{}", inp.due_lines, plural(inp.due_lines));
            if let Some(f) = inp.review_forgetting {
                why.push_str(&format!(", recall about {}%", percent(1.0 - f)));
            }
            if inp.due_lines > lines {
                why.push_str("; the rest can wait");
            }
            PlanStep {
                key: STEP_REVIEWS,
                title: format!("Review {lines} due line{}", plural(lines)),
                why,
                est_min,
                goal: lines,
                target: String::new(),
                score,
            }
        }
        STEP_PUZZLES => {
            let puzzles = c.items;
            let (title, why, target) = match &inp.theme {
                Some(t) => (
                    format!("Solve {puzzles} {} puzzles", t.name),
                    theme_why(t, total),
                    t.key.clone(),
                ),
                None => (
                    format!("Solve {puzzles} puzzles"),
                    "Scheduled by your puzzle history".to_string(),
                    String::new(),
                ),
            };
            PlanStep {
                key: STEP_PUZZLES,
                title,
                why,
                est_min,
                goal: puzzles,
                target,
                score,
            }
        }
        STEP_ENDGAME => {
            let (id, title) = inp.endgame.clone().unwrap_or_default();
            let status = match inp.endgame_mastery {
                Mastery::NotMastered => "you haven't mastered this drill yet",
                Mastery::PassedWithHelp => "you passed with help, try it unaided",
                Mastery::Mastered => "mastered before, a refresher keeps it sharp",
            };
            let why = if total > 0 && inp.mistakes.late_count > 0 {
                format!(
                    "{}% of your game mistakes come after move 30; {status}",
                    percent(f64::from(inp.mistakes.late_count) / f64::from(total))
                )
            } else {
                let mut s = status.to_string();
                s[..1].make_ascii_uppercase();
                s
            };
            PlanStep {
                key: STEP_ENDGAME,
                title: format!("Endgame drill: {title}"),
                why,
                est_min,
                goal: 1,
                target: id,
                score,
            }
        }
        _ => {
            let (id, label) = inp.review_game.clone().unwrap_or_default();
            PlanStep {
                key: STEP_GAME,
                title: "Review a recent game".to_string(),
                why: format!(
                    "{label}: not reviewed yet, and fresh mistakes are easiest to learn from"
                ),
                est_min,
                goal: 1,
                target: id,
                score,
            }
        }
    }
}

fn theme_why(t: &ThemeEvidence, total: u32) -> String {
    let mut parts = Vec::new();
    if t.mistakes > 0 && total > 0 {
        parts.push(format!(
            "{}% of your game mistakes",
            percent(f64::from(t.mistakes) / f64::from(total))
        ));
    }
    if t.attempts > 0 {
        parts.push(format!(
            "you solve {} of {}",
            t.attempts - t.failures.min(t.attempts),
            t.attempts
        ));
    }
    if parts.is_empty() {
        format!("{}: your weakest puzzle theme", t.name)
    } else {
        format!("{}: {}", t.name, parts.join("; "))
    }
}

fn plural(n: u32) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// What the user actually did today, counted from the event tables.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Activity {
    /// Finished line runs today that were reviews or drills (not first lessons).
    pub line_reviews: u32,
    pub puzzles: u32,
    pub puzzles_solved: u32,
    pub endgames_passed: u32,
    /// The plan's game now has an analysis, or any game was analysed today.
    pub game_reviewed: bool,
}

/// (done count, goal, finished?) for a step.
pub fn step_progress(step_key: &str, goal: u32, a: &Activity) -> (u32, u32, bool) {
    let done = match step_key {
        STEP_REVIEWS => a.line_reviews,
        STEP_PUZZLES => a.puzzles,
        STEP_ENDGAME => a.endgames_passed,
        STEP_GAME => u32::from(a.game_reviewed),
        _ => 0,
    };
    (done.min(goal), goal, done >= goal)
}

/// One-line recap shown once every step is finished.
pub fn plan_summary(a: &Activity, minutes_today: f64) -> String {
    let mut parts = Vec::new();
    if a.line_reviews > 0 {
        parts.push(format!(
            "{} line review{}",
            a.line_reviews,
            plural(a.line_reviews)
        ));
    }
    if a.puzzles > 0 {
        parts.push(format!(
            "{} of {} puzzles solved",
            a.puzzles_solved, a.puzzles
        ));
    }
    if a.endgames_passed > 0 {
        parts.push(format!(
            "{} endgame drill{} passed",
            a.endgames_passed,
            plural(a.endgames_passed)
        ));
    }
    if a.game_reviewed {
        parts.push("a game reviewed".to_string());
    }
    let mins = minutes_today.round().max(1.0) as u32;
    format!("Plan complete in about {mins} min: {}.", parts.join(", "))
}

/// Endgame drill for the plan: one never passed (catalog order), else the one passed
/// longest ago. `drills` = (id, title) in catalog order; `last_passed` maps id -> timestamp.
pub fn pick_endgame_drill(
    drills: &[(String, String)],
    last_passed: &std::collections::HashMap<String, String>,
) -> Option<(String, String)> {
    drills
        .iter()
        .min_by(|a, b| {
            let ka = last_passed.get(&a.0).map_or("", String::as_str);
            let kb = last_passed.get(&b.0).map_or("", String::as_str);
            ka.cmp(kb)
        })
        .cloned()
}

/// Maps a game-analysis tactical tag (`hanging_piece`) to a puzzle theme key.
pub fn motif_to_theme_key(motif: &str) -> Option<String> {
    let m = motif.trim();
    match m {
        "" | "unclear" | "missed_forcing_move" => return None,
        "back_rank_weakness" => return Some("backRankMate".to_string()),
        _ => {}
    }
    let mut key = String::new();
    let mut upper = false;
    for ch in m.chars() {
        if ch == '_' {
            upper = true;
        } else if upper {
            key.extend(ch.to_uppercase());
            upper = false;
        } else {
            key.push(ch);
        }
    }
    THEMES
        .iter()
        .any(|(k, _, g)| *g != "Endgames" && k.eq_ignore_ascii_case(&key))
        .then_some(key)
}

/// Weakest puzzle theme that actually has stored puzzles. `attempts` = (comma-joined
/// themes of the puzzle, solved?) for every past attempt; `stored` = (theme key, count)
/// of stored puzzles. A theme needs 2+ attempts with a failure; the highest failure
/// rate wins (ties: more attempts, then key). Without such history the game-analysis
/// `motif_hint` is used if puzzles for it exist. Returns (key, display name).
pub fn weakest_theme(
    attempts: &[(String, bool)],
    stored: &[(String, u32)],
    motif_hint: Option<&str>,
) -> Option<(String, String)> {
    let usable = |key: &str| {
        stored
            .iter()
            .any(|(k, n)| *n > 0 && k.eq_ignore_ascii_case(key))
    };
    let is_tactic = |key: &str| {
        THEMES
            .iter()
            .any(|(k, _, g)| k.eq_ignore_ascii_case(key) && matches!(*g, "Tactics" | "Checkmates"))
    };
    let mut tally: std::collections::BTreeMap<String, (u32, u32)> = Default::default();
    for (csv, solved) in attempts {
        for key in csv.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            if is_tactic(key) && usable(key) {
                let e = tally.entry(key.to_string()).or_default();
                e.0 += 1;
                e.1 += u32::from(!*solved);
            }
        }
    }
    let best = tally
        .iter()
        .filter(|(_, (n, f))| *n >= 2 && *f >= 1)
        .max_by(|(ka, (na, fa)), (kb, (nb, fb))| {
            (f64::from(*fa) / f64::from(*na))
                .total_cmp(&(f64::from(*fb) / f64::from(*nb)))
                .then(na.cmp(nb))
                .then(kb.cmp(ka))
        })
        .map(|(k, _)| k.clone());
    let key = best.or_else(|| {
        motif_hint
            .and_then(motif_to_theme_key)
            .filter(|k| usable(k))
    })?;
    let name = theme_name(&key);
    Some((key, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(minutes: u32, due: u32) -> PlanInputs {
        PlanInputs {
            minutes,
            due_lines: due,
            theme: Some(ThemeEvidence {
                key: "fork".into(),
                name: "Fork".into(),
                attempts: 10,
                failures: 6,
                mistakes: 4,
                mistake_loss_cp: Some(300.0),
            }),
            mistakes: Mistakes {
                total: 20,
                avg_loss_cp: Some(250.0),
                opening_loss_cp: Some(150.0),
                late_count: 4,
                late_loss_cp: Some(200.0),
            },
            endgame: Some(("cm_kq_vs_k".into(), "K+Q vs K".into())),
            review_game: Some(("g1".into(), "You vs Bot (2026-12-07)".into())),
            ..Default::default()
        }
    }

    fn total(steps: &[PlanStep]) -> u32 {
        steps.iter().map(|s| s.est_min).sum()
    }

    fn step<'a>(p: &'a [PlanStep], key: &str) -> &'a PlanStep {
        p.iter().find(|s| s.key == key).unwrap()
    }

    #[test]
    fn retrievability_follows_the_fsrs_formula() {
        assert_eq!(retrievability(0.0, 10.0), 1.0);
        assert!((retrievability(90.0, 10.0) - 0.5).abs() < 1e-12); // t = 9 S
        assert!((retrievability(9.0, 1.0) - 0.5).abs() < 1e-12);
        assert!((retrievability(10.0, 10.0) - 1.0 / (1.0 + 1.0 / 9.0)).abs() < 1e-12);
        assert_eq!(retrievability(-3.0, 10.0), 1.0); // clock skew never goes above 1
        assert_eq!(retrievability(5.0, 0.0), 0.0);
        let f = mean_forgetting(&[(10.0, 90.0), (10.0, 0.0)]).unwrap();
        assert!((f - 0.25).abs() < 1e-12);
        assert_eq!(mean_forgetting(&[]), None);
    }

    #[test]
    fn score_is_frequency_loss_forgetting_per_minute() {
        let f = Factors {
            frequency: 0.5,
            loss_pawns: 2.0,
            forgetting: 0.4,
            minutes_per_item: 2.0,
        };
        assert!((f.score() - 0.2).abs() < 1e-12);
    }

    #[test]
    fn steps_are_ordered_by_score() {
        // Puzzle theme dominates: frequent, costly, often failed.
        let mut inp = full(20, 2);
        inp.theme = Some(ThemeEvidence {
            key: "fork".into(),
            name: "Fork".into(),
            attempts: 10,
            failures: 9,
            mistakes: 18,
            mistake_loss_cp: Some(600.0),
        });
        let p = build_plan(&inp);
        assert_eq!(p[0].key, STEP_PUZZLES);
        assert!(p.windows(2).all(|w| w[0].score >= w[1].score));
        // Many forgotten due lines outrank everything else.
        let mut inp = full(20, 40);
        inp.review_forgetting = Some(0.9);
        inp.mistakes.opening_loss_cp = Some(500.0);
        inp.theme.as_mut().unwrap().mistakes = 1;
        inp.theme.as_mut().unwrap().failures = 1;
        let p = build_plan(&inp);
        assert_eq!(p[0].key, STEP_REVIEWS);
        assert!(p.windows(2).all(|w| w[0].score >= w[1].score));
    }

    #[test]
    fn time_budget_is_filled_but_not_exceeded() {
        for minutes in PLAN_MINUTES_CHOICES {
            for due in [0, 1, 5, 30] {
                let p = build_plan(&full(minutes, due));
                assert!(total(&p) <= minutes, "{minutes}/{due}: {}", total(&p));
                assert!(total(&p) + 1 >= minutes, "{minutes}/{due}: {}", total(&p));
            }
        }
        assert_eq!(total(&build_plan(&full(20, 30))), 20);
        // Unknown lengths fall back to 20.
        assert_eq!(total(&build_plan(&full(33, 30))), 20);
    }

    #[test]
    fn slow_puzzles_still_fit_the_budget() {
        for minutes in [10, 20, 40] {
            for due in [0, 30] {
                let mut inp = full(minutes, due);
                inp.avg_puzzle_secs = Some(300.0);
                let p = build_plan(&inp);
                assert!(total(&p) <= minutes, "{minutes}/{due}: {p:?}");
                assert!(p.iter().any(|s| s.key == STEP_PUZZLES));
            }
        }
    }

    #[test]
    fn short_plans_drop_the_game_and_long_ones_do_more() {
        let short = build_plan(&full(10, 30));
        assert!(short.iter().all(|s| s.key != STEP_GAME));
        let mid = build_plan(&full(20, 30));
        assert!(mid.iter().any(|s| s.key == STEP_GAME));
        let long = build_plan(&full(40, 30));
        assert!(step(&long, STEP_REVIEWS).goal > step(&mid, STEP_REVIEWS).goal);
        assert!(step(&long, STEP_PUZZLES).goal >= step(&mid, STEP_PUZZLES).goal);
    }

    #[test]
    fn no_activity_exceeds_the_variety_cap() {
        for minutes in PLAN_MINUTES_CHOICES {
            let p = build_plan(&full(minutes, 60));
            assert!(p.len() >= 3);
            let cap = (f64::from(minutes) * MAX_ACTIVITY_SHARE).floor() as u32;
            assert!(p.iter().all(|s| s.est_min <= cap), "{minutes}: {p:?}");
        }
        // Even when puzzles score far higher, reviews and the drill still get time.
        let mut inp = full(20, 30);
        inp.theme.as_mut().unwrap().mistakes = 20;
        inp.theme.as_mut().unwrap().failures = 10;
        let p = build_plan(&inp);
        assert_eq!(p[0].key, STEP_PUZZLES);
        assert!(step(&p, STEP_PUZZLES).est_min <= 12);
        assert!(p.len() >= 3);
    }

    #[test]
    fn cap_is_lifted_only_when_nothing_else_can_use_the_time() {
        // One due line and no endgame or game: puzzles must absorb the time.
        let inp = PlanInputs {
            minutes: 20,
            due_lines: 1,
            ..Default::default()
        };
        let p = build_plan(&inp);
        assert_eq!(total(&p), 20);
        assert_eq!(step(&p, STEP_REVIEWS).goal, 1);
    }

    #[test]
    fn measured_times_replace_the_fixed_estimates() {
        let base = full(20, 30);
        let fallback = build_plan(&base);
        let mut fast = base.clone();
        fast.avg_puzzle_secs = Some(15.0); // 0.25 min a puzzle
        fast.avg_drill_secs = Some(5.0); // 0.5 min a line
        let fast = build_plan(&fast);
        assert!(step(&fast, STEP_PUZZLES).goal > step(&fallback, STEP_PUZZLES).goal);
        assert!(step(&fast, STEP_REVIEWS).goal > step(&fallback, STEP_REVIEWS).goal);
        let mut slow = base;
        slow.avg_puzzle_secs = Some(180.0);
        let slow = build_plan(&slow);
        assert!(step(&slow, STEP_PUZZLES).goal < step(&fallback, STEP_PUZZLES).goal);
        assert!(total(&slow) <= 20);
        // Helpers: fallback with no data, clamped when absurd.
        assert_eq!(line_minutes(None), FALLBACK_LINE_MIN);
        assert_eq!(puzzle_minutes(None), FALLBACK_PUZZLE_MIN);
        assert_eq!(line_minutes(Some(15.0)), 1.5);
        assert_eq!(puzzle_minutes(Some(0.0)), 0.25);
        assert_eq!(puzzle_minutes(Some(99_999.0)), 5.0);
    }

    #[test]
    fn fallback_plan_without_any_data_is_sensible() {
        let p = build_plan(&PlanInputs {
            minutes: 20,
            due_lines: 5,
            endgame: Some(("e".into(), "Drill".into())),
            review_game: Some(("g".into(), "A vs B".into())),
            ..Default::default()
        });
        assert_eq!(p.len(), 4);
        assert_eq!(total(&p), 20);
        assert!(p.iter().all(|s| s.score.is_finite() && s.score > 0.0));
    }

    #[test]
    fn why_lines_explain_the_numbers() {
        let p = build_plan(&full(20, 30));
        // 4 of 20 mistakes = 20%; 6 of 10 failed = solves 4 of 10.
        assert_eq!(
            step(&p, STEP_PUZZLES).why,
            "Fork: 20% of your game mistakes; you solve 4 of 10"
        );
        assert!(step(&p, STEP_PUZZLES).title.starts_with("Solve "));
        assert_eq!(step(&p, STEP_PUZZLES).target, "fork");
        assert!(step(&p, STEP_REVIEWS).why.starts_with("30 due lines"));
        assert!(step(&p, STEP_REVIEWS).why.ends_with("the rest can wait"));
        assert_eq!(
            step(&p, STEP_ENDGAME).why,
            "20% of your game mistakes come after move 30; you haven't mastered this drill yet"
        );
        assert!(step(&p, STEP_GAME).why.contains("You vs Bot (2026-12-07)"));
        // With FSRS data the recall figure appears.
        let mut inp = full(20, 3);
        inp.review_forgetting = Some(0.38);
        let p = build_plan(&inp);
        assert!(step(&p, STEP_REVIEWS)
            .why
            .starts_with("3 due lines, recall about 62%"));
        // No history at all.
        let bare = build_plan(&PlanInputs {
            minutes: 20,
            ..Default::default()
        });
        assert_eq!(bare[0].why, "Scheduled by your puzzle history");
        let mut inp = full(20, 0);
        inp.endgame_mastery = Mastery::PassedWithHelp;
        inp.mistakes.late_count = 0;
        let p = build_plan(&inp);
        assert_eq!(
            step(&p, STEP_ENDGAME).why,
            "You passed with help, try it unaided"
        );
    }

    #[test]
    fn missing_data_collapses_steps() {
        let none_due = build_plan(&full(20, 0));
        assert!(none_due.iter().all(|s| s.key != STEP_REVIEWS));
        let bare = build_plan(&PlanInputs {
            minutes: 20,
            ..Default::default()
        });
        assert_eq!(bare.len(), 1);
        assert_eq!(bare[0].key, STEP_PUZZLES);
        assert_eq!(bare[0].target, "");
        assert_eq!(bare[0].title, "Solve 20 puzzles");
        // One due line: singular wording and the whole due set fits.
        let one = build_plan(&full(20, 1));
        let r = step(&one, STEP_REVIEWS);
        assert_eq!(r.title, "Review 1 due line");
        assert_eq!(r.est_min, 2);
        assert_eq!(r.why, "1 due line");
    }

    #[test]
    fn mistakes_are_summarised() {
        let rows = vec![
            MistakeRow {
                ply: 10,
                motif: "pin".into(),
                loss_cp: 100.0,
            },
            MistakeRow {
                ply: 30,
                motif: "".into(),
                loss_cp: 300.0,
            },
            MistakeRow {
                ply: 80,
                motif: "fork".into(),
                loss_cp: 500.0,
            },
        ];
        let m = summarize_mistakes(&rows);
        assert_eq!(m.total, 3);
        assert_eq!(m.avg_loss_cp, Some(300.0));
        assert_eq!(m.opening_loss_cp, Some(200.0));
        assert_eq!((m.late_count, m.late_loss_cp), (1, Some(500.0)));
        assert_eq!(summarize_mistakes(&[]), Mistakes::default());
    }

    #[test]
    fn best_theme_combines_game_mistakes_and_failures() {
        let stored = vec![
            ("fork".to_string(), 4),
            ("pin".to_string(), 2),
            ("hangingPiece".to_string(), 3),
        ];
        let attempts = vec![
            ("fork".to_string(), false),
            ("fork".to_string(), false),
            ("pin".to_string(), true),
            ("pin".to_string(), false),
            ("skewer".to_string(), false), // no stored puzzles
            ("skewer".to_string(), false),
        ];
        let mistakes = vec![
            MistakeRow {
                ply: 20,
                motif: "hanging_piece".into(),
                loss_cp: 400.0,
            },
            MistakeRow {
                ply: 22,
                motif: "hanging_piece".into(),
                loss_cp: 400.0,
            },
            MistakeRow {
                ply: 24,
                motif: "hanging_piece".into(),
                loss_cp: 400.0,
            },
            MistakeRow {
                ply: 26,
                motif: "unclear".into(),
                loss_cp: 100.0,
            },
        ];
        let ev = theme_evidence(&attempts, &stored, &mistakes);
        let keys: Vec<&str> = ev.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["fork", "hangingPiece", "pin"]);
        let hp = ev.iter().find(|e| e.key == "hangingPiece").unwrap();
        assert_eq!((hp.mistakes, hp.mistake_loss_cp), (3, Some(400.0)));
        // Hanging pieces: 3 of 4 mistakes, 4 pawns each; fork only fails at the board.
        let best = best_theme(ev, 4).unwrap();
        assert_eq!(best.key, "hangingPiece");
        assert_eq!(best.name, "Hanging piece");
        // No evidence, no theme; one lone failure is not enough.
        assert!(theme_evidence(&[], &stored, &[]).is_empty());
        assert!(theme_evidence(&[("fork".to_string(), false)], &stored, &[]).is_empty());
        assert_eq!(best_theme(vec![], 0), None);
    }

    #[test]
    fn progress_and_completion() {
        let a = Activity {
            line_reviews: 4,
            puzzles: 2,
            puzzles_solved: 1,
            endgames_passed: 1,
            game_reviewed: false,
        };
        assert_eq!(step_progress(STEP_REVIEWS, 3, &a), (3, 3, true));
        assert_eq!(step_progress(STEP_PUZZLES, 5, &a), (2, 5, false));
        assert_eq!(step_progress(STEP_ENDGAME, 1, &a), (1, 1, true));
        assert_eq!(step_progress(STEP_GAME, 1, &a), (0, 1, false));
        assert_eq!(step_progress("nope", 1, &a), (0, 1, false));
    }

    #[test]
    fn summary_lists_what_was_done() {
        let a = Activity {
            line_reviews: 3,
            puzzles: 5,
            puzzles_solved: 4,
            endgames_passed: 1,
            game_reviewed: true,
        };
        assert_eq!(
            plan_summary(&a, 19.6),
            "Plan complete in about 20 min: 3 line reviews, 4 of 5 puzzles solved, 1 endgame \
             drill passed, a game reviewed."
        );
    }

    #[test]
    fn endgame_pick_prefers_unpassed_then_oldest() {
        let drills: Vec<(String, String)> = ["a", "b", "c"]
            .iter()
            .map(|i| (i.to_string(), format!("Drill {i}")))
            .collect();
        let mut last = std::collections::HashMap::new();
        assert_eq!(pick_endgame_drill(&drills, &last).unwrap().0, "a");
        last.insert("a".to_string(), "2026-12-01T10:00:00Z".to_string());
        assert_eq!(pick_endgame_drill(&drills, &last).unwrap().0, "b");
        last.insert("b".to_string(), "2026-11-01T10:00:00Z".to_string());
        last.insert("c".to_string(), "2026-12-05T10:00:00Z".to_string());
        assert_eq!(pick_endgame_drill(&drills, &last).unwrap().0, "b");
        assert!(pick_endgame_drill(&[], &last).is_none());
    }

    #[test]
    fn motif_mapping() {
        assert_eq!(
            motif_to_theme_key("hanging_piece").as_deref(),
            Some("hangingPiece")
        );
        assert_eq!(motif_to_theme_key("pin").as_deref(), Some("pin"));
        assert_eq!(
            motif_to_theme_key("back_rank_weakness").as_deref(),
            Some("backRankMate")
        );
        assert_eq!(motif_to_theme_key("unclear"), None);
        assert_eq!(motif_to_theme_key("missed_forcing_move"), None);
        assert_eq!(motif_to_theme_key("made_up_thing"), None);
    }

    #[test]
    fn weakest_theme_from_failures_then_motif() {
        let stored = vec![
            ("fork".to_string(), 4),
            ("pin".to_string(), 2),
            ("mateIn1".to_string(), 3),
            ("hangingPiece".to_string(), 1),
        ];
        let attempts = vec![
            ("fork,middlegame".to_string(), true),
            ("fork".to_string(), false),
            ("pin,short".to_string(), false),
            ("pin".to_string(), false),
            ("pin".to_string(), true),
            ("middlegame,short".to_string(), false), // not a tactic theme
            ("skewer".to_string(), false),           // no stored puzzles
            ("skewer".to_string(), false),
        ];
        // pin fails 2/3, fork 1/2.
        assert_eq!(
            weakest_theme(&attempts, &stored, Some("hanging_piece")),
            Some(("pin".to_string(), "Pin".to_string()))
        );
        // No usable history: fall back to the game-analysis motif when puzzles exist.
        assert_eq!(
            weakest_theme(&[], &stored, Some("hanging_piece")),
            Some(("hangingPiece".to_string(), "Hanging piece".to_string()))
        );
        assert_eq!(weakest_theme(&[], &stored, Some("skewer")), None);
        assert_eq!(weakest_theme(&[], &stored, None), None);
        // A theme with a single attempt is not enough evidence.
        let one = vec![("fork".to_string(), false)];
        assert_eq!(weakest_theme(&one, &stored, None), None);
    }
}
