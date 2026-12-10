//! FSRS scheduling adapter: date-string persistence <-> rs-fsrs cards.
//! Long-term scheduler only (`enable_short_term: false`): every interval is
//! at least one day, matching the app's calendar-date scheduling. Fuzz is
//! disabled so schedules (and tests) are deterministic.

use chrono::{DateTime, NaiveDate, Utc};
use rs_fsrs::{Card, Parameters, State, FSRS};

pub use rs_fsrs::Rating;

/// Default: correct but slower than this many seconds grades Hard instead of Good.
pub const HESITATION_SECS: u64 = 15;

/// Settings keys for the user-configurable hesitation thresholds.
pub const DRILL_HESITATION_KEY: &str = "drill_hesitation_secs";
pub const PUZZLE_HESITATION_KEY: &str = "puzzle_hesitation_secs";
/// Allowed range of a configured threshold, in seconds.
pub const HESITATION_RANGE: std::ops::RangeInclusive<u64> = 5..=120;

/// Threshold from a raw setting value: clamped to [`HESITATION_RANGE`]; a missing or
/// unparsable value gives `default`.
pub fn parse_hesitation_secs(raw: Option<&str>, default: u64) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(default, |n| {
            n.clamp(*HESITATION_RANGE.start(), *HESITATION_RANGE.end())
        })
}

/// `current` seconds moved by `delta` and kept inside [`HESITATION_RANGE`] (settings steppers).
pub fn step_hesitation_secs(current: i32, delta: i32) -> i32 {
    current.saturating_add(delta).clamp(
        *HESITATION_RANGE.start() as i32,
        *HESITATION_RANGE.end() as i32,
    )
}

/// Step `current` by `delta` and save it with `save` (given the new value as text).
/// Returns the value to show: the new one only if the save succeeded, otherwise the
/// save error, so the screen never shows a value that was not stored.
pub fn save_stepped_hesitation(
    current: i32,
    delta: i32,
    save: impl FnOnce(&str) -> Result<(), String>,
) -> Result<i32, String> {
    let next = step_hesitation_secs(current, delta);
    save(&next.to_string())?;
    Ok(next)
}

/// The user's repertoire-drill "Hard" cut-off in seconds (default [`HESITATION_SECS`]).
pub fn drill_hesitation_secs(db: &db_manager::SqliteStore) -> u64 {
    let raw = db.get_setting(DRILL_HESITATION_KEY).ok().flatten();
    parse_hesitation_secs(raw.as_deref(), HESITATION_SECS)
}

/// The user's puzzle "Hard" cut-off in seconds (default [`PUZZLE_HESITATION_SECS`]).
pub fn puzzle_hesitation_secs(db: &db_manager::SqliteStore) -> u64 {
    let raw = db.get_setting(PUZZLE_HESITATION_KEY).ok().flatten();
    parse_hesitation_secs(raw.as_deref(), PUZZLE_HESITATION_SECS)
}

/// Automatic FSRS rating from observed drill behavior — no self-report. A correct
/// answer slower than `hesitation_secs` is Hard.
pub fn drill_rating(correct: bool, elapsed_secs: u64, hesitation_secs: u64) -> Rating {
    if !correct {
        Rating::Again
    } else if elapsed_secs > hesitation_secs {
        Rating::Hard
    } else {
        Rating::Good
    }
}

/// The persisted outcome of one FSRS review.
pub struct EdgeSchedule {
    pub stability: f64,
    pub difficulty: f64,
    pub last_review: String,
    pub reps: u32,
    pub due_date: String,
}

fn scheduler() -> FSRS {
    FSRS::new(Parameters {
        enable_short_term: false,
        enable_fuzz: false,
        ..Parameters::default()
    })
}

fn days_to_datetime(days: u64) -> DateTime<Utc> {
    let secs = (days.min(100_000_000) as i64).saturating_mul(86_400);
    DateTime::<Utc>::from_timestamp(secs, 0).unwrap_or_else(Utc::now)
}

fn date_str_to_datetime(date: &str, fallback_days: u64) -> DateTime<Utc> {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| dt.and_utc())
        .unwrap_or_else(|| days_to_datetime(fallback_days))
}

fn datetime_to_date_str(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%d").to_string()
}

