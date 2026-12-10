//! FSRS puzzle scheduling. Card state is never stored: it is derived by
//! deterministic replay of the `review_events` history (`target_type = "puzzle"`)
//! through [`fsrs::replay_reviews`]. Selection is deterministic (no RANDOM()).
//!
//! Review events written here use `source = "puzzle_trainer"` (same as the GUI's
//! historical puzzle events, so old and new history replay together).

use crate::fsrs::{self, CardState, Rating};
use crate::puzzle_themes::{has_theme, level_target, rated_update};
use crate::service::{
    side_to_move_label, uuid_now, ForgeService, PuzzleAttemptResult, PuzzleSchedulingStats,
    PuzzleView, ScheduledPuzzle,
};
use crate::tree;
use db_manager::{
    PuzzleRecord, ReviewEventRecord, SqliteStore, TrainingEventRecord, TrainingStore,
};
use std::cmp::Ordering;
use std::collections::HashMap;

/// Stability (days) at which a puzzle counts as mature.
pub const MATURE_STABILITY_DAYS: f64 = 21.0;
const USER: &str = "default_user";
const SOURCE: &str = "puzzle_trainer";

/// A puzzle with its replayed FSRS card (`None` = never attempted).
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub record: PuzzleRecord,
    pub card: Option<CardState>,
}

pub(crate) struct SelectParams<'a> {
    pub today: &'a str,
    pub rating: i32,
    pub cap: i32,
    pub exclude: &'a [String],
    pub motif: Option<&'a str>,
    /// Chosen theme key: restricts every stage and is never relaxed.
    pub theme: Option<&'a str>,
}

/// What the user asked for: a level (see [`crate::puzzle_themes::LEVELS`]) and an
/// optional theme key. `max_difficulty` overrides the new-material cap (CLI/MCP).
#[derive(Debug, Clone)]
pub struct PuzzleFilter {
    pub level: String,
    pub theme: Option<String>,
    pub max_difficulty: Option<i32>,
    /// `None` = every puzzle, `Some("own")` = only puzzles made from the user's games,
    /// `Some("lichess")` = everything else (Lichess and bundled starters).
    pub source: Option<String>,
    /// Serve only puzzles on the missed list (not yet solved on the first try).
    pub missed_only: bool,
    /// Serve this puzzle next if it exists (a second chance at one missed earlier).
    pub retry_now: Option<String>,
}

impl Default for PuzzleFilter {
    fn default() -> Self {
        Self {
            level: crate::puzzle_themes::DEFAULT_LEVEL.to_string(),
            theme: None,
            max_difficulty: None,
            source: None,
            missed_only: false,
            retry_now: None,
        }
    }
}

fn rating_from_i32(v: i32) -> Option<Rating> {
    match v {
        1 => Some(Rating::Again),
        2 => Some(Rating::Hard),
        3 => Some(Rating::Good),
        4 => Some(Rating::Easy),
        _ => None,
    }
}

fn rating_label(r: Rating) -> &'static str {
    match r {
        Rating::Again => "again",
        Rating::Hard => "hard",
        Rating::Good => "good",
        Rating::Easy => "easy",
    }
}

/// Does a puzzle theme string match a weakness motif (same aliasing as the DB theme search)?
pub(crate) fn theme_matches(theme: &str, motif: &str) -> bool {
    let motif = motif.trim().to_ascii_lowercase();
    if motif.is_empty() {
        return false;
    }
    let needle = match motif.as_str() {
        "back_rank_weakness" | "back_rank" | "backrank" => "backrank",
        "hanging_piece" | "hanging" | "missed_capture" => "hanging",
        "fork" | "missed_fork" => "fork",
        "pin" | "missed_pin" => "pin",
        "skewer" | "missed_skewer" => "skewer",
        "smothered" | "smothered_mate" => "smothered",
        other => other,
    };
    let needle = needle.replace('_', "");
    let theme = theme.to_ascii_lowercase();
    theme.contains(&needle) || theme.replace('_', "").contains(&needle)
}

