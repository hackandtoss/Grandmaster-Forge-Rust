//! Opening Insights page: repertoire gap finder, results by line, model games.
//! All network/engine/DB work runs on worker threads with their own connections;
//! the UI thread only holds the displayed lists in thread-locals.

use crate::state::*;
use crate::util::open_thread_db;
use crate::*;
use forge_core::insights::{self, Deviator, Gap, LineGroup};
use forge_core::insights_net::{self as net, EngineSuggestion, LineEnd, MasterGameRow};
use forge_core::service::ForgeService;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

static CANCEL: AtomicBool = AtomicBool::new(false);

struct GapEntry {
    gap: Gap,
    side: String,
    range: String,
    seen: u32,
    games: u32,
    engine: Option<EngineSuggestion>,
    added: bool,
}

thread_local! {
    static GAPS: RefCell<Vec<GapEntry>> = const { RefCell::new(Vec::new()) };
    static COURSE_IDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static LINES: RefCell<Vec<LineEnd>> = const { RefCell::new(Vec::new()) };
}

fn ss(s: impl Into<String>) -> slint::SharedString {
    slint::SharedString::from(s.into())
}

fn token() -> String {
    std::env::var("LICHESS_API_KEY").unwrap_or_default()
}

fn render_gaps(app: &AppWindow) {
    let rows: Vec<InsightGap> = GAPS.with(|g| {
        g.borrow()
            .iter()
            .map(|e| InsightGap {
                text: ss(e.gap.describe(&e.range)),
                detail: ss(format!(
                    "{} games at this position (avg rating {}) · you reached it in {} of your {} {} games",
                    e.gap.position_games,
                    e.gap
                        .avg_rating
                        .map(|r| r.to_string())
                        .unwrap_or_else(|| "?".into()),
                    e.seen,
                    e.games,
                    e.side
                )),
                engine: ss(e
                    .engine
                    .as_ref()
                    .map(|m| format!("Engine: {} ({})", m.san, m.eval_text))
                    .unwrap_or_default()),
                added: e.added,
            })
            .collect()
    });
    app.global::<InsightsBridge>()
        .set_gaps(slint::ModelRc::from(Rc::new(slint::VecModel::from(rows))));
}

pub(crate) fn deviation_text(g: &insights::GameRow) -> String {
    let at = g.deviation_label.clone().unwrap_or_default();
    match g.deviator {
        Deviator::You => format!(
            "You left the repertoire at {at} (after {} plies)",
            g.matched_plies
        ),
        Deviator::Opponent => format!(
            "Opponent left the repertoire at {at} (after {} plies)",
            g.matched_plies
        ),
        Deviator::BookEnd => format!("Repertoire ended at {at} (after {} plies)", g.matched_plies),
        Deviator::GameEnded => format!(
            "Game ended inside the repertoire ({} plies)",
            g.matched_plies
        ),
    }
}

fn result_rows(groups: &[LineGroup]) -> Vec<InsightRow> {
    let mut out = Vec::new();
    for g in groups {
        let title = match &g.line {
            Some(l) => format!("{} › {}", l.course_title, l.line_title),
            None => format!("Outside your repertoire ({})", g.side),
        };
        let score = g
            .score_pct()
            .map(|s| format!("score {s:.0}%"))
            .unwrap_or_else(|| "no results".into());
        let acc = g
            .avg_accuracy()
            .map(|a| format!(" · avg accuracy {a:.0}%"))
            .unwrap_or_default();
        out.push(InsightRow {
            kind: 0,
            text: ss(title),
            sub: ss(format!("{} games · {score}{acc}", g.games.len())),
            game_id: ss(""),
        });
        for r in &g.games {
            let acc = r
                .accuracy
                .map(|a| format!(" · acc {a:.0}%"))
                .unwrap_or_default();
            out.push(InsightRow {
                kind: 1,
                text: ss(format!("{} vs {} · {}{acc}", r.side, r.opponent, r.result)),
                sub: ss(deviation_text(r)),
                game_id: ss(r.game_id.clone()),
            });
        }
    }
    out
}

fn master_rows(rows: &[MasterGameRow]) -> Vec<InsightPick> {
    rows.iter()
        .map(|g| {
            let r = |x: Option<i32>| x.map(|v| format!(" ({v})")).unwrap_or_default();
            InsightPick {
                text: ss(format!(
                    "{}{} vs {}{}",
                    g.white,
                    r(g.white_rating),
                    g.black,
                    r(g.black_rating)
                )),
                sub: ss(format!(
                    "{} · {}",
                    g.year.map(|y| y.to_string()).unwrap_or_default(),
                    g.result
                )),
                id: ss(g.id.clone()),
            }
        })
        .collect()
}

