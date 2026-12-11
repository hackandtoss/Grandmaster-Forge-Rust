//! Live MultiPV analysis glue (Game Review + Builder) and review sidelines.
//!
//! One shared `AnalysisWorker` is spawned lazily. Controllers that change a
//! position call the `pub(crate)` notifiers below; those only queue work on the
//! Slint event loop, so they are safe to call while `AppState` is locked and
//! never re-enter a Slint callback. All state here is touched on the UI thread
//! only (thread-locals).

#[path = "explorer_ctrl.rs"]
mod explorer_ctrl;

use crate::analysis_worker::{AnalysisWorker, LiveSnapshot};
use crate::builder_ctrl::stage_builder_move;
use crate::state::*;
use crate::util::*;
use crate::*;
use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Position};
use slint::Model;
use std::cell::RefCell;
use std::rc::Rc;

const MULTIPV: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Driver {
    None,
    Review,
    Builder,
}

struct Sideline {
    start_fen: String,
    chess: Chess,
    ucis: Vec<String>,
    pending_promo: Option<(String, String)>,
}

struct LiveState {
    worker: Option<(AnalysisWorker, String)>,
    requested_fen: String,
    driver: Driver,
    sideline: Option<Sideline>,
}

thread_local! {
    static LIVE: RefCell<LiveState> = const { RefCell::new(LiveState {
        worker: None,
        requested_fen: String::new(),
        driver: Driver::None,
        sideline: None,
    }) };
    static CTX: RefCell<Option<(AppCtx, slint::Weak<AppWindow>)>> = const { RefCell::new(None) };
}

/// Stop the live-analysis worker without waiting for it (app exit).
pub(crate) fn shutdown() {
    if let Some((worker, _)) = LIVE.with(|l| l.borrow_mut().worker.take()) {
        worker.detach();
    }
}

// ---------------------------------------------------------------- pure helpers

pub(crate) fn fen_of(pos: &Chess) -> String {
    Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string()
}

fn parse_chess(fen: &str) -> Option<Chess> {
    let parsed: Fen = fen.parse().ok()?;
    parsed.into_position(CastlingMode::Standard).ok()
}

/// A snapshot is stale when it is not for the fen currently requested.
pub(crate) fn is_stale(requested_fen: &str, snapshot_fen: &str) -> bool {
    requested_fen.is_empty() || requested_fen != snapshot_fen
}

pub(crate) fn snapshot_entries(snap: &LiveSnapshot) -> Vec<LiveLineEntry> {
    snap.lines
        .iter()
        .map(|l| LiveLineEntry {
            rank: l.rank as i32,
            score: slint::SharedString::from(l.score_text.as_str()),
            line: slint::SharedString::from(l.san_line.as_str()),
            first_uci: slint::SharedString::from(l.first_uci.as_str()),
            white_better: l.cp_white.is_some_and(|c| c > 0) || l.mate_white.is_some_and(|m| m > 0),
        })
        .collect()
}

pub(crate) fn live_status_text(snap: &LiveSnapshot) -> String {
    let mut s = format!("depth {} · {}", snap.depth, snap.engine_name);
    if snap.engine_name.to_ascii_lowercase().contains("mock") {
        s.push_str(" (placeholder evaluations)");
    }
    s
}

/// Numbered SAN for `ucis` played from `start_fen` ("1. e4 e5 2. Nf3", "12... Qd7").
pub(crate) fn sideline_san_text(start_fen: &str, ucis: &[String]) -> String {
    let Some(mut pos) = parse_chess(start_fen) else {
        return String::new();
    };
    let mut number = pos.fullmoves().get();
    let mut out = String::new();
    for (i, token) in ucis.iter().enumerate() {
        let Some(mv) = token.parse::<Uci>().ok().and_then(|u| u.to_move(&pos).ok()) else {
            break;
        };
        let white = pos.turn() == Color::White;
        let san = SanPlus::from_move_and_play_unchecked(&mut pos, &mv);
        if !out.is_empty() {
            out.push(' ');
        }
        if white {
            out.push_str(&format!("{number}. {san}"));
        } else {
            if i == 0 {
                out.push_str(&format!("{number}... "));
            }
            out.push_str(&san.to_string());
            number += 1;
        }
    }
    out
}