pub(crate) fn load_candidates(db: &SqliteStore) -> Result<Vec<Candidate>, String> {
    let mut history: HashMap<String, Vec<(String, Rating)>> = HashMap::new();
    for ev in db.get_review_events_by_type("puzzle")? {
        if let Some(r) = rating_from_i32(ev.rating) {
            history
                .entry(ev.target_id)
                .or_default()
                .push((ev.created_at, r));
        }
    }
    Ok(db
        .get_all_puzzles()?
        .into_iter()
        .map(|record| {
            let card = history
                .get(&record.id)
                .and_then(|h| fsrs::replay_reviews(h));
            Candidate { record, card }
        })
        .collect())
}

/// Which selection constraints a pass enforces (relaxed in stages by `select`).
#[derive(Clone, Copy)]
struct Filters {
    cap: bool,
    exclude: bool,
}

fn pick<'a>(
    cands: &'a [Candidate],
    p: &SelectParams,
    f: Filters,
) -> Option<(&'a Candidate, &'static str)> {
    let allowed = |c: &&Candidate| {
        !(f.exclude && p.exclude.iter().any(|e| e == &c.record.id))
            && p.theme.is_none_or(|t| has_theme(&c.record.theme, t))
    };
    // The difficulty cap only gates NEW material: a due review is always worth doing.
    let within_cap = |c: &&Candidate| !f.cap || c.record.difficulty <= p.cap;
    let matches = |c: &Candidate| p.motif.is_some_and(|m| theme_matches(&c.record.theme, m));
    let closeness = |a: &&Candidate, b: &&Candidate| {
        let da = (a.record.difficulty - p.rating).abs();
        let db = (b.record.difficulty - p.rating).abs();
        da.cmp(&db)
            .then(a.record.difficulty.cmp(&b.record.difficulty))
            .then_with(|| a.record.id.cmp(&b.record.id))
    };

    // 1. due: weakness match first, then oldest due, then lowest stability.
    let due = cands
        .iter()
        .filter(allowed)
        .filter(|c| {
            c.card
                .as_ref()
                .is_some_and(|k| k.due_date.as_str() <= p.today)
        })
        .min_by(|a, b| {
            let (ka, kb) = (a.card.as_ref(), b.card.as_ref());
            (!matches(a))
                .cmp(&!matches(b))
                .then_with(|| ka.map(|k| &k.due_date).cmp(&kb.map(|k| &k.due_date)))
                .then_with(|| {
                    let (sa, sb) = (
                        ka.map_or(0.0, |k| k.stability),
                        kb.map_or(0.0, |k| k.stability),
                    );
                    sa.partial_cmp(&sb).unwrap_or(Ordering::Equal)
                })
                .then_with(|| a.record.id.cmp(&b.record.id))
        });
    if let Some(c) = due {
        return Some((c, "due"));
    }
    // 2. new + weakness motif, 3. any new: closest to the puzzle rating.
    let new: Vec<&Candidate> = cands
        .iter()
        .filter(allowed)
        .filter(within_cap)
        .filter(|c| c.card.is_none())
        .collect();
    if let Some(c) = new.iter().copied().filter(|c| matches(c)).min_by(closeness) {
        return Some((c, "weakness"));
    }
    if let Some(c) = new.iter().copied().min_by(closeness) {
        return Some((c, "new"));
    }
    // 4. earliest not-yet-due puzzle.
    cands
        .iter()
        .filter(allowed)
        .filter(|c| c.card.is_some())
        .min_by(|a, b| {
            a.card
                .as_ref()
                .map(|k| &k.due_date)
                .cmp(&b.card.as_ref().map(|k| &k.due_date))
                .then_with(|| a.record.id.cmp(&b.record.id))
        })
        .map(|c| (c, "due"))
}

