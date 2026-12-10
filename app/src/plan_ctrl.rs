//! Dashboard "Today's plan": builds the day's plan once, ticks steps off from the
//! events recorded today, and routes each Start button to the right screen.

use crate::state::*;
use crate::*;
use db_manager::{PlanRow, SqliteStore};
use forge_core::plan::{self, Activity, PlanInputs};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;

/// One row of the card: (key, title, detail, estimate, progress, done, target).
pub(crate) type StepView = (String, String, String, String, String, bool, String);

#[derive(Debug, Default, PartialEq)]
pub(crate) struct PlanView {
    pub steps: Vec<StepView>,
    pub header: String,
    pub summary: String,
    pub all_done: bool,
    pub minutes: u32,
}

/// Due-line count, stored puzzle themes and the mean forgetting of due moves: the slow
/// inputs (they scan the whole repertoire and puzzle tables).
type SlowInputs = (u32, Vec<(String, u32)>, Option<f64>);

/// The slow inputs, kept for the rest of the day so changing the plan length is
/// instant. The plan itself is built once a day, so day-old counts are what it uses.
static SLOW_INPUTS: std::sync::Mutex<Option<(String, SlowInputs)>> = std::sync::Mutex::new(None);

fn slow_inputs(db: &SqliteStore, today: &str) -> SlowInputs {
    let compute = || {
        let due_lines = db
            .count_review_due_lines(None, today, 50)
            .map(|n| n as u32)
            .unwrap_or(0);
        let stored = db
            .puzzle_theme_groups()
            .map(|g| {
                forge_core::puzzle_themes::theme_counts_weighted(
                    g.iter().map(|(t, n)| (t.as_str(), *n)),
                )
            })
            .unwrap_or_default();
        let forgetting = db
            .due_fsrs_states(today.get(..10).unwrap_or(today), 2000)
            .ok()
            .and_then(|s| plan::mean_forgetting(&s));
        (due_lines, stored, forgetting)
    };
    if cfg!(test) {
        return compute();
    }
    let day = today.get(..10).unwrap_or(today).to_string();
    let mut cache = SLOW_INPUTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((d, v)) = cache.as_ref() {
        if *d == day {
            return v.clone();
        }
    }
    let v = compute();
    *cache = Some((day, v.clone()));
    v
}

/// The user's mistakes in reviewed games (Settings usernames decide which side is theirs).
fn user_mistakes(db: &SqliteStore) -> Vec<plan::MistakeRow> {
    let lichess = crate::stats_ctrl::username(db, "lichess_username", "LICHESS_USERNAME");
    let chesscom = crate::stats_ctrl::username(db, "chesscom_username", "CHESSCOM_USERNAME");
    let reviewed = db.reviewed_moves().unwrap_or_default();
    let (samples, _, _) = crate::stats_ctrl::mistake_samples(&reviewed, &lichess, &chesscom);
    samples
        .into_iter()
        .map(|m| plan::MistakeRow {
            ply: m.ply,
            motif: m.theme,
            loss_cp: m.loss,
        })
        .collect()
}