/// FEN of the game position at move cursor `idx` (-1 = start position).
pub(crate) fn game_fen_at(app: &AppWindow, idx: i32) -> String {
    if idx < 0 {
        return app.get_selected_game_start_fen().to_string();
    }
    app.get_selected_game_fens()
        .row_data(idx as usize)
        .map(|s| s.to_string())
        .unwrap_or_else(|| app.get_selected_game_start_fen().to_string())
}

// ------------------------------------------------------------------ plumbing

fn with_app(f: impl FnOnce(&AppWindow)) {
    let weak = CTX.with(|c| c.borrow().as_ref().map(|(_, w)| w.clone()));
    if let Some(app) = weak.and_then(|w| w.upgrade()) {
        f(&app);
    }
}

fn empty_lines() -> slint::ModelRc<LiveLineEntry> {
    slint::ModelRc::from(Rc::new(slint::VecModel::from(Vec::<LiveLineEntry>::new())))
}

fn spawn_worker(path: &str, weak: slint::Weak<AppWindow>) -> AnalysisWorker {
    let w_update = weak.clone();
    AnalysisWorker::spawn(
        path.to_string(),
        MULTIPV,
        move |snap| {
            let _ = w_update.upgrade_in_event_loop(move |app| apply_snapshot(&app, snap));
        },
        move |err| {
            let _ = weak.upgrade_in_event_loop(move |app| apply_error(&app, &err));
        },
    )
}

fn apply_snapshot(app: &AppWindow, snap: LiveSnapshot) {
    let stale = LIVE.with(|l| {
        let l = l.borrow();
        l.driver == Driver::None || is_stale(&l.requested_fen, &snap.fen)
    });
    if stale {
        return;
    }
    app.set_live_lines(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        snapshot_entries(&snap),
    ))));
    app.set_live_status(slint::SharedString::from(live_status_text(&snap)));
}

fn apply_error(app: &AppWindow, err: &str) {
    if LIVE.with(|l| l.borrow().driver == Driver::None) {
        return;
    }
    app.set_live_status(slint::SharedString::from(format!("Engine error: {err}")));
}

/// Point the shared worker at `fen` on behalf of `driver` (latest request wins).
fn request_analysis(app: &AppWindow, driver: Driver, fen: String) {
    let Some((ctx, weak)) = CTX.with(|c| c.borrow().clone()) else {
        return;
    };
    let path = lock_state(&ctx.state).stockfish_path.clone();
    LIVE.with(|l| {
        let mut l = l.borrow_mut();
        l.driver = driver;
        l.requested_fen = fen.clone();
        let respawn = l.worker.as_ref().is_none_or(|(_, p)| *p != path);
        if respawn {
            // Dropping a worker joins its thread (engine stop/quit); do that off the UI thread.
            if let Some(old) = l.worker.take() {
                std::thread::spawn(move || drop(old));
            }
            l.worker = Some((spawn_worker(&path, weak), path.clone()));
        }
        if let Some((w, _)) = &l.worker {
            w.set_position(&fen);
        }
    });
    app.set_live_lines(empty_lines());
    app.set_live_status(slint::SharedString::from("Analyzing…"));
}

fn pause_and_clear(app: &AppWindow) {
    LIVE.with(|l| {
        let mut l = l.borrow_mut();
        l.driver = Driver::None;
        l.requested_fen.clear();
        if let Some((w, _)) = &l.worker {
            w.pause();
        }
    });
    app.set_live_lines(empty_lines());
    app.set_live_status(slint::SharedString::default());
}

fn current_driver() -> Driver {
    LIVE.with(|l| l.borrow().driver)
}

// ------------------------------------------------------------------ notifiers

/// The review position changed (cursor move, new game, retry position). Exits any
/// sideline and, if review analysis is on, re-points the engine. Deferred.
pub(crate) fn review_cursor_changed(fen: String) {
    let _ = slint::invoke_from_event_loop(move || {
        with_app(|app| {
            clear_sideline_state(app);
            if app.get_review_explore_enabled() {
                request_analysis(app, Driver::Review, fen);
            }
        });
    });
}