/// Apply one FSRS review to an edge's persisted state. `srs_reps` keeps the
/// app-level semantics every status reader depends on: Again resets to 0,
/// any success increments.
pub fn next_schedule(
    edge: &db_manager::RepertoireMoveRecord,
    rating: Rating,
    today_days: u64,
) -> EdgeSchedule {
    let now = days_to_datetime(today_days);
    let card = match (edge.fsrs_stability, edge.fsrs_difficulty) {
        (Some(stability), Some(difficulty)) => {
            let last_review = date_str_to_datetime(
                edge.fsrs_last_review.as_deref().unwrap_or(""),
                today_days.saturating_sub(1),
            );
            let due = date_str_to_datetime(&edge.srs_due_date, today_days);
            Card {
                due,
                stability,
                difficulty,
                elapsed_days: (now - last_review).num_days().max(0),
                scheduled_days: (due - last_review).num_days().max(0),
                reps: edge.srs_reps as i32,
                lapses: 0,
                state: State::Review,
                last_review,
            }
        }
        _ => Card::new(),
    };
    let next = scheduler().repeat(card, now)[&rating].card.clone();
    EdgeSchedule {
        stability: next.stability,
        difficulty: next.difficulty,
        last_review: datetime_to_date_str(now),
        reps: if rating == Rating::Again {
            0
        } else {
            edge.srs_reps + 1
        },
        due_date: datetime_to_date_str(next.due),
    }
}

/// Default: puzzle solved but slower than this many seconds grades Hard instead of Good.
pub const PUZZLE_HESITATION_SECS: u64 = 30;

/// Automatic FSRS rating for a puzzle attempt: unsolved -> Again, solved but
/// slower than `hesitation_secs` -> Hard, otherwise Good. An unknown
/// elapsed time is never penalised.
pub fn puzzle_rating(solved: bool, elapsed_secs: Option<u64>, hesitation_secs: u64) -> Rating {
    if !solved {
        Rating::Again
    } else if elapsed_secs.is_some_and(|s| s > hesitation_secs) {
        Rating::Hard
    } else {
        Rating::Good
    }
}

/// FSRS card state derived from a review history (dates are `YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq)]
pub struct CardState {
    pub stability: f64,
    pub difficulty: f64,
    pub reps: u32,
    pub lapses: u32,
    pub last_review: String,
    pub due_date: String,
}