fn gather_inputs(db: &SqliteStore, today: &str, minutes: u32, motif: Option<&str>) -> PlanInputs {
    let (due_lines, stored, review_forgetting) = slow_inputs(db, today);
    let attempts = db.puzzle_attempt_themes().unwrap_or_default();
    let rows = user_mistakes(db);
    let mistakes = plan::summarize_mistakes(&rows);
    let theme = plan::best_theme(
        plan::theme_evidence(&attempts, &stored, &rows),
        mistakes.total,
    )
    .or_else(|| {
        // No evidence of its own: the older rule (failure rate, then the top motif).
        plan::weakest_theme(&attempts, &stored, motif).map(|(key, name)| plan::ThemeEvidence {
            key,
            name,
            ..Default::default()
        })
    });
    let drills: Vec<(String, String)> = forge_core::endgame::builtin_endgame_drills()
        .iter()
        .map(|d| (d.id.to_string(), d.title.to_string()))
        .collect();
    let endgame = plan::pick_endgame_drill(&drills, &db.endgame_last_passed().unwrap_or_default());
    let endgame_mastery = endgame
        .as_ref()
        .and_then(|(id, _)| db.endgame_progress().ok()?.remove(id))
        .map_or(plan::Mastery::NotMastered, |p| {
            if p.mastered {
                plan::Mastery::Mastered
            } else if p.passed_with_help {
                plan::Mastery::PassedWithHelp
            } else {
                plan::Mastery::NotMastered
            }
        });
    let review_game = db
        .latest_unreviewed_game()
        .ok()
        .flatten()
        .map(|(id, w, b, date)| {
            let label = if date.is_empty() {
                format!("{w} vs {b}")
            } else {
                format!("{w} vs {b} ({})", date.get(..10).unwrap_or(&date))
            };
            (id, label)
        });
    let avg_puzzle_secs = db
        .puzzle_solve_stats()
        .ok()
        .filter(|s| s.solved >= plan::MIN_TIMING_SAMPLES)
        .and_then(|s| s.avg_solve_seconds)
        .map(f64::from);
    let avg_drill_secs = db
        .avg_drill_timing()
        .ok()
        .flatten()
        .filter(|t| t.samples >= plan::MIN_TIMING_SAMPLES)
        .map(|t| t.avg_seconds);
    PlanInputs {
        minutes,
        due_lines,
        review_forgetting,
        theme,
        mistakes,
        endgame,
        endgame_mastery,
        review_game,
        avg_puzzle_secs,
        avg_drill_secs,
    }
}

/// Build (once per day and length) and evaluate today's plan.
pub(crate) fn evaluate(
    db: &mut SqliteStore,
    today: &str,
    now: &str,
    motif: Option<&str>,
) -> Result<PlanView, String> {
    let minutes = db
        .get_setting(plan::SETTING_PLAN_MINUTES)?
        .and_then(|v| v.parse().ok())
        .map_or(plan::DEFAULT_PLAN_MINUTES, plan::normalize_minutes);
    let mut rows = db.plan_rows(today)?;
    if rows.first().is_none_or(|r| r.plan_minutes != minutes) {
        let steps = plan::build_plan(&gather_inputs(db, today, minutes, motif));
        rows = steps
            .into_iter()
            .map(|s| PlanRow {
                step: s.key.to_string(),
                title: s.title,
                detail: s.why,
                target: s.target,
                goal: s.goal,
                est_min: s.est_min,
                plan_minutes: minutes,
                done_at: None,
            })
            .collect();
        db.replace_plan(today, &rows)?;
    }
    let act = db.activity_on(today)?;
    let mut activity = Activity {
        line_reviews: act.line_reviews,
        puzzles: act.puzzles,
        puzzles_solved: act.puzzles_solved,
        endgames_passed: act.endgames_passed,
        game_reviewed: act.games_analysed > 0,
    };
    let mut view = PlanView {
        minutes,
        ..Default::default()
    };
    let mut done_count = 0;
    let mut total_est = 0;
    for r in &rows {
        let step_act = if r.step == plan::STEP_GAME {
            Activity {
                game_reviewed: db.game_is_user_reviewed(&r.target),
                ..activity
            }
        } else {
            activity
        };
        let (done_n, goal, finished) = plan::step_progress(&r.step, r.goal, &step_act);
        let done = finished || r.done_at.is_some();
        if finished && r.done_at.is_none() {
            db.mark_plan_step_done(today, &r.step, now)?;
        }
        done_count += usize::from(done);
        total_est += r.est_min;
        if r.step == plan::STEP_GAME && done {
            activity.game_reviewed = true;
        }
        view.steps.push((
            r.step.clone(),
            r.title.clone(),
            r.detail.clone(),
            format!("~{} min", r.est_min),
            if goal > 1 {
                format!("{done_n}/{goal}")
            } else {
                String::new()
            },
            done,
            r.target.clone(),
        ));
    }
    view.all_done = !rows.is_empty() && done_count == rows.len();
    view.header = if rows.is_empty() {
        "Nothing to plan yet".to_string()
    } else {
        format!(
            "{done_count} of {} done - about {total_est} min",
            rows.len()
        )
    };
    if view.all_done {
        let minutes_today = forge_core::progress::daily_minutes(&db.training_timestamps()?)
            .get(today)
            .copied()
            .unwrap_or(0.0);
        view.summary = plan::plan_summary(&activity, minutes_today);
    }
    Ok(view)
}