/// The builder position/side changed: refresh the explorer and (if on) analysis. Deferred.
pub(crate) fn builder_changed(fen: String) {
    let _ = slint::invoke_from_event_loop(move || {
        let Some((ctx, weak)) = CTX.with(|c| c.borrow().clone()) else {
            return;
        };
        let color = lock_state(&ctx.state).builder_color.clone();
        explorer_ctrl::refresh(ctx.db_path.clone(), weak, fen.clone(), color);
        with_app(|app| {
            if app.get_builder_explore_enabled() {
                request_analysis(app, Driver::Builder, fen);
            }
        });
    });
}

// ------------------------------------------------------------------ sidelines

fn clear_sideline_state(app: &AppWindow) {
    LIVE.with(|l| l.borrow_mut().sideline = None);
    app.set_review_in_sideline(false);
    app.set_review_sideline_text(slint::SharedString::default());
}

fn exit_sideline(app: &AppWindow) {
    let had = LIVE.with(|l| {
        l.borrow()
            .sideline
            .as_ref()
            .is_some_and(|s| !s.ucis.is_empty())
    });
    clear_sideline_state(app);
    if had {
        // Restores the game position + highlights and (via the notifier) the analysis.
        app.invoke_select_game_move(app.get_selected_move_index());
    }
}

fn ensure_sideline(app: &AppWindow) -> bool {
    if LIVE.with(|l| l.borrow().sideline.is_some()) {
        return true;
    }
    if app.get_selected_game_id().is_empty() {
        return false;
    }
    let fen = game_fen_at(app, app.get_selected_move_index());
    let Some(chess) = parse_chess(&fen) else {
        return false;
    };
    LIVE.with(|l| {
        l.borrow_mut().sideline = Some(Sideline {
            start_fen: fen,
            chess,
            ucis: Vec::new(),
            pending_promo: None,
        });
    });
    true
}

fn sideline_allowed(app: &AppWindow) -> bool {
    app.get_review_explore_enabled() && !app.get_retry_mistake_active()
}

fn clear_review_selection(app: &AppWindow) {
    app.set_review_selected_square(-1);
    app.set_review_legal_targets(empty_legal_targets());
}

/// Board click on the review board when NOT in retry mode (sideline move entry).
pub(crate) fn sideline_click(app: &AppWindow, idx: i32) {
    if !sideline_allowed(app) || !ensure_sideline(app) {
        return;
    }
    let chess = LIVE.with(|l| {
        l.borrow()
            .sideline
            .as_ref()
            .filter(|s| s.pending_promo.is_none())
            .map(|s| s.chess.clone())
    });
    let Some(chess) = chess else {
        return;
    };
    let sel = app.get_review_selected_square();
    let select = |i: i32| {
        app.set_review_selected_square(i);
        app.set_review_legal_targets(legal_targets_model(&chess, i));
    };
    if sel == -1 {
        if square_has_mover_piece(&chess, idx as usize) {
            select(idx);
        }
        return;
    }
    if sel == idx {
        clear_review_selection(app);
        return;
    }
    if square_has_mover_piece(&chess, idx as usize) {
        select(idx);
        return;
    }
    clear_review_selection(app);
    let from_sq = index_to_square(sel as usize);
    let to_sq = index_to_square(idx as usize);
    if needs_promotion_choice(&chess, &from_sq, &to_sq) {
        let is_white = chess.turn() == Color::White;
        LIVE.with(|l| {
            if let Some(s) = l.borrow_mut().sideline.as_mut() {
                s.pending_promo = Some((from_sq, to_sq));
            }
        });
        app.set_promotion_is_white(is_white);
        app.set_review_promotion_open(true);
        return;
    }
    play_sideline_move(app, &format!("{from_sq}{to_sq}"));
}

/// Promotion piece picked on the review board when NOT in retry mode.
pub(crate) fn sideline_choose_promotion(app: &AppWindow, piece: &str) {
    app.set_review_promotion_open(false);
    let pending = LIVE.with(|l| {
        l.borrow_mut()
            .sideline
            .as_mut()
            .and_then(|s| s.pending_promo.take())
    });
    let Some((from_sq, to_sq)) = pending else {
        return;
    };
    if piece.is_empty() {
        return;
    }
    play_sideline_move(app, &format!("{from_sq}{to_sq}{piece}"));
}