/// Deterministic selection. If constraints leave nothing, they are relaxed in
/// stages — the difficulty cap first, exclusions last — so an excluded puzzle is
/// only re-served when nothing else exists, and a non-empty bank never errors.
pub(crate) fn select<'a>(
    cands: &'a [Candidate],
    p: &SelectParams,
) -> Option<(&'a Candidate, &'static str)> {
    [(true, true), (false, true), (true, false), (false, false)]
        .into_iter()
        .find_map(|(cap, exclude)| pick(cands, p, Filters { cap, exclude }))
}

pub(crate) fn puzzle_view(record: PuzzleRecord) -> PuzzleView {
    let total = record.solution_uci.split_whitespace().count();
    PuzzleView {
        id: record.id,
        side_to_move: side_to_move_label(&record.fen).to_string(),
        fen: record.fen,
        theme: record.theme,
        difficulty: record.difficulty,
        solver_moves_count: total.div_ceil(2),
    }
}

pub(crate) fn compute_stats(
    cands: &[Candidate],
    today: &str,
    puzzle_rating: i32,
    top_motif: Option<String>,
) -> PuzzleSchedulingStats {
    let mut st = PuzzleSchedulingStats {
        total_puzzles: cands.len() as u32,
        attempted: 0,
        due_today: 0,
        new_available: 0,
        learning: 0,
        mature: 0,
        lapsed: 0,
        next_due_date: None,
        puzzle_rating,
        top_motif,
    };
    for c in cands {
        let Some(k) = &c.card else {
            st.new_available += 1;
            continue;
        };
        st.attempted += 1;
        if k.due_date.as_str() <= today {
            st.due_today += 1;
        } else if st
            .next_due_date
            .as_deref()
            .is_none_or(|d| k.due_date.as_str() < d)
        {
            st.next_due_date = Some(k.due_date.clone());
        }
        if k.stability >= MATURE_STABILITY_DAYS {
            st.mature += 1;
        } else {
            st.learning += 1;
        }
        if k.lapses > 0 {
            st.lapsed += 1;
        }
    }
    st
}

impl ForgeService {
    /// Pick the next puzzle by FSRS policy (see module docs): due (weakness first) ->
    /// new on the top weakness motif -> any new (closest to rating) -> earliest future due.
    pub fn next_scheduled_puzzle(
        &self,
        max_difficulty: Option<i32>,
        exclude_ids: &[String],
    ) -> Result<ScheduledPuzzle, String> {
        let filter = PuzzleFilter {
            max_difficulty,
            ..PuzzleFilter::default()
        };
        self.next_filtered_puzzle(&filter, exclude_ids)
    }