fn apply(app: &AppWindow, v: &PlanView) {
    let b = app.global::<PlanBridge>();
    let items: Vec<PlanStepItem> = v
        .steps
        .iter()
        .map(|(k, t, d, e, p, done, tg)| PlanStepItem {
            key: k.as_str().into(),
            title: t.as_str().into(),
            detail: d.as_str().into(),
            estimate: e.as_str().into(),
            progress: p.as_str().into(),
            done: *done,
            target: tg.as_str().into(),
        })
        .collect();
    b.set_steps(ModelRc::from(Rc::new(VecModel::from(items))));
    b.set_header(v.header.as_str().into());
    b.set_summary(v.summary.as_str().into());
    b.set_all_done(v.all_done);
    b.set_minutes(v.minutes as i32);
}

/// Bumped by every refresh; only the newest one updates the card.
static REFRESH_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Rebuild the card on a worker thread (saving a new plan length first, if given).
/// The card shows a busy state until the newest refresh lands.
fn spawn_refresh(
    app: &AppWindow,
    ctx_state: &std::sync::Arc<std::sync::Mutex<AppState>>,
    db_path: &str,
    new_minutes: Option<u32>,
) {
    use std::sync::atomic::Ordering;
    let gen = REFRESH_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    app.global::<PlanBridge>().set_busy(true);
    // Don't block the UI thread on the shared state: if another task holds it,
    // reuse the motif from the last refresh.
    static LAST_MOTIF: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let mut last = LAST_MOTIF.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(st) = ctx_state.try_lock() {
        *last = st.top_weakness_motif.clone();
    }
    let motif = last.clone();
    drop(last);
    let weak = app.as_weak();
    let db_path = db_path.to_string();
    std::thread::spawn(move || {
        let res = crate::util::open_thread_db(&db_path).and_then(|mut db| {
            if let Some(m) = new_minutes {
                db.set_setting(plan::SETTING_PLAN_MINUTES, &m.to_string())?;
            }
            evaluate(
                &mut db,
                &forge_core::tree::local_now_str(),
                &forge_core::tree::utc_timestamp_str(),
                motif.as_deref(),
            )
        });
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            if REFRESH_GEN.load(Ordering::SeqCst) != gen {
                return; // a newer refresh is on its way
            }
            app.global::<PlanBridge>().set_busy(false);
            match res {
                Ok(v) => apply(&app, &v),
                Err(e) => eprintln!("plan: {e}"),
            }
        });
    });
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let bridge = app.global::<PlanBridge>();
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        let db_path = ctx.db_path.clone();
        bridge.on_refresh(move || {
            if let Some(app) = weak.upgrade() {
                spawn_refresh(&app, &state, &db_path, None);
            }
        });
    }
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        let db_path = ctx.db_path.clone();
        bridge.on_set_minutes(move |m| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let m = plan::normalize_minutes(m.max(0) as u32);
            // Highlight the chosen length at once; the plan follows when rebuilt.
            app.global::<PlanBridge>().set_minutes(m as i32);
            spawn_refresh(&app, &state, &db_path, Some(m));
        });
    }
    {
        let weak = app.as_weak();
        bridge.on_start(move |key, target| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let target = SharedString::from(target.as_str());
            match key.as_str() {
                plan::STEP_REVIEWS => {
                    app.invoke_select_screen("repertoire".into());
                    app.invoke_select_course("".into());
                    app.invoke_start_smart_session("review_due".into());
                }
                plan::STEP_PUZZLES => {
                    app.invoke_select_screen("puzzles".into());
                    if target.is_empty() {
                        app.invoke_load_puzzle();
                    } else {
                        app.invoke_puzzle_set_theme(target);
                    }
                }
                plan::STEP_ENDGAME => {
                    app.invoke_select_screen("endgames".into());
                    app.invoke_endgame_select_drill(target);
                }
                plan::STEP_GAME => {
                    app.invoke_select_screen("review".into());
                    app.invoke_select_game(target);
                }
                _ => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_manager::{GameRecord, TrainingEventRecord, TrainingStore};

    fn store() -> SqliteStore {
        let mut s = SqliteStore::new_in_memory().unwrap();
        s.bootstrap().unwrap();
        s.run_migrations().unwrap();
        s
    }

    fn event(kind: &str, outcome: &str, n: u32) -> TrainingEventRecord {
        TrainingEventRecord {
            id: format!("e{n}"),
            user_id: "default_user".into(),
            kind: kind.into(),
            target_id: "x".into(),
            outcome: outcome.into(),
            score_delta: 0.0,
            created_at: format!("2026-12-08T10:{n:02}:00Z"),
        }
    }

    #[test]
    fn plan_is_stored_once_and_ticks_from_events() {
        let mut db = store();
        db.insert_game(&GameRecord {
            id: "g1".into(),
            source: "t".into(),
            white: "You".into(),
            black: "Bot".into(),
            result: Some("1-0".into()),
            eco: None,
            pgn: "1. e4 e5".into(),
            played_at: Some("2026-12-07".into()),
        })
        .unwrap();
        let today = "2026-12-08";
        let v = evaluate(&mut db, today, "2026-12-08T09:00:00Z", None).unwrap();
        let mut keys: Vec<&str> = v.steps.iter().map(|s| s.0.as_str()).collect();
        keys.sort_unstable(); // the order follows the priority scores
        assert_eq!(keys, ["endgame", "game", "puzzles"]); // no due lines
        assert!(!v.all_done);
        assert!(
            v.steps.iter().all(|s| !s.2.is_empty()),
            "every step says why"
        );
        let game = v.steps.iter().find(|s| s.0 == "game").unwrap();
        assert_eq!(game.6, "g1");
        let puzzles = v.steps.iter().find(|s| s.0 == "puzzles").unwrap();
        let goal: u32 = puzzles.4.split('/').nth(1).unwrap().parse().unwrap();

        // Finish everything with real events.
        let mut n = 0;
        for _ in 0..goal {
            db.insert_training_event(&event("puzzle", "Correct", n))
                .unwrap();
            n += 1;
        }
        db.insert_training_event(&event("endgame_drill", "Passed", n))
            .unwrap();
        // Engine analysis alone does not finish the game step; opening it in review does.
        db.insert_training_event(&event("mistake_tree", "worst drop", n + 1))
            .unwrap();
        let v = evaluate(&mut db, today, "2026-12-08T10:30:00Z", None).unwrap();
        assert!(!v.all_done);
        db.mark_game_user_reviewed("g1").unwrap();
        let v = evaluate(&mut db, today, "2026-12-08T11:00:00Z", None).unwrap();
        assert!(v.all_done, "{v:?}");
        assert!(v.summary.starts_with("Plan complete in about"));
        // Stored: still the same plan and ticks persist.
        assert!(db
            .plan_rows(today)
            .unwrap()
            .iter()
            .all(|r| r.done_at.is_some()));
        // Changing the length rebuilds the plan.
        db.set_setting(plan::SETTING_PLAN_MINUTES, "10").unwrap();
        let v = evaluate(&mut db, today, "2026-12-08T11:05:00Z", None).unwrap();
        assert_eq!(v.minutes, 10);
        assert!(v.steps.iter().all(|s| s.0 != "game"));
    }
}