fn play_sideline_move(app: &AppWindow, uci_try: &str) -> bool {
    let Some(mut sl) = LIVE.with(|l| l.borrow_mut().sideline.take()) else {
        return false;
    };
    let mv = uci_try
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(&sl.chess).ok());
    let Some(m) = mv else {
        illegal_feedback();
        LIVE.with(|l| l.borrow_mut().sideline = Some(sl));
        return false;
    };
    // A move arriving by any route (e.g. a live-line click while the promotion
    // overlay is open) supersedes a pending promotion choice.
    sl.pending_promo = None;
    let played = Uci::from_move(&m, CastlingMode::Standard).to_string();
    let (lf, lt) = move_feedback(&sl.chess, &played);
    sl.chess.play_unchecked(&m);
    sl.ucis.push(played);
    let fen = fen_of(&sl.chess);
    let text = sideline_san_text(&sl.start_fen, &sl.ucis);
    LIVE.with(|l| l.borrow_mut().sideline = Some(sl));

    app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        fen_to_pieces(&fen),
    ))));
    sync_review_captured_pieces(app, &fen);
    app.set_review_last_move_from(lf);
    app.set_review_last_move_to(lt);
    clear_review_selection(app);
    app.set_review_promotion_open(false);
    app.set_review_best_arrow(slint::SharedString::default());
    app.set_review_played_arrow(slint::SharedString::default());
    app.set_review_in_sideline(true);
    app.set_review_sideline_text(slint::SharedString::from(text));
    if app.get_review_explore_enabled() {
        request_analysis(app, Driver::Review, fen);
    }
    true
}

// -------------------------------------------------------------------- toggles

/// Leaving the screen that drives live analysis switches its toggle off, which
/// pauses the engine instead of letting it burn CPU behind other screens.
pub(crate) fn screen_changed(app: &AppWindow, screen: &str) {
    let Some((ctx, _)) = CTX.with(|c| c.borrow().clone()) else {
        return;
    };
    if screen != "review" && app.get_review_explore_enabled() {
        on_review_toggled(app, &ctx, false);
    }
    if screen != "builder" && app.get_builder_explore_enabled() {
        on_builder_toggled(app, &ctx, false);
    }
}

fn review_position_fen(app: &AppWindow, ctx: &AppCtx) -> Option<String> {
    if let Some(fen) = LIVE.with(|l| l.borrow().sideline.as_ref().map(|s| fen_of(&s.chess))) {
        return Some(fen);
    }
    if app.get_selected_game_id().is_empty() {
        return None;
    }
    if app.get_retry_mistake_active() {
        return Some(fen_of(&lock_state(&ctx.state).review_retry_chess));
    }
    Some(game_fen_at(app, app.get_selected_move_index()))
}

fn on_review_toggled(app: &AppWindow, ctx: &AppCtx, on: bool) {
    app.set_review_explore_enabled(on);
    if on {
        app.set_builder_explore_enabled(false);
        match review_position_fen(app, ctx) {
            Some(fen) => request_analysis(app, Driver::Review, fen),
            None => {
                pause_and_clear(app);
                app.set_live_status(slint::SharedString::from("Select a game to analyze."));
            }
        }
    } else {
        if current_driver() == Driver::Review {
            pause_and_clear(app);
        }
        exit_sideline(app);
    }
}

fn on_builder_toggled(app: &AppWindow, ctx: &AppCtx, on: bool) {
    app.set_builder_explore_enabled(on);
    if on {
        if app.get_review_explore_enabled() {
            app.set_review_explore_enabled(false);
            exit_sideline(app);
        }
        let fen = fen_of(&lock_state(&ctx.state).builder_chess);
        request_analysis(app, Driver::Builder, fen);
    } else if current_driver() == Driver::Builder {
        pause_and_clear(app);
    }
}