    /// [`next_scheduled_puzzle`](Self::next_scheduled_puzzle) with a level (shifts the
    /// target rating for new puzzles) and an optional theme (restricts every stage).
    pub fn next_filtered_puzzle(
        &self,
        filter: &PuzzleFilter,
        exclude_ids: &[String],
    ) -> Result<ScheduledPuzzle, String> {
        let rating = self.db.get_puzzle_rating(USER)?;
        let target = level_target(rating, &filter.level);
        let cap = filter
            .max_difficulty
            .unwrap_or_else(|| (target + 400).max(2000));
        let motif = self.weakness_report().top_tactical_motif.map(|(m, _)| m);
        let today = tree::local_now_str();
        let mut cands = load_candidates(&self.db)?;
        if let Some(src) = filter
            .source
            .as_deref()
            .filter(|s| matches!(*s, "own" | "lichess"))
        {
            let own = self.db.get_puzzle_ids_by_source(db_manager::SOURCE_OWN)?;
            let want_own = src == "own";
            cands.retain(|c| own.contains(&c.record.id) == want_own);
            if cands.is_empty() {
                return Err(if want_own {
                    "no puzzles from your games yet".to_string()
                } else {
                    "no Lichess puzzles available".to_string()
                });
            }
        }
        let scheduled = |c: &Candidate, reason: &str| ScheduledPuzzle {
            puzzle: puzzle_view(c.record.clone()),
            reason: reason.to_string(),
            due_date: c.card.as_ref().map(|k| k.due_date.clone()),
            stability: c.card.as_ref().map(|k| k.stability),
            reps: c.card.as_ref().map_or(0, |k| k.reps),
            target_rating: target,
        };
        // A puzzle missed earlier in this session comes back for a second try.
        if let Some(c) = filter
            .retry_now
            .as_deref()
            .and_then(|id| cands.iter().find(|c| c.record.id == id))
        {
            return Ok(scheduled(c, "retry"));
        }
        if filter.missed_only {
            let missed = self.db.missed_puzzle_ids()?;
            return missed
                .iter()
                .filter(|id| !exclude_ids.contains(id))
                .find_map(|id| cands.iter().find(|c| &c.record.id == id))
                .map(|c| scheduled(c, "missed"))
                .ok_or_else(|| {
                    if missed.is_empty() {
                        "no missed puzzles".to_string()
                    } else {
                        "no more missed puzzles this session".to_string()
                    }
                });
        }
        let theme = filter.theme.as_deref().filter(|t| !t.trim().is_empty());
        // Puzzles queued by a finished game review come first (unless a theme is
        // chosen or only Lichess puzzles are wanted).
        if theme.is_none() && filter.source.as_deref() != Some("lichess") {
            let queue = self.db.review_puzzle_queue().unwrap_or_default();
            if let Some(c) = queue.iter().find_map(|id| {
                cands
                    .iter()
                    .find(|c| &c.record.id == id && !exclude_ids.contains(id))
            }) {
                return Ok(ScheduledPuzzle {
                    puzzle: puzzle_view(c.record.clone()),
                    reason: "review".to_string(),
                    due_date: c.card.as_ref().map(|k| k.due_date.clone()),
                    stability: c.card.as_ref().map(|k| k.stability),
                    reps: c.card.as_ref().map_or(0, |k| k.reps),
                    target_rating: target,
                });
            }
        }
        let params = SelectParams {
            today: &today,
            rating: target,
            cap,
            exclude: exclude_ids,
            motif: motif.as_deref(),
            theme,
        };
        let (c, reason) = select(&cands, &params).ok_or_else(|| match theme {
            Some(t) => format!("no puzzles for theme {t}"),
            None => "no puzzles available".to_string(),
        })?;
        Ok(ScheduledPuzzle {
            puzzle: puzzle_view(c.record.clone()),
            reason: reason.to_string(),
            due_date: c.card.as_ref().map(|k| k.due_date.clone()),
            stability: c.card.as_ref().map(|k| k.stability),
            reps: c.card.as_ref().map_or(0, |k| k.reps),
            target_rating: target,
        })
    }

    /// Stored puzzles per theme key, most common first.
    pub fn puzzle_theme_counts(&self) -> Result<Vec<(String, u32)>, String> {
        let groups = self.db.puzzle_theme_groups()?;
        Ok(crate::puzzle_themes::theme_counts_weighted(
            groups.iter().map(|(t, n)| (t.as_str(), *n)),
        ))
    }

    pub fn puzzle_stats(&self) -> Result<PuzzleSchedulingStats, String> {
        let rating = self.db.get_puzzle_rating(USER)?;
        let motif = self.weakness_report().top_tactical_motif.map(|(m, _)| m);
        let cands = load_candidates(&self.db)?;
        Ok(compute_stats(&cands, &tree::local_now_str(), rating, motif))
    }

