//! Daily training plan: a short session built from the user's own data. This module is
//! pure (inputs in, steps out); the controller gathers the inputs and records which
//! steps were finished from the day's real activity.
//!
//! Steps, in order: due repertoire line reviews, puzzles on the weakest theme, one
//! endgame drill, and one recent unreviewed game. Time estimates: 1.5 min per line
//! review, 1 min per puzzle, 4 min for the drill, 6 min for the game.

use crate::puzzle_themes::{theme_name, THEMES};

pub const PLAN_MINUTES_CHOICES: [u32; 3] = [10, 20, 40];
pub const DEFAULT_PLAN_MINUTES: u32 = 20;
pub const SETTING_PLAN_MINUTES: &str = "plan_minutes";

pub const STEP_REVIEWS: &str = "reviews";
pub const STEP_PUZZLES: &str = "puzzles";
pub const STEP_ENDGAME: &str = "endgame";
pub const STEP_GAME: &str = "game";

const REVIEW_MIN_PER_LINE: f64 = 1.5;
const ENDGAME_MIN: u32 = 4;
const GAME_MIN: u32 = 6;
/// Smallest plan length that still includes a game review.
const GAME_MIN_PLAN: u32 = 20;
/// Share of the flexible time reviews may take.
const REVIEW_SHARE: f64 = 0.55;
const MIN_PUZZLES: u32 = 3;

/// Snap a stored/typed value to one of the allowed plan lengths.
pub fn normalize_minutes(m: u32) -> u32 {
    if PLAN_MINUTES_CHOICES.contains(&m) {
        m
    } else {
        DEFAULT_PLAN_MINUTES
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanInputs {
    pub minutes: u32,
    /// Lines with a repertoire review due now.
    pub due_lines: u32,
    /// (theme key, display name) of the weakest stored puzzle theme, if any.
    pub weak_theme: Option<(String, String)>,
    /// (drill id, title).
    pub endgame: Option<(String, String)>,
    /// (game id, label) of a recent game that was never analysed.
    pub review_game: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanStep {
    pub key: &'static str,
    pub title: String,
    pub detail: String,
    pub est_min: u32,
    /// Items to finish (line reviews, puzzles, drills, games).
    pub goal: u32,
    /// Theme key / drill id / game id the Start button presets; empty for none.
    pub target: String,
}

pub fn build_plan(inp: &PlanInputs) -> Vec<PlanStep> {
    let minutes = normalize_minutes(inp.minutes);
    let endgame_min = if inp.endgame.is_some() {
        ENDGAME_MIN
    } else {
        0
    };
    let game_min = if inp.review_game.is_some() && minutes >= GAME_MIN_PLAN {
        GAME_MIN
    } else {
        0
    };
    let flexible = minutes
        .saturating_sub(endgame_min + game_min)
        .max(MIN_PUZZLES);

    let mut steps = Vec::new();
    let mut review_min = 0;
    if inp.due_lines > 0 {
        let cap = (f64::from(flexible) * REVIEW_SHARE / REVIEW_MIN_PER_LINE).floor() as u32;
        let lines = inp.due_lines.min(cap.max(1));
        review_min = (f64::from(lines) * REVIEW_MIN_PER_LINE).ceil() as u32;
        steps.push(PlanStep {
            key: STEP_REVIEWS,
            title: format!("Review {lines} due line{}", plural(lines)),
            detail: if inp.due_lines > lines {
                format!("{} are due; the rest can wait", inp.due_lines)
            } else {
                "Repertoire lines due for review".to_string()
            },
            est_min: review_min,
            goal: lines,
            target: String::new(),
        });
    }
    let puzzles = flexible.saturating_sub(review_min).max(MIN_PUZZLES);
    let (theme_key, theme_label) = inp.weak_theme.clone().unzip();
    steps.push(PlanStep {
        key: STEP_PUZZLES,
        title: match &theme_label {
            Some(t) => format!("Solve {puzzles} {t} puzzles"),
            None => format!("Solve {puzzles} puzzles"),
        },
        detail: if theme_label.is_some() {
            "Your weakest puzzle theme".to_string()
        } else {
            "Scheduled by your puzzle history".to_string()
        },
        est_min: puzzles,
        goal: puzzles,
        target: theme_key.unwrap_or_default(),
    });
    if let Some((id, title)) = &inp.endgame {
        steps.push(PlanStep {
            key: STEP_ENDGAME,
            title: format!("Endgame drill: {title}"),
            detail: "Pass one drill".to_string(),
            est_min: ENDGAME_MIN,
            goal: 1,
            target: id.clone(),
        });
    }
    if game_min > 0 {
        if let Some((id, label)) = &inp.review_game {
            steps.push(PlanStep {
                key: STEP_GAME,
                title: "Review a recent game".to_string(),
                detail: label.clone(),
                est_min: GAME_MIN,
                goal: 1,
                target: id.clone(),
            });
        }
    }
    steps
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
            weak_theme: Some(("fork".into(), "Fork".into())),
            endgame: Some(("cm_kq_vs_k".into(), "K+Q vs K".into())),
            review_game: Some(("g1".into(), "You vs Bot (2026-12-07)".into())),
        }
    }

    fn total(steps: &[PlanStep]) -> u32 {
        steps.iter().map(|s| s.est_min).sum()
    }

    #[test]
    fn twenty_minute_plan_has_all_four_steps() {
        let p = build_plan(&full(20, 30));
        let keys: Vec<&str> = p.iter().map(|s| s.key).collect();
        assert_eq!(keys, [STEP_REVIEWS, STEP_PUZZLES, STEP_ENDGAME, STEP_GAME]);
        assert_eq!(p[0].goal, 3); // floor(10 * 0.55 / 1.5)
        assert_eq!(p[0].est_min, 5);
        assert_eq!(p[1].goal, 5);
        assert_eq!(p[1].target, "fork");
        assert_eq!(p[1].title, "Solve 5 Fork puzzles");
        assert_eq!(p[2].target, "cm_kq_vs_k");
        assert_eq!(p[3].target, "g1");
        assert_eq!(total(&p), 20);
        assert!(p[0].detail.contains("30 are due"));
    }

    #[test]
    fn plan_length_scales_and_drops_the_game_when_short() {
        let short = build_plan(&full(10, 30));
        assert!(short.iter().all(|s| s.key != STEP_GAME));
        assert_eq!(total(&short), 10);
        let long = build_plan(&full(40, 30));
        assert_eq!(total(&long), 40);
        assert!(long[0].goal > 3 && long[1].goal > 5);
        // Unknown lengths fall back to 20.
        assert_eq!(total(&build_plan(&full(33, 30))), 20);
    }

    #[test]
    fn missing_data_collapses_steps() {
        let none_due = build_plan(&full(20, 0));
        assert!(none_due.iter().all(|s| s.key != STEP_REVIEWS));
        assert_eq!(none_due[0].goal, 10); // puzzles absorb the review time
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
        assert_eq!(one[0].title, "Review 1 due line");
        assert_eq!(one[0].est_min, 2);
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