fn refresh_lines(app: &AppWindow, db_path: &str, filter: &str) {
    let ends = open_thread_db(db_path)
        .and_then(|db| net::list_line_ends(&db, filter, 150))
        .unwrap_or_default();
    let picks: Vec<InsightPick> = ends
        .iter()
        .map(|l| InsightPick {
            text: ss(l.line_title.clone()),
            sub: ss(format!("{} · {}", l.course_title, l.side)),
            id: ss(""),
        })
        .collect();
    LINES.with(|x| *x.borrow_mut() = ends);
    app.global::<InsightsBridge>()
        .set_line_ends(slint::ModelRc::from(Rc::new(slint::VecModel::from(picks))));
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let bridge = app.global::<InsightsBridge>();
    let db_path = ctx.db_path.clone();

    // Course picker + saved settings.
    {
        let st = lock_state(&ctx.state);
        let mut names = vec!["All courses".to_string()];
        let mut ids = vec![String::new()];
        for c in st.db.get_courses().unwrap_or_default() {
            names.push(format!("{} ({})", c.title, c.side));
            ids.push(c.id);
        }
        COURSE_IDS.with(|c| *c.borrow_mut() = ids);
        bridge.set_course_names(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            names
                .into_iter()
                .map(slint::SharedString::from)
                .collect::<Vec<_>>(),
        ))));
        let get = |k: &str| {
            st.db
                .get_setting(k)
                .ok()
                .flatten()
                .filter(|v| !v.trim().is_empty())
        };
        if let Some(v) = get(net::SETTING_MIN_PCT) {
            bridge.set_min_pct(ss(v));
        }
        if let Some(v) = get(net::SETTING_MAX_REQUESTS) {
            bridge.set_max_requests(ss(v));
        }
        if let Some(v) = get(net::SETTING_RATING) {
            bridge.set_rating(ss(v));
        }
    }

    // Run / cancel gap finder.
    {
        let weak = app.as_weak();
        let db_path = db_path.clone();
        let state = ctx.state.clone();
        bridge.on_run_gaps(move || {
            let Some(app) = weak.upgrade() else { return };
            let b = app.global::<InsightsBridge>();
            if b.get_busy() {
                return;
            }
            let side = b.get_gap_side().to_string();
            let course_idx = b.get_course_index().max(0) as usize;
            let course_id = COURSE_IDS
                .with(|c| c.borrow().get(course_idx).cloned())
                .filter(|s| !s.is_empty());
            let min_pct: f64 = b.get_min_pct().trim().parse::<f64>().unwrap_or(5.0).clamp(1.0, 50.0);
            let max_req: u32 = b.get_max_requests().trim().parse().unwrap_or(200).clamp(1, 2000);
            let manual: Option<i32> = b.get_rating().trim().parse().ok();
            let username = lock_state(&state)
                .db
                .get_setting("lichess_username")
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| std::env::var("LICHESS_USERNAME").ok())
                .unwrap_or_default();
            CANCEL.store(false, Ordering::SeqCst);
            b.set_busy(true);
            b.set_status(ss("Resolving your rating..."));
            GAPS.with(|g| g.borrow_mut().clear());
            render_gaps(&app);
            let weak = weak.clone();
            let db_path = db_path.clone();
            std::thread::spawn(move || {
                let res = open_thread_db(&db_path).and_then(|mut db| {
                    let _ = db.set_setting(net::SETTING_MIN_PCT, &min_pct.to_string());
                    let _ = db.set_setting(net::SETTING_MAX_REQUESTS, &max_req.to_string());
                    let _ = db.set_setting(
                        net::SETTING_RATING,
                        &manual.map(|m| m.to_string()).unwrap_or_default(),
                    );
                    let tok = token();
                    let info = net::resolve_rating(&db, &tok, &username, manual, &CANCEL);
                    let ratings = insights::rating_buckets(info.rating);
                    let range = insights::bucket_label(&ratings);
                    let w = weak.clone();
                    let info_text = format!(
                        "Rating {} ({}) · comparing against {} players · blitz, rapid, classical",
                        info.rating, info.source, range
                    );
                    let _ = w.upgrade_in_event_loop(move |app| {
                        app.global::<InsightsBridge>().set_rating_info(ss(info_text));
                    });
                    let opts = net::GapOptions {
                        side: side.clone(),
                        course_id,
                        min_move_pct: min_pct,
                        max_requests: max_req,
                        ratings,
                        token: tok,
                    };
                    let w = weak.clone();
                    net::run_gap_finder(&db, &opts, &CANCEL, &mut |p| {
                        let text = format!(
                            "Scanning... {} positions checked, {} gaps found, {}/{} network requests",
                            p.positions_queried, p.gaps_found, p.requests, max_req
                        );
                        let _ = w.upgrade_in_event_loop(move |app| {
                            app.global::<InsightsBridge>().set_status(ss(text));
                        });
                        !CANCEL.load(Ordering::SeqCst)
                    })
                });
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let b = app.global::<InsightsBridge>();
                    b.set_busy(false);
                    match res {
                        Ok(run) => {
                            let r = &run.report;
                            let mut note = format!(
                                "{} gaps · {} positions · {} network requests",
                                r.gaps.len(),
                                r.positions_queried,
                                r.requests
                            );
                            if r.cancelled {
                                note.push_str(" · cancelled");
                            } else if r.truncated {
                                note.push_str(" · stopped at the request limit (cached positions are free on re-run)");
                            }
                            if let Some(e) = &r.error {
                                note.push_str(&format!(" · error: {e}"));
                            }
                            let entries: Vec<GapEntry> = r
                                .gaps
                                .iter()
                                .take(100)
                                .map(|g| GapEntry {
                                    seen: run.reach.get(&g.fen).copied().unwrap_or(0),
                                    gap: g.clone(),
                                    side: side.clone(),
                                    range: run.range_label.clone(),
                                    games: run.games_total,
                                    engine: None,
                                    added: false,
                                })
                                .collect();
                            GAPS.with(|g| *g.borrow_mut() = entries);
                            render_gaps(&app);
                            b.set_status(ss(note));
                        }
                        Err(e) => b.set_status(ss(format!("Gap finder failed: {e}"))),
                    }
                });
            });
        });
    }
    bridge.on_cancel_gaps(|| CANCEL.store(true, Ordering::SeqCst));

    // Engine move for a gap.
    {
        let weak = app.as_weak();
        let db_path = db_path.clone();
        let state = ctx.state.clone();
        bridge.on_engine_move(move |idx| {
            let Some(gap) = GAPS.with(|g| g.borrow().get(idx as usize).map(|e| e.gap.clone()))
            else {
                return;
            };
            let sf = lock_state(&state).stockfish_path.clone();
            if let Some(app) = weak.upgrade() {
                app.global::<InsightsBridge>()
                    .set_status(ss("Asking Stockfish..."));
            }
            let (weak, db_path) = (weak.clone(), db_path.clone());
            std::thread::spawn(move || {
                let res = ForgeService::open_existing(&db_path, Some(&sf))
                    .and_then(|svc| net::engine_reply(&svc, &gap, 14));
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let b = app.global::<InsightsBridge>();
                    match res {
                        Ok(m) => {
                            GAPS.with(|g| {
                                if let Some(e) = g.borrow_mut().get_mut(idx as usize) {
                                    e.engine = Some(m);
                                }
                            });
                            render_gaps(&app);
                            b.set_status(ss("Engine move ready"));
                        }
                        Err(e) => b.set_status(ss(format!("Engine unavailable: {e}"))),
                    }
                });
            });
        });
    }

    // Add gap (opponent move + engine answer) to the repertoire.
    {
        let weak = app.as_weak();
        let db_path = db_path.clone();
        let state = ctx.state.clone();
        let refresh = ctx.refresh_data.clone();
        bridge.on_add_gap(move |idx| {
            let Some((gap, side, engine)) = GAPS.with(|g| {
                g.borrow()
                    .get(idx as usize)
                    .map(|e| (e.gap.clone(), e.side.clone(), e.engine.clone()))
            }) else {
                return;
            };
            let sf = lock_state(&state).stockfish_path.clone();
            if let Some(app) = weak.upgrade() {
                app.global::<InsightsBridge>()
                    .set_status(ss("Adding to repertoire..."));
            }
            let (weak, db_path, refresh) = (weak.clone(), db_path.clone(), refresh.clone());
            std::thread::spawn(move || {
                let res = ForgeService::open_existing(&db_path, Some(&sf)).and_then(|mut svc| {
                    let answer = match engine {
                        Some(m) => Some(m),
                        None => net::engine_reply(&svc, &gap, 14).ok(),
                    };
                    let n = net::add_gap_to_repertoire(
                        &mut svc,
                        &gap,
                        &side,
                        answer.as_ref().map(|m| m.uci.as_str()),
                    )?;
                    Ok((n, answer))
                });
                let ok = res.is_ok();
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let b = app.global::<InsightsBridge>();
                    match res {
                        Ok((n, answer)) => {
                            GAPS.with(|g| {
                                if let Some(e) = g.borrow_mut().get_mut(idx as usize) {
                                    e.added = true;
                                    e.engine = answer.clone().or(e.engine.take());
                                }
                            });
                            render_gaps(&app);
                            b.set_status(ss(format!(
                                "Added {} new move(s) to the repertoire{}",
                                n,
                                if answer.is_none() {
                                    " (no engine answer available)"
                                } else {
                                    ""
                                }
                            )));
                        }
                        Err(e) => b.set_status(ss(format!("Add failed: {e}"))),
                    }
                });
                if ok {
                    refresh();
                }
            });
        });
    }

    // Results by line.
    {
        let weak = app.as_weak();
        let db_path = db_path.clone();
        bridge.on_refresh_results(move || {
            let (weak, db_path) = (weak.clone(), db_path.clone());
            std::thread::spawn(move || {
                let res = open_thread_db(&db_path).and_then(|db| net::compute_line_results(&db));
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let b = app.global::<InsightsBridge>();
                    match res {
                        Ok(r) => {
                            let rows = result_rows(&r.groups);
                            b.set_result_summary(ss(format!(
                                "{} games, {} line groups{}. Click a game to open it in Game Review.",
                                r.games_total,
                                r.groups.len(),
                                if r.games_without_side > 0 {
                                    format!(" ({} games skipped: could not tell which side you played)", r.games_without_side)
                                } else {
                                    String::new()
                                }
                            )));
                            b.set_result_rows(slint::ModelRc::from(Rc::new(slint::VecModel::from(rows))));
                        }
                        Err(e) => b.set_result_summary(ss(format!("Failed: {e}"))),
                    }
                });
            });
        });
    }
    {
        let weak = app.as_weak();
        bridge.on_open_game(move |id| {
            if let Some(app) = weak.upgrade() {
                app.set_active_screen(ss("review"));
                app.invoke_select_game(id);
            }
        });
    }

    // Model games.
    {
        let weak = app.as_weak();
        let db_path = db_path.clone();
        bridge.on_filter_lines(move |f| {
            if let Some(app) = weak.upgrade() {
                refresh_lines(&app, &db_path, f.as_str());
            }
        });
    }
    {
        let weak = app.as_weak();
        let db_path = db_path.clone();
        bridge.on_pick_line(move |idx| {
            let Some(line) = LINES.with(|l| l.borrow().get(idx as usize).cloned()) else {
                return;
            };
            if let Some(app) = weak.upgrade() {
                let b = app.global::<InsightsBridge>();
                b.set_master_title(ss(format!(
                    "Masters games: {} › {}",
                    line.course_title, line.line_title
                )));
                b.set_status(ss("Loading masters games..."));
            }
            let (weak, db_path) = (weak.clone(), db_path.clone());
            std::thread::spawn(move || {
                let res = open_thread_db(&db_path)
                    .and_then(|db| net::masters_games(&db, &token(), &line.fen, &CANCEL));
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let b = app.global::<InsightsBridge>();
                    match res {
                        Ok(rows) => {
                            b.set_status(ss(if rows.is_empty() {
                                "No masters games at this position".to_string()
                            } else {
                                format!(
                                    "{} masters games. Click one to open it in Game Review.",
                                    rows.len()
                                )
                            }));
                            b.set_master_games(slint::ModelRc::from(Rc::new(
                                slint::VecModel::from(master_rows(&rows)),
                            )));
                        }
                        Err(e) => b.set_status(ss(format!("Masters lookup failed: {e}"))),
                    }
                });
            });
        });
    }
    {
        let weak = app.as_weak();
        let db_path = db_path.clone();
        let refresh = ctx.refresh_data.clone();
        bridge.on_open_master(move |id| {
            if let Some(app) = weak.upgrade() {
                app.global::<InsightsBridge>()
                    .set_status(ss("Importing game..."));
            }
            let (weak, db_path, refresh, id) = (
                weak.clone(),
                db_path.clone(),
                refresh.clone(),
                id.to_string(),
            );
            std::thread::spawn(move || {
                let res = ForgeService::open_existing(&db_path, Some(""))
                    .and_then(|mut svc| net::import_master_game(&mut svc, &token(), &id, &CANCEL));
                if res.is_ok() {
                    refresh();
                }
                let _ = weak.upgrade_in_event_loop(move |app| match res {
                    Ok(game_id) => {
                        app.global::<InsightsBridge>().set_status(ss("Imported."));
                        app.set_active_screen(ss("review"));
                        app.invoke_select_game(ss(game_id));
                    }
                    Err(e) => app
                        .global::<InsightsBridge>()
                        .set_status(ss(format!("Import failed: {e}"))),
                });
            });
        });
    }
    refresh_lines(app, &db_path, "");
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::insights::GameRow;

    #[test]
    fn deviation_text_names_who_left_and_where() {
        let mut r = GameRow {
            game_id: "g".into(),
            opponent: "x".into(),
            side: "White".into(),
            result: "1-0".into(),
            score: Some(1.0),
            accuracy: None,
            matched_plies: 6,
            deviator: Deviator::Opponent,
            deviation_label: Some("4...a6".into()),
        };
        assert_eq!(
            deviation_text(&r),
            "Opponent left the repertoire at 4...a6 (after 6 plies)"
        );
        r.deviator = Deviator::You;
        assert!(deviation_text(&r).starts_with("You left"));
    }
}