    /// Record one puzzle attempt: training event + FSRS review event (auto-rated by
    /// [`fsrs::puzzle_rating`]), update the puzzle rating (Elo-style against the
    /// puzzle's rating, see [`crate::puzzle_themes::rated_update`]; clamped
    /// 400..=3200), and return the replayed card's next schedule.
    pub fn record_puzzle_attempt(
        &mut self,
        puzzle_id: &str,
        solved: bool,
        elapsed_secs: Option<u64>,
    ) -> Result<PuzzleAttemptResult, String> {
        let puzzle = self
            .db
            .get_puzzle(puzzle_id)?
            .ok_or_else(|| format!("puzzle not found: {puzzle_id}"))?;
        let rating =
            fsrs::puzzle_rating(solved, elapsed_secs, fsrs::puzzle_hesitation_secs(&self.db));
        let current = self.db.get_puzzle_rating(USER)?;
        let prior_attempts = self.db.get_review_events_by_type("puzzle")?.len();
        let (new_rating, rating_delta) =
            rated_update(current, puzzle.difficulty, solved, prior_attempts);
        let now_ts = tree::utc_timestamp_str();
        let review_id = format!("puzzle-{}-{}", puzzle.id, uuid_now());
        let duration_ms = elapsed_secs.map(|s| s.saturating_mul(1000));
        self.db.run_in_savepoint(|db| {
            db.insert_training_event(&TrainingEventRecord {
                id: format!("evt_{}", uuid_now()),
                user_id: USER.to_string(),
                kind: "puzzle".to_string(),
                target_id: puzzle.id.clone(),
                outcome: if solved { "Correct" } else { "Failed" }.to_string(),
                score_delta: new_rating as f32,
                created_at: now_ts.clone(),
            })?;
            db.insert_review_event(&ReviewEventRecord {
                id: review_id.clone(),
                user_id: USER.to_string(),
                target_type: "puzzle".to_string(),
                target_id: puzzle.id.clone(),
                rating: rating as i32,
                source: SOURCE.to_string(),
                course_id: None,
                line_id: None,
                move_id: None,
                created_at: now_ts.clone(),
            })?;
            match duration_ms {
                Some(ms) => db.set_review_event_duration(&review_id, ms),
                None => Ok(()),
            }
        })?;
        // Attempted once: FSRS schedules it from here on.
        self.db.dequeue_review_puzzle(&puzzle.id)?;
        // get_review_events_for_target is newest-first; replay needs oldest-first.
        let history: Vec<(String, Rating)> = self
            .db
            .get_review_events_for_target("puzzle", &puzzle.id)?
            .into_iter()
            .rev()
            .filter_map(|e| rating_from_i32(e.rating).map(|r| (e.created_at, r)))
            .collect();
        let card = fsrs::replay_reviews(&history)
            .ok_or_else(|| "failed to derive FSRS card state".to_string())?;
        Ok(PuzzleAttemptResult {
            puzzle_id: puzzle.id,
            rating: rating_label(rating).to_string(),
            new_puzzle_rating: new_rating,
            rating_delta,
            next_due_date: card.due_date,
            stability: card.stability,
            reps: card.reps,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str, theme: &str, difficulty: i32) -> PuzzleRecord {
        PuzzleRecord {
            id: id.into(),
            fen: "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1".into(),
            solution_uci: "d1d8".into(),
            theme: theme.into(),
            difficulty,
        }
    }

    fn card(due: &str, stability: f64, lapses: u32) -> Option<CardState> {
        Some(CardState {
            stability,
            difficulty: 5.0,
            reps: 2,
            lapses,
            last_review: "2026-01-01".into(),
            due_date: due.into(),
        })
    }

    fn cand(id: &str, theme: &str, diff: i32, card: Option<CardState>) -> Candidate {
        Candidate {
            record: rec(id, theme, diff),
            card,
        }
    }

    fn params<'a>(exclude: &'a [String], motif: Option<&'a str>) -> SelectParams<'a> {
        SelectParams {
            today: "2026-06-10",
            rating: 1500,
            cap: 2000,
            exclude,
            motif,
            theme: None,
        }
    }

    fn chosen(c: &[Candidate], p: &SelectParams) -> (String, &'static str) {
        let (c, r) = select(c, p).expect("a puzzle");
        (c.record.id.clone(), r)
    }

    #[test]
    fn due_beats_new() {
        let c = vec![
            cand("new", "fork", 1500, None),
            cand("due", "mate", 1900, card("2026-06-10", 3.0, 0)),
        ];
        assert_eq!(chosen(&c, &params(&[], None)), ("due".into(), "due"));
    }

    #[test]
    fn due_orders_weakness_then_oldest_then_stability() {
        let c = vec![
            cand("old", "mate", 1500, card("2026-06-01", 3.0, 0)),
            cand("weak", "fork", 1500, card("2026-06-09", 3.0, 0)),
            cand("stab_hi", "mate", 1500, card("2026-06-01", 9.0, 0)),
        ];
        assert_eq!(chosen(&c, &params(&[], Some("fork"))).0, "weak");
        // No motif: oldest due; stability breaks the date tie (lowest first).
        assert_eq!(chosen(&c, &params(&[], None)).0, "old");
        let c2 = vec![c[2].clone(), c[0].clone()];
        assert_eq!(chosen(&c2, &params(&[], None)).0, "old");
    }

    #[test]
    fn weakness_motif_beats_non_match_for_new() {
        let c = vec![
            cand("a_exact", "mate", 1500, None),
            cand("b_motif", "back_rank_mate", 1900, None),
        ];
        let got = chosen(&c, &params(&[], Some("back_rank_weakness")));
        assert_eq!(got, ("b_motif".into(), "weakness"));
        assert_eq!(chosen(&c, &params(&[], None)), ("a_exact".into(), "new"));
    }

    #[test]
    fn exclude_ids_honored_and_new_closest_to_rating() {
        let c = vec![
            cand("p1400", "x", 1400, None),
            cand("p1510", "x", 1510, None),
            cand("p1900", "x", 1900, None),
        ];
        assert_eq!(chosen(&c, &params(&[], None)).0, "p1510");
        let ex = vec!["p1510".to_string()];
        assert_eq!(chosen(&c, &params(&ex, None)).0, "p1400");
        // Cap honored.
        let mut p = params(&[], None);
        p.cap = 1450;
        assert_eq!(chosen(&c, &p).0, "p1400");
    }

    #[test]
    fn falls_back_to_earliest_future_due_then_ignores_filters() {
        let c = vec![
            cand("later", "x", 1500, card("2026-07-20", 9.0, 0)),
            cand("soon", "x", 1500, card("2026-06-15", 3.0, 0)),
        ];
        assert_eq!(chosen(&c, &params(&[], None)), ("soon".into(), "due"));
        // Everything excluded: last resort ignores exclusions rather than erroring.
        let ex = vec!["soon".to_string(), "later".to_string()];
        assert_eq!(chosen(&c, &params(&ex, None)).0, "soon");
        assert!(select(&[], &params(&[], None)).is_none());
    }

    #[test]
    fn exclusion_survives_when_only_the_cap_blocks() {
        // Excluded A fits the cap; B is over the cap. Relaxing the cap must win
        // over re-serving the puzzle the caller asked to skip.
        let c = vec![cand("a", "x", 1000, None), cand("b", "x", 2600, None)];
        let ex = vec!["a".to_string()];
        assert_eq!(chosen(&c, &params(&ex, None)), ("b".into(), "new"));
    }

    #[test]
    fn due_reviews_ignore_the_difficulty_cap() {
        let c = vec![
            cand("hard_due", "x", 2600, card("2026-06-01", 2.0, 0)),
            cand("easy_new", "x", 1500, None),
        ];
        assert_eq!(chosen(&c, &params(&[], None)), ("hard_due".into(), "due"));
    }

    #[test]
    fn chosen_theme_restricts_every_stage_and_is_never_relaxed() {
        let c = vec![
            cand("due_mate", "mate,mateIn1", 1500, card("2026-06-01", 2.0, 0)),
            cand("new_fork", "fork", 2600, None),
            cand("new_pin", "pin", 1500, None),
        ];
        let mut p = params(&[], None);
        p.theme = Some("fork");
        // Over the cap, but the only fork: the cap relaxes, the theme does not.
        assert_eq!(chosen(&c, &p), ("new_fork".into(), "new"));
        p.theme = Some("mateIn1");
        assert_eq!(chosen(&c, &p), ("due_mate".into(), "due"));
        p.theme = Some("mateIn");
        assert!(select(&c, &p).is_none());
    }

    #[test]
    fn source_filter_separates_own_game_puzzles() {
        let mut svc = svc_with(&[rec("lichess_x", "fork", 1500)]);
        let f = |s: &str| PuzzleFilter {
            source: Some(s.into()),
            ..PuzzleFilter::default()
        };
        assert!(svc
            .next_filtered_puzzle(&f("own"), &[])
            .unwrap_err()
            .contains("from your games"));
        svc.db
            .insert_own_puzzle(&rec("own_1", "pin", 1400), "g1", 5)
            .unwrap();
        assert_eq!(
            svc.next_filtered_puzzle(&f("own"), &[]).unwrap().puzzle.id,
            "own_1"
        );
        assert_eq!(
            svc.next_filtered_puzzle(&f("lichess"), &[])
                .unwrap()
                .puzzle
                .id,
            "lichess_x"
        );
        assert!(svc
            .next_filtered_puzzle(&PuzzleFilter::default(), &[])
            .is_ok());
    }

    #[test]
    fn level_shifts_the_target_for_new_puzzles() {
        let svc = svc_with(&[
            rec("easy", "fork", 900),
            rec("mid", "fork", 1500),
            rec("hard", "pin", 2100),
        ]);
        let pick = |level: &str, theme: Option<&str>| {
            let f = PuzzleFilter {
                level: level.into(),
                theme: theme.map(str::to_string),
                max_difficulty: None,
                source: None,
                ..PuzzleFilter::default()
            };
            svc.next_filtered_puzzle(&f, &[]).expect("pick")
        };
        assert_eq!(pick("normal", None).puzzle.id, "mid");
        assert_eq!(pick("easiest", None).puzzle.id, "easy");
        let hardest = pick("hardest", None);
        assert_eq!(
            (hardest.puzzle.id.as_str(), hardest.target_rating),
            ("hard", 2100)
        );
        assert_eq!(pick("hardest", Some("fork")).puzzle.id, "mid");
        let none = svc.next_filtered_puzzle(
            &PuzzleFilter {
                theme: Some("skewer".into()),
                ..PuzzleFilter::default()
            },
            &[],
        );
        assert_eq!(none.unwrap_err(), "no puzzles for theme skewer");
        let counts = svc.puzzle_theme_counts().expect("counts");
        assert_eq!(counts[0], ("fork".to_string(), 2));
    }

    #[test]
    fn stats_counts() {
        let c = vec![
            cand("n1", "x", 1500, None),
            cand("n2", "x", 1500, None),
            cand("due", "x", 1500, card("2026-06-10", 3.0, 1)),
            cand("fut", "x", 1500, card("2026-06-20", 30.0, 0)),
            cand("fut2", "x", 1500, card("2026-06-15", 4.0, 0)),
        ];
        let s = compute_stats(&c, "2026-06-10", 1540, Some("fork".into()));
        assert_eq!(s.total_puzzles, 5);
        assert_eq!(s.attempted, 3);
        assert_eq!(s.due_today, 1);
        assert_eq!(s.new_available, 2);
        assert_eq!(s.learning, 2);
        assert_eq!(s.mature, 1);
        assert_eq!(s.lapsed, 1);
        assert_eq!(s.next_due_date.as_deref(), Some("2026-06-15"));
        assert_eq!(s.puzzle_rating, 1540);
        assert_eq!(s.top_motif.as_deref(), Some("fork"));
    }

    fn svc_with(puzzles: &[PuzzleRecord]) -> ForgeService {
        let mut db = SqliteStore::new_in_memory().expect("db");
        db.bootstrap().expect("bootstrap");
        for p in puzzles {
            db.insert_puzzle(p).expect("insert");
        }
        ForgeService::from_store(db, ":memory:", "stockfish")
    }

    #[test]
    fn puzzle_threshold_setting_changes_the_grade() {
        let mut svc = svc_with(&[rec("p1", "mate", 1500), rec("p2", "mate", 1500)]);
        // Default 30s: 40s is Hard.
        let hard = svc.record_puzzle_attempt("p1", true, Some(40)).expect("a");
        assert_eq!(hard.rating, "hard");
        svc.db
            .set_setting(fsrs::PUZZLE_HESITATION_KEY, "60")
            .expect("set");
        let good = svc.record_puzzle_attempt("p2", true, Some(40)).expect("b");
        assert_eq!(good.rating, "good");
    }

    #[test]
    fn record_attempt_round_trip() {
        let mut svc = svc_with(&[rec("p1", "mate", 1500)]);
        assert_eq!(svc.puzzle_stats().expect("stats").new_available, 1);
        let good = svc
            .record_puzzle_attempt("p1", true, Some(5))
            .expect("good");
        assert_eq!(good.rating, "good");
        assert_eq!(good.new_puzzle_rating, 1516);
        assert_eq!(good.rating_delta, 16);
        assert!(good.next_due_date > tree::local_now_str());
        assert_eq!(
            svc.db
                .get_review_events_by_type("puzzle")
                .expect("ev")
                .len(),
            1
        );
        let st = svc.puzzle_stats().expect("stats");
        assert_eq!((st.attempted, st.new_available, st.due_today), (1, 0, 0));
        assert_eq!(st.puzzle_rating, 1516);

        let hard = svc
            .record_puzzle_attempt("p1", true, Some(99))
            .expect("hard");
        assert_eq!(hard.rating, "hard");
        let again = svc.record_puzzle_attempt("p1", false, None).expect("again");
        // Timed answers store their duration; untimed ones stay NULL.
        assert_eq!(
            svc.db
                .review_durations_for_target("puzzle", "p1")
                .expect("d"),
            vec![Some(5_000), Some(99_000), None]
        );
        assert_eq!(again.rating, "again");
        assert!(again.next_due_date < good.next_due_date);
        assert!(again.stability < good.stability);
        assert_eq!(again.reps, 3);
        assert_eq!(svc.puzzle_stats().expect("stats").lapsed, 1);
        assert!(svc.record_puzzle_attempt("nope", true, None).is_err());
    }

    #[test]
    fn next_scheduled_puzzle_serves_new_then_future_due() {
        let mut svc = svc_with(&[rec("p1", "mate", 1500)]);
        let first = svc.next_scheduled_puzzle(None, &[]).expect("next");
        assert_eq!(first.puzzle.id, "p1");
        assert_eq!(first.reason, "new");
        assert!(first.due_date.is_none());
        svc.record_puzzle_attempt("p1", true, None).expect("rec");
        let again = svc.next_scheduled_puzzle(None, &[]).expect("next");
        assert_eq!(again.reason, "due");
        assert!(again.due_date.is_some());
        assert!(again.stability.is_some());
        assert!(svc_with(&[]).next_scheduled_puzzle(None, &[]).is_err());
    }

    #[test]
    fn check_puzzle_records_an_attempt() {
        let mut svc = svc_with(&[rec("p1", "mate", 1500)]);
        let bad = svc
            .check_puzzle("p1", &["a1a2".to_string()])
            .expect("check");
        assert!(!bad.solved);
        assert_eq!(bad.new_rating, 1484);
        let ok = svc
            .check_puzzle("p1", &["d1d8".to_string()])
            .expect("check");
        assert!(ok.solved);
        let events = svc.db.get_review_events_by_type("puzzle").expect("ev");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].rating, Rating::Again as i32);
        assert_eq!(events[1].rating, Rating::Good as i32);
        assert_eq!(events[1].source, "puzzle_trainer");
        // -16 for the miss, then +17 for solving a puzzle rated above 1484.
        assert_eq!(svc.db.get_puzzle_rating("default_user").expect("r"), 1501);
    }
}