fn on_line_clicked(app: &AppWindow, ctx: &AppCtx, uci: &str) {
    match current_driver() {
        Driver::Review => {
            if sideline_allowed(app) && ensure_sideline(app) {
                play_sideline_move(app, uci);
            }
        }
        Driver::Builder => stage_builder_move(&ctx.state, app, uci),
        Driver::None => {}
    }
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let app_weak = app.as_weak();
    CTX.with(|c| *c.borrow_mut() = Some((ctx.clone(), app_weak.clone())));

    {
        let (ctx, w) = (ctx.clone(), app_weak.clone());
        app.on_review_explore_toggled(move |on| {
            if let Some(app) = w.upgrade() {
                on_review_toggled(&app, &ctx, on);
            }
        });
    }
    {
        let (ctx, w) = (ctx.clone(), app_weak.clone());
        app.on_builder_explore_toggled(move |on| {
            if let Some(app) = w.upgrade() {
                on_builder_toggled(&app, &ctx, on);
            }
        });
    }
    {
        let (ctx, w) = (ctx.clone(), app_weak.clone());
        app.on_live_line_clicked(move |uci| {
            if let Some(app) = w.upgrade() {
                on_line_clicked(&app, &ctx, uci.as_str());
            }
        });
    }
    {
        let w = app_weak.clone();
        app.on_review_sideline_reset(move || {
            if let Some(app) = w.upgrade() {
                exit_sideline(&app);
            }
        });
    }
    {
        let (ctx, w) = (ctx.clone(), app_weak.clone());
        app.on_explorer_play_move(move |uci| {
            if let Some(app) = w.upgrade() {
                stage_builder_move(&ctx.state, &app, uci.as_str());
            }
        });
    }
    {
        let (ctx, w) = (ctx.clone(), app_weak.clone());
        app.on_explorer_adopt_move(move |uci| {
            if let Some(app) = w.upgrade() {
                explorer_ctrl::adopt_move(&ctx, &w, &app, uci.to_string());
            }
        });
    }

    // Populate the explorer for the initial builder position.
    builder_changed(fen_of(&lock_state(&ctx.state).builder_chess));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_worker::LiveLine;

    const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    fn line(rank: u32, cp: Option<i32>, mate: Option<i32>) -> LiveLine {
        LiveLine {
            rank,
            score_text: "x".into(),
            cp_white: cp,
            mate_white: mate,
            san_line: "1. e4".into(),
            first_uci: "e2e4".into(),
        }
    }

    fn snap(engine: &str) -> LiveSnapshot {
        LiveSnapshot {
            fen: START_FEN.into(),
            depth: 14,
            lines: vec![
                line(1, Some(35), None),
                line(2, Some(-20), None),
                line(3, None, Some(-2)),
                line(4, None, Some(3)),
                line(5, Some(0), None),
            ],
            engine_name: engine.into(),
        }
    }

    #[test]
    fn snapshot_maps_white_better_from_cp_and_mate() {
        let e = snapshot_entries(&snap("Stockfish 17"));
        let better: Vec<bool> = e.iter().map(|l| l.white_better).collect();
        assert_eq!(better, vec![true, false, false, true, false]);
        assert_eq!(e[0].rank, 1);
        assert_eq!(e[0].first_uci.as_str(), "e2e4");
        assert_eq!(e[0].line.as_str(), "1. e4");
    }

    #[test]
    fn status_text_notes_mock_engine() {
        assert_eq!(
            live_status_text(&snap("Stockfish 17")),
            "depth 14 · Stockfish 17"
        );
        assert!(live_status_text(&snap("MockStockfish")).contains("placeholder"));
    }

    #[test]
    fn stale_guard_drops_other_or_cleared_fens() {
        assert!(!is_stale("a", "a"));
        assert!(is_stale("a", "b"));
        assert!(is_stale("", ""));
    }

    #[test]
    fn sideline_text_numbers_moves_from_start() {
        let u = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            sideline_san_text(START_FEN, &u(&["e2e4", "e7e5", "g1f3"])),
            "1. e4 e5 2. Nf3"
        );
        assert_eq!(sideline_san_text(START_FEN, &[]), "");
    }

    #[test]
    fn sideline_text_black_to_move_uses_ellipsis() {
        let fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        let u = vec!["e7e5".to_string(), "g1f3".to_string(), "b8c6".to_string()];
        assert_eq!(sideline_san_text(fen, &u), "1... e5 2. Nf3 Nc6");
    }

    #[test]
    fn sideline_text_stops_at_illegal_move() {
        let u = vec!["e2e4".to_string(), "e2e4".to_string()];
        assert_eq!(sideline_san_text(START_FEN, &u), "1. e4");
    }
}