/// Replay chronological `(date, rating)` reviews into an FSRS card. The date is
/// the first 10 chars of `created_at` (`YYYY-MM-DD`, RFC3339 or SQL timestamp);
/// entries with an unparseable date are skipped, and a date earlier than the
/// previous review is clamped to it so replay is always well-defined.
/// Returns `None` when there are no usable reviews.
pub fn replay_reviews(reviews: &[(String, Rating)]) -> Option<CardState> {
    let fsrs = scheduler();
    let mut card = Card::new();
    let mut prev: Option<DateTime<Utc>> = None;
    for (stamp, rating) in reviews {
        let Some(date) = stamp.get(..10) else {
            continue;
        };
        let Some(mut now) = NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .ok()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map(|dt| dt.and_utc())
        else {
            continue;
        };
        if let Some(p) = prev {
            now = now.max(p);
        }
        card = fsrs.repeat(card, now)[rating].card.clone();
        prev = Some(now);
    }
    let last = prev?;
    Some(CardState {
        stability: card.stability,
        difficulty: card.difficulty,
        reps: card.reps.max(0) as u32,
        lapses: card.lapses.max(0) as u32,
        last_review: datetime_to_date_str(last),
        due_date: datetime_to_date_str(card.due),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_edge() -> db_manager::RepertoireMoveRecord {
        db_manager::RepertoireMoveRecord {
            id: 1,
            parent_id: 1,
            child_id: 2,
            uci: "e2e4".to_string(),
            san: "e4".to_string(),
            is_my_move: true,
            source: "manual".to_string(),
            comment: None,
            srs_interval: 1.0,
            srs_ease: 2.5,
            srs_reps: 0,
            srs_due_date: String::new(),
            fsrs_stability: None,
            fsrs_difficulty: None,
            fsrs_last_review: None,
            parent_fen: "start w - - 0 1".to_string(),
        }
    }

    fn edge_with(
        stability: Option<f64>,
        difficulty: Option<f64>,
        last_review: Option<&str>,
        due: &str,
        reps: u32,
    ) -> db_manager::RepertoireMoveRecord {
        db_manager::RepertoireMoveRecord {
            fsrs_stability: stability,
            fsrs_difficulty: difficulty,
            fsrs_last_review: last_review.map(str::to_string),
            srs_due_date: due.to_string(),
            srs_reps: reps,
            ..fresh_edge()
        }
    }

    // 2026-07-01 is epoch day 20635 (same anchor as tree.rs tests).
    const TODAY: u64 = 20635;

    #[test]
    fn drill_rating_maps_correctness_and_hesitation() {
        let h = HESITATION_SECS;
        assert_eq!(drill_rating(false, 0, h), Rating::Again);
        assert_eq!(drill_rating(false, 99, h), Rating::Again);
        // Boundary: exactly the threshold is still Good.
        assert_eq!(drill_rating(true, h, h), Rating::Good);
        assert_eq!(drill_rating(true, h + 1, h), Rating::Hard);
        assert_eq!(drill_rating(true, 3, h), Rating::Good);
    }

    #[test]
    fn threshold_parameter_moves_the_boundary() {
        assert_eq!(drill_rating(true, 20, 15), Rating::Hard);
        assert_eq!(drill_rating(true, 20, 30), Rating::Good);
        assert_eq!(drill_rating(true, 10, 10), Rating::Good);
        assert_eq!(drill_rating(true, 11, 10), Rating::Hard);
        assert_eq!(puzzle_rating(true, Some(40), 30), Rating::Hard);
        assert_eq!(puzzle_rating(true, Some(40), 60), Rating::Good);
        assert_eq!(puzzle_rating(true, Some(60), 60), Rating::Good);
        assert_eq!(puzzle_rating(true, Some(61), 60), Rating::Hard);
    }

    #[test]
    fn stepper_stays_in_range() {
        assert_eq!(step_hesitation_secs(15, 5), 20);
        assert_eq!(step_hesitation_secs(5, -5), 5);
        assert_eq!(step_hesitation_secs(120, 5), 120);
    }

    #[test]
    fn a_failed_save_does_not_change_the_shown_value() {
        let mut saved = None;
        let ok = save_stepped_hesitation(15, 5, |v| {
            saved = Some(v.to_string());
            Ok(())
        });
        assert_eq!(ok, Ok(20));
        assert_eq!(saved.as_deref(), Some("20"));
        let failed = save_stepped_hesitation(15, 5, |_| Err("disk full".into()));
        assert_eq!(failed, Err("disk full".to_string()));
    }

    #[test]
    fn hesitation_setting_clamps_and_defaults() {
        assert_eq!(parse_hesitation_secs(None, 15), 15);
        assert_eq!(parse_hesitation_secs(Some("abc"), 30), 30);
        assert_eq!(parse_hesitation_secs(Some("-4"), 30), 30);
        assert_eq!(parse_hesitation_secs(Some(""), 15), 15);
        assert_eq!(parse_hesitation_secs(Some("1"), 15), 5);
        assert_eq!(parse_hesitation_secs(Some("999"), 15), 120);
        assert_eq!(parse_hesitation_secs(Some(" 45 "), 15), 45);
        use db_manager::TrainingStore;
        let mut db = db_manager::SqliteStore::new_in_memory().expect("db");
        db.bootstrap().expect("bootstrap");
        assert_eq!(drill_hesitation_secs(&db), HESITATION_SECS);
        assert_eq!(puzzle_hesitation_secs(&db), PUZZLE_HESITATION_SECS);
        db.set_setting(DRILL_HESITATION_KEY, "8").expect("set");
        db.set_setting(PUZZLE_HESITATION_KEY, "500").expect("set");
        assert_eq!(drill_hesitation_secs(&db), 8);
        assert_eq!(puzzle_hesitation_secs(&db), 120);
    }

    #[test]
    fn again_returns_soon_and_resets_reps() {
        let edge = edge_with(Some(20.0), Some(5.0), Some("2026-06-21"), "2026-07-11", 4);
        let again = next_schedule(&edge, Rating::Again, TODAY);
        let good = next_schedule(&edge, Rating::Good, TODAY);
        assert_eq!(again.reps, 0);
        assert_eq!(again.last_review, "2026-07-01");
        // "Due soon": strictly sooner than a success, within a week, in the future.
        assert!(again.due_date.as_str() > "2026-07-01");
        assert!(
            again.due_date.as_str() <= "2026-07-08",
            "got {}",
            again.due_date
        );
        assert!(again.due_date < good.due_date);
        assert!(again.stability < edge.fsrs_stability.unwrap());
    }

    #[test]
    fn repeated_good_moves_due_dates_out_monotonically() {
        let new_edge = edge_with(None, None, None, "", 0);
        let first = next_schedule(&new_edge, Rating::Good, TODAY);
        assert_eq!(first.reps, 1);
        assert!(first.due_date.as_str() > "2026-07-01");

        let edge2 = edge_with(
            Some(first.stability),
            Some(first.difficulty),
            Some(first.last_review.as_str()),
            &first.due_date,
            first.reps,
        );
        let second = next_schedule(&edge2, Rating::Good, TODAY + 10);
        assert_eq!(second.reps, 2);
        assert!(second.due_date > first.due_date);
        assert!(second.stability > first.stability);
    }

    #[test]
    fn hard_grows_less_than_good_from_identical_state() {
        let edge = edge_with(Some(10.0), Some(5.0), Some("2026-06-21"), "2026-07-01", 2);
        let hard = next_schedule(&edge, Rating::Hard, TODAY);
        let good = next_schedule(&edge, Rating::Good, TODAY);
        assert!(hard.due_date < good.due_date);
        assert!(hard.difficulty > good.difficulty);
        // Hard is a success: reps advance.
        assert_eq!(hard.reps, 3);
    }

    fn ev(d: &str, r: Rating) -> (String, Rating) {
        (d.to_string(), r)
    }

    #[test]
    fn puzzle_rating_thresholds() {
        let h = PUZZLE_HESITATION_SECS;
        assert_eq!(puzzle_rating(false, None, h), Rating::Again);
        assert_eq!(puzzle_rating(false, Some(1), h), Rating::Again);
        assert_eq!(puzzle_rating(true, None, h), Rating::Good);
        assert_eq!(
            puzzle_rating(true, Some(PUZZLE_HESITATION_SECS), PUZZLE_HESITATION_SECS),
            Rating::Good
        );
        assert_eq!(
            puzzle_rating(
                true,
                Some(PUZZLE_HESITATION_SECS + 1),
                PUZZLE_HESITATION_SECS
            ),
            Rating::Hard
        );
    }

    #[test]
    fn replay_empty_is_none() {
        assert!(replay_reviews(&[]).is_none());
        assert!(replay_reviews(&[ev("garbage", Rating::Good)]).is_none());
    }

    #[test]
    fn replay_again_then_good_schedules_forward() {
        let c = replay_reviews(&[
            ev("2026-07-01T10:00:00Z", Rating::Again),
            ev("2026-07-02", Rating::Good),
        ])
        .expect("card");
        assert_eq!(c.reps, 2);
        assert_eq!(c.lapses, 0);
        assert_eq!(c.last_review, "2026-07-02");
        assert!(c.due_date.as_str() > "2026-07-02");
        assert!(c.stability > 0.0);
        // Deterministic.
        let again = replay_reviews(&[
            ev("2026-07-01 10:00:00", Rating::Again),
            ev("2026-07-02", Rating::Good),
        ])
        .expect("card");
        assert_eq!(c, again);
    }

    #[test]
    fn replay_counts_lapses_and_again_shortens_interval() {
        let good = replay_reviews(&[
            ev("2026-07-01", Rating::Good),
            ev("2026-07-04", Rating::Good),
            ev("2026-07-12", Rating::Good),
        ])
        .expect("card");
        let lapsed = replay_reviews(&[
            ev("2026-07-01", Rating::Good),
            ev("2026-07-04", Rating::Good),
            ev("2026-07-12", Rating::Again),
        ])
        .expect("card");
        assert_eq!(good.lapses, 0);
        assert_eq!(lapsed.lapses, 1);
        assert!(lapsed.due_date < good.due_date);
        assert!(lapsed.stability < good.stability);
    }
}
