use crate::puzzle_status::{
    attempt_summary, fetch_label, fsrs_status_text, pick_reason_text, session_text, take_attempt,
    theme_button_label, theme_rows, PendingAttempt,
};
use crate::state::*;
use crate::util::*;
use crate::*;
use db_manager::{PuzzleRecord, SqliteStore};
use forge_core::puzzle_sched::PuzzleFilter;
use forge_core::puzzle_themes::{lichess_difficulty, theme_counts, theme_name, themes_display};
use forge_core::service::{side_to_move_label, ForgeService};
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Position};
use std::rc::Rc;
use std::sync::atomic::Ordering;

/// Built-in starter tactics so the Puzzle Trainer has content before any
/// external puzzle import exists. FEN is the position to solve (solver to
/// move); `solution_uci` is the full line from the solver's side, alternating
/// solver moves and scripted opponent replies.
pub(crate) fn starter_puzzles() -> Vec<PuzzleRecord> {
    let puzzle = |id: &str, fen: &str, solution: &str, theme: &str, difficulty: i32| PuzzleRecord {
        id: id.to_string(),
        fen: fen.to_string(),
        solution_uci: solution.to_string(),
        theme: theme.to_string(),
        difficulty,
    };
    vec![
        puzzle(
            "seed_scholars_mate",
            "r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4",
            "h5f7",
            "mateIn1",
            600,
        ),
        puzzle(
            "seed_back_rank",
            "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1",
            "d1d8",
            "backRankMate,mateIn1",
            800,
        ),
        puzzle(
            "seed_smothered",
            "6rk/6pp/8/6N1/8/8/8/6K1 w - - 0 1",
            "g5f7",
            "smotheredMate,mateIn1",
            900,
        ),
        puzzle(
            "seed_anastasia",
            "r7/4N1pk/8/8/8/R7/5PPP/6K1 w - - 0 1",
            "a3h3",
            "anastasiaMate,mateIn1",
            1100,
        ),
        puzzle(
            "seed_philidor",
            "5r1k/6pp/7N/8/8/1Q6/5PP1/6K1 w - - 0 1",
            "b3g8 f8g8 h6f7",
            "smotheredMate,mateIn2",
            1200,
        ),
    ]
}

/// Convert a fetched Lichess puzzle into our stored convention: FEN is the
/// position to solve (solver to move, derived from the game PGN and
/// `initialPly`), `solution_uci` runs from the solver's side, themes are
/// comma-joined, and the Lichess rating maps to difficulty.
pub(crate) fn lichess_puzzle_to_record(
    fetched: &lichess_client::puzzles::LichessPuzzle,
) -> Result<PuzzleRecord, String> {
    if fetched.puzzle.solution.is_empty() {
        return Err("empty solution".to_string());
    }
    let fen = lichess_client::puzzles::puzzle_fen_from_pgn(
        &fetched.game.pgn,
        fetched.puzzle.initial_ply,
    )?;
    Ok(PuzzleRecord {
        id: format!("lichess_{}", fetched.puzzle.id),
        fen,
        solution_uci: fetched.puzzle.solution.join(" "),
        theme: fetched.puzzle.themes.join(","),
        difficulty: fetched.puzzle.rating,
    })
}

/// Store fetched Lichess puzzles; returns (newly saved, already stored, unreadable).
pub(crate) fn store_fetched_puzzles(
    db: &mut SqliteStore,
    fetched: &[lichess_client::puzzles::LichessPuzzle],
) -> (u32, u32, u32) {
    let (mut saved, mut known, mut skipped) = (0, 0, 0);
    for f in fetched {
        match lichess_puzzle_to_record(f) {
            Ok(record) => {
                if db.get_puzzle(&record.id).ok().flatten().is_some() {
                    known += 1;
                } else if let Err(e) = db.insert_puzzle(&record) {
                    eprintln!("puzzle fetch: failed to store {}: {e}", record.id);
                    skipped += 1;
                } else {
                    saved += 1;
                }
            }
            Err(e) => {
                eprintln!("puzzle fetch: cannot derive FEN for {}: {e}", f.puzzle.id);
                skipped += 1;
            }
        }
    }
    (saved, known, skipped)
}

/// "Move X of Y" counting only the solver's moves (even indices of the
/// solution line); `index` is the next expected solution index.
pub(crate) fn puzzle_progress_text(index: usize, total: usize) -> String {
    format!("Move {} of {}", index / 2 + 1, total.div_ceil(2))
}

/// Short-lived service over its own connection (no engine discovery: path is unused here).
fn open_service(db_path: &str) -> Result<ForgeService, String> {
    SqliteStore::new(db_path).map(|db| ForgeService::from_store(db, db_path, ""))
}

const SETTING_PUZZLE_LEVEL: &str = "puzzle_level";
const SETTING_PUZZLE_THEME: &str = "puzzle_theme";

/// The level/theme the user picked, as a scheduler filter.
fn current_filter(app: &AppWindow) -> PuzzleFilter {
    let theme = app.get_puzzle_theme().to_string();
    PuzzleFilter {
        level: app.get_puzzle_level().to_string(),
        theme: (!theme.trim().is_empty()).then_some(theme),
        max_difficulty: None,
        source: crate::own_puzzles_ctrl::source_filter(
            &app.global::<OwnPuzzlesBridge>().get_source(),
        ),
        missed_only: app.global::<PuzzleRunBridge>().get_missed_mode(),
    }
}

/// Refresh the theme picker (counts), its button, the fetch button and the rating pill.
pub(crate) fn refresh_puzzle_panel(app: &AppWindow, db_path: &str) {
    let Ok(svc) = open_service(db_path) else {
        return;
    };
    let all = svc.db.all_puzzle_themes().unwrap_or_default();
    let counts = theme_counts(all.iter().map(String::as_str));
    let total = all.len() as u32;
    crate::puzzle_library_ctrl::refresh_library_text(app, &svc.db);
    let theme = app.get_puzzle_theme().to_string();
    let level = app.get_puzzle_level().to_string();
    let rows: Vec<PuzzleThemeRow> = theme_rows(&counts, total)
        .into_iter()
        .map(|(key, label, count, header)| PuzzleThemeRow {
            key: key.into(),
            label: label.into(),
            count: count as i32,
            header,
        })
        .collect();
    app.set_puzzle_theme_rows(slint::ModelRc::from(Rc::new(slint::VecModel::from(rows))));
    app.set_puzzle_theme_label(theme_button_label(&theme, &counts, total).into());
    app.set_puzzle_fetch_label(fetch_label(&theme, &level).into());
    if let Ok(r) = svc.db.get_puzzle_rating("default_user") {
        app.set_puzzle_rating(r);
    }
    if let Ok(stats) = svc.puzzle_stats() {
        app.set_puzzle_fsrs_status(fsrs_status_text(&stats).into());
    }
    crate::puzzle_run::refresh_stats(app, &svc.db);
}

/// First outcome of the current puzzle, if it has not been recorded yet.
fn pending_attempt(st: &mut AppState, solved: bool) -> Option<PendingAttempt> {
    let id = st.puzzle_current.as_ref()?.id.clone();
    take_attempt(
        &mut st.puzzle_attempt_recorded,
        &id,
        solved,
        st.puzzle_started_at,
    )
}

/// Write one attempt (training_event + review_event + rating, one savepoint) on a
/// worker thread, then update the rating, session and FSRS lines and refresh the
/// dashboard. Call WITHOUT the AppState lock held.
///
/// The write and the stats it needs (every stored puzzle is replayed) used to run on
/// the UI thread before the board repainted, so the final or wrong move showed late.
/// If the write fails (e.g. the DB stayed busy past the timeout), the puzzle is
/// re-armed so its next outcome is recorded instead of lost.
pub(crate) fn commit_attempt(
    state: &Arc<Mutex<AppState>>,
    db_path: &str,
    app: &AppWindow,
    a: &PendingAttempt,
    refresh: &RefreshFn,
) {
    let state = state.clone();
    let db_path = db_path.to_string();
    let weak = app.as_weak();
    let a = a.clone();
    let refresh = refresh.clone();
    std::thread::spawn(move || {
        let result = open_service(&db_path).and_then(|mut svc| {
            let r = svc.record_puzzle_attempt(&a.puzzle_id, a.solved, a.elapsed_secs)?;
            Ok((r, svc.puzzle_stats().ok()))
        });
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            apply_attempt_result(&state, &app, &a, result);
            // After the opponent's reply has played: the dashboard refresh is heavy
            // and nothing on the puzzle board waits for it.
            slint::Timer::single_shot(std::time::Duration::from_millis(900), move || refresh());
        });
    });
}

fn apply_attempt_result(
    state: &Arc<Mutex<AppState>>,
    app: &AppWindow,
    a: &PendingAttempt,
    result: Result<
        (
            forge_core::service::PuzzleAttemptResult,
            Option<forge_core::service::PuzzleSchedulingStats>,
        ),
        String,
    >,
) {
    let still_on_it = |st: &AppState| {
        st.puzzle_current
            .as_ref()
            .is_some_and(|p| p.id == a.puzzle_id)
    };
    match result {
        Ok((r, stats)) => {
            let session = {
                let mut st = lock_state(state);
                st.puzzle_session.tried += 1;
                st.puzzle_session.solved += u32::from(a.solved);
                st.puzzle_session.rating_change += r.rating_delta;
                (st.puzzle_session, still_on_it(&st))
            };
            // The summary belongs to this puzzle's status line only.
            if session.1 {
                let status = app.get_puzzle_status();
                app.set_puzzle_status(slint::SharedString::from(format!(
                    "{status} {}",
                    attempt_summary(&r)
                )));
            }
            if let Some(stats) = stats {
                app.set_puzzle_fsrs_status(slint::SharedString::from(fsrs_status_text(&stats)));
            }
            app.set_puzzle_rating(r.new_puzzle_rating);
            app.set_puzzle_rating_delta(r.rating_delta);
            app.set_puzzle_session(session_text(&session.0).into());
        }
        Err(e) => {
            eprintln!("puzzle: failed to record attempt for {}: {e}", a.puzzle_id);
            let mut st = lock_state(state);
            if still_on_it(&st) {
                st.puzzle_attempt_recorded = false;
            }
        }
    }
}

/// Replay a puzzle's UCI solution from its FEN and render it as SAN.
/// Returns None if the FEN or any move does not replay legally.
pub(crate) fn solution_to_san(fen: &str, ucis: &[String]) -> Option<String> {
    let parsed: Fen = fen.parse().ok()?;
    let mut pos: Chess = parsed.into_position(CastlingMode::Standard).ok()?;
    let mut out: Vec<String> = Vec::with_capacity(ucis.len());
    for uci_str in ucis {
        let uci: Uci = uci_str.parse().ok()?;
        let m = uci.to_move(&pos).ok()?;
        out.push(San::from_move(&pos, &m).to_string());
        pos.play_unchecked(&m);
    }
    Some(out.join(" "))
}

/// Apply a solver move. Returns the attempt (first outcome only) the caller must
/// record after releasing the AppState lock.
pub(crate) fn handle_puzzle_move(
    st: &mut AppState,
    app: &AppWindow,
    uci_try: &str,
) -> Option<PendingAttempt> {
    let expected = st.puzzle_solution.get(st.puzzle_index).cloned()?;
    let mv = uci_try
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(&st.puzzle_chess).ok());
    let Some(m) = mv else {
        illegal_feedback();
        app.set_puzzle_status(slint::SharedString::from(
            "Illegal move — click one of your pieces, then its destination.",
        ));
        return None;
    };
    let played = Uci::from_move(&m, CastlingMode::Standard).to_string();
    let is_alt_mate = st.puzzle_index + 1 >= st.puzzle_solution.len()
        && st
            .puzzle_chess
            .clone()
            .play(&m)
            .is_ok_and(|next| next.is_checkmate());
    let mut attempt = None;
    if played != expected && !is_alt_mate {
        illegal_feedback();
        attempt = pending_attempt(st, false);
        st.puzzle_failed = true;
        let san = San::from_move(&st.puzzle_chess, &m).to_string();
        let (from_idx, to_idx) = move_feedback(&st.puzzle_chess, &played);
        let board_fen =
            |c: &Chess| Fen::from_position(c.clone(), shakmaty::EnPassantMode::Legal).to_string();
        let mut after = st.puzzle_chess.clone();
        after.play_unchecked(&m);
        crate::puzzle_run::on_wrong(
            app,
            from_idx,
            to_idx,
            fen_to_pieces(&board_fen(&after)),
            fen_to_pieces(&board_fen(&st.puzzle_chess)),
            (
                app.get_puzzle_last_move_from(),
                app.get_puzzle_last_move_to(),
            ),
        );
        app.set_puzzle_status(slint::SharedString::from(format!(
            "{san} is not it. Look at the board, then press Try again or Show Solution."
        )));
    } else {
        let (solver_from, solver_to) = move_feedback(&st.puzzle_chess, &played);
        let board_fen = |c: &Chess| {
            shakmaty::fen::Fen::from_position(c.clone(), shakmaty::EnPassantMode::Legal).to_string()
        };
        let solver_anim = crate::util::extract_move_anim(&st.puzzle_chess, &played);
        st.puzzle_chess.play_unchecked(&m);
        st.puzzle_index += 1;
        let after_solver = fen_to_pieces(&board_fen(&st.puzzle_chess));
        let mut reply_step = None;
        if let Some(reply) = st.puzzle_solution.get(st.puzzle_index).cloned() {
            let reply_move = reply
                .parse::<Uci>()
                .ok()
                .and_then(|u| u.to_move(&st.puzzle_chess).ok());
            let Some(rm) = reply_move else {
                app.set_puzzle_active(false);
                app.set_puzzle_status(slint::SharedString::from(format!(
                    "Puzzle data error: stored reply {reply} is not legal here."
                )));
                return None;
            };
            let reply_squares = move_feedback(&st.puzzle_chess, &reply);
            let reply_anim = crate::util::extract_move_anim(&st.puzzle_chess, &reply);
            st.puzzle_chess.play_unchecked(&rm);
            st.puzzle_index += 1;
            reply_step = Some(crate::puzzle_run::ReplyStep {
                pieces: fen_to_pieces(&board_fen(&st.puzzle_chess)),
                last: reply_squares,
                anim: reply_anim,
            });
        }
        // Your move glides in with a check on it; the reply follows a moment later.
        app.set_puzzle_last_move_from(solver_from);
        app.set_puzzle_last_move_to(solver_to);
        app.set_puzzle_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            after_solver,
        ))));
        if let Some(spec) = solver_anim {
            crate::util::start_puzzle_anim(app, spec);
        }
        crate::puzzle_run::on_correct(app, solver_to);
        if let Some(step) = reply_step {
            crate::puzzle_run::play_reply_later(app, step, solver_to);
        }
        if st.puzzle_index >= st.puzzle_solution.len() {
            app.set_puzzle_active(false);
            app.set_puzzle_progress(slint::SharedString::from(""));
            app.set_puzzle_status(slint::SharedString::from(
                "Press New Puzzle for the next one.",
            ));
            if !st.puzzle_failed {
                attempt = pending_attempt(st, true);
            }
        } else {
            app.set_puzzle_status(slint::SharedString::from(
                "Correct! Watch your opponent's reply, then find the next move.",
            ));
            app.set_puzzle_progress(slint::SharedString::from(puzzle_progress_text(
                st.puzzle_index,
                st.puzzle_solution.len(),
            )));
        }
    }
    attempt
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let db_path = ctx.db_path.clone();
    let app_weak = app.as_weak();
    let refresh_data = ctx.refresh_data.clone();

    // Restore the saved level/theme, then fill the picker and rating pill.
    {
        let st = lock_state(&state);
        if let Ok(Some(level)) = st.db.get_setting(SETTING_PUZZLE_LEVEL) {
            app.set_puzzle_level(level.into());
        }
        if let Ok(Some(theme)) = st.db.get_setting(SETTING_PUZZLE_THEME) {
            app.set_puzzle_theme(theme.into());
        }
    }
    refresh_puzzle_panel(app, &db_path);

    // "Retry missed puzzles": serve only puzzles not yet solved on the first try.
    {
        let app_weak = app_weak.clone();
        app.global::<PuzzleRunBridge>()
            .on_toggle_missed_mode(move || {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let b = app.global::<PuzzleRunBridge>();
                b.set_missed_mode(!b.get_missed_mode());
                app.invoke_load_puzzle();
            });
    }

    // Try again after a wrong move: the position comes back only when you ask.
    {
        let app_weak = app_weak.clone();
        app.global::<PuzzleRunBridge>().on_retry(move || {
            if let Some(app) = app_weak.upgrade() {
                crate::puzzle_run::retry(&app);
            }
        });
    }

    // Level / theme pickers: remember the choice, refresh labels, serve a matching puzzle.
    for (setting, is_level) in [(SETTING_PUZZLE_LEVEL, true), (SETTING_PUZZLE_THEME, false)] {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let handler = move |value: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if is_level {
                app.set_puzzle_level(value.clone());
            } else {
                app.set_puzzle_theme(value.clone());
            }
            if let Err(e) = lock_state(&state).db.set_setting(setting, value.as_str()) {
                eprintln!("puzzle: could not save {setting}: {e}");
            }
            refresh_puzzle_panel(&app, &db_path);
            app.invoke_load_puzzle();
        };
        if is_level {
            app.on_puzzle_set_level(handler);
        } else {
            app.on_puzzle_set_theme(handler);
        }
    }

    // Load puzzle callback: FSRS-scheduled pick (due / weakness / new).
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        app.on_load_puzzle(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            crate::puzzle_run::on_abandoned(&app, &db_path);
            // Before any early return below: a failed load must not leave the old
            // puzzle's reply timer or clock running.
            crate::puzzle_run::cancel_pending(&app);
            let seen = {
                let mut st = lock_state(&state);
                st.puzzle_pending_promo = None;
                st.puzzle_seen_ids.clone()
            };
            app.set_puzzle_promotion_open(false);
            let filter = current_filter(&app);
            // Scheduling reads its own short-lived connection; no AppState lock held.
            let picked = open_service(&db_path).and_then(|svc| {
                let sched = svc.next_filtered_puzzle(&filter, &seen)?;
                let record = svc
                    .db
                    .get_puzzle(&sched.puzzle.id)?
                    .ok_or_else(|| format!("puzzle {} vanished", sched.puzzle.id))?;
                let origin = svc.db.get_own_puzzle_origin(&record.id).ok().flatten();
                Ok((sched, record, svc.puzzle_stats().ok(), origin))
            });
            let (sched, puzzle, stats, origin) = match picked {
                Ok(p) => p,
                Err(e) => {
                    app.set_puzzle_active(false);
                    app.set_puzzle_pick_reason(slint::SharedString::from(""));
                    app.set_puzzle_pick_kind(slint::SharedString::from(""));
                    app.set_puzzle_status(slint::SharedString::from(
                        if e.contains("missed puzzles") {
                            if e.contains("this session") {
                                "You have been through every missed puzzle this session. Press Back to all puzzles, or come back later.".to_string()
                            } else {
                                "No missed puzzles left. Nice work!".to_string()
                            }
                        } else if e.contains("from your games") {
                            "No puzzles from your games yet — press “Make puzzles from my games”."
                                .to_string()
                        } else if let Some(t) =
                            filter.theme.as_deref().filter(|_| e.contains("no puzzles"))
                        {
                            format!(
                                "No {} puzzles yet — press “{}” to get some from Lichess.",
                                theme_name(t),
                                fetch_label(t, &filter.level)
                            )
                        } else if e.contains("no puzzles") {
                            "No puzzles stored yet — starter puzzles are seeded on launch."
                                .to_string()
                        } else {
                            format!("Failed to load a puzzle: {e}")
                        },
                    ));
                    return;
                }
            };
            let mut st = lock_state(&state);
            let pos = puzzle
                .fen
                .parse::<Fen>()
                .ok()
                .and_then(|f| f.into_position::<Chess>(CastlingMode::Standard).ok());
            let Some(pos) = pos else {
                app.set_puzzle_active(false);
                st.puzzle_current = None;
                st.puzzle_seen_ids.push(puzzle.id.clone());
                app.set_puzzle_status(slint::SharedString::from(format!(
                    "Puzzle {} has an invalid FEN — press New Puzzle again.",
                    puzzle.id
                )));
                return;
            };
            let solution: Vec<String> = puzzle
                .solution_uci
                .split_whitespace()
                .map(str::to_string)
                .collect();
            if solution.is_empty() {
                app.set_puzzle_active(false);
                st.puzzle_current = None;
                st.puzzle_seen_ids.push(puzzle.id.clone());
                app.set_puzzle_status(slint::SharedString::from(format!(
                    "Puzzle {} has no stored solution — press New Puzzle again.",
                    puzzle.id
                )));
                return;
            }
            // Session de-dup: restart the list once the scheduler had to repeat one.
            if st.puzzle_seen_ids.contains(&puzzle.id) {
                st.puzzle_seen_ids.clear();
            }
            st.puzzle_seen_ids.push(puzzle.id.clone());
            app.set_puzzle_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(&puzzle.fen),
            ))));
            app.set_puzzle_selected_square(-1);
            app.set_puzzle_last_move_from(-1);
            app.set_puzzle_last_move_to(-1);
            app.set_puzzle_legal_targets(empty_legal_targets());
            app.set_puzzle_board_flipped(side_to_move_label(&puzzle.fen) == "Black");
            let mut meta = format!(
                "{} • rated {}",
                themes_display(&puzzle.theme),
                puzzle.difficulty
            );
            if let Some(o) = &origin {
                meta.push_str(&format!(
                    " • {}",
                    crate::own_puzzles_ctrl::origin_text(&o.white, &o.black, o.ply)
                ));
            }
            app.set_puzzle_meta(slint::SharedString::from(meta));
            app.set_puzzle_pick_reason(slint::SharedString::from(pick_reason_text(
                &sched,
                &forge_core::tree::local_now_str(),
            )));
            app.set_puzzle_pick_kind(slint::SharedString::from(sched.reason.as_str()));
            if let Some(stats) = stats {
                app.set_puzzle_fsrs_status(slint::SharedString::from(fsrs_status_text(&stats)));
            }
            app.set_puzzle_progress(slint::SharedString::from(puzzle_progress_text(
                0,
                solution.len(),
            )));
            app.set_puzzle_status(slint::SharedString::from(format!(
                "{} to move — find the best move.",
                side_to_move_label(&puzzle.fen)
            )));
            app.set_puzzle_solution_text(slint::SharedString::from(""));
            app.set_puzzle_active(true);
            st.puzzle_chess = pos;
            st.puzzle_solution = solution;
            st.puzzle_index = 0;
            st.puzzle_failed = false;
            st.puzzle_attempt_recorded = false;
            st.puzzle_started_at = Some(std::time::Instant::now());
            crate::puzzle_run::on_loaded(&app, &puzzle.id);
            st.puzzle_current = Some(puzzle);
        });
    }

    // Fetch a small batch of real Lichess puzzles into the puzzles table.
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        app.on_fetch_lichess_puzzles(move || {
            let busy = lock_state(&state).fetch_puzzles_busy.clone();
            if busy.swap(true, Ordering::SeqCst) {
                if let Some(app) = app_weak.upgrade() {
                    app.set_puzzle_fetch_status(slint::SharedString::from(
                        "Puzzle fetch already in progress…",
                    ));
                }
                return;
            }
            let guard = BusyGuard(busy);
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            // Fetch what the pickers ask for: theme (or a mix) at the chosen level.
            let (angle, difficulty, wanted) = match app_weak.upgrade() {
                Some(app) => {
                    app.set_puzzle_fetch_busy(true);
                    let theme = app.get_puzzle_theme().to_string();
                    let level = app.get_puzzle_level().to_string();
                    let wanted = if theme.is_empty() {
                        "mixed".to_string()
                    } else {
                        theme_name(&theme)
                    };
                    (theme, lichess_difficulty(&level), wanted)
                }
                None => return,
            };
            std::thread::spawn(move || {
                let _guard = guard;
                // Always clear the busy flag and refresh counts when the thread ends.
                struct Done(slint::Weak<AppWindow>, String);
                impl Drop for Done {
                    fn drop(&mut self) {
                        let (aw, db_path) = (self.0.clone(), self.1.clone());
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = aw.upgrade() {
                                app.set_puzzle_fetch_busy(false);
                                refresh_puzzle_panel(&app, &db_path);
                            }
                        });
                    }
                }
                let _done = Done(app_weak.clone(), db_path.to_string());
                let set_status = |aw: &slint::Weak<AppWindow>, msg: String| {
                    let aw = aw.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = aw.upgrade() {
                            app.set_puzzle_fetch_status(slint::SharedString::from(msg));
                        }
                    });
                };
                let token = std::env::var("LICHESS_API_KEY").unwrap_or_default();
                if token.trim().is_empty() {
                    set_status(
                        &app_weak,
                        "LICHESS_API_KEY is not set — add it to .env to fetch puzzles.".into(),
                    );
                    return;
                }
                set_status(
                    &app_weak,
                    format!("Fetching 50 {wanted} puzzles from Lichess…"),
                );
                let client = lichess_client::LichessClient::new(&token);
                let Ok(rt) = build_http_runtime() else {
                    set_status(&app_weak, "Failed to start async runtime.".into());
                    return;
                };
                let mut db = match open_thread_db(&db_path) {
                    Ok(db) => db,
                    Err(e) => {
                        set_status(&app_weak, format!("Lichess puzzle fetch failed: {e}"));
                        return;
                    }
                };
                let batch =
                    match rt.block_on(client.fetch_puzzle_batch(&angle, Some(difficulty), 50)) {
                        Ok(b) => b,
                        Err(e) => {
                            set_status(&app_weak, format!("Lichess puzzle fetch failed: {e}"));
                            return;
                        }
                    };
                let (saved, known, skipped) = store_fetched_puzzles(&mut db, &batch);
                let msg = if batch.is_empty() {
                    format!("Lichess had no new {wanted} puzzles at this level.")
                } else {
                    let mut m = format!("Saved {saved} new {wanted} puzzle(s)");
                    if known > 0 {
                        m.push_str(&format!(", {known} already stored"));
                    }
                    if skipped > 0 {
                        m.push_str(&format!(", {skipped} unreadable"));
                    }
                    m.push('.');
                    m
                };
                set_status(&app_weak, msg);
            });
        });
    }

    // Puzzle trainer: two-click move entry + true Q/R/B/N promotion picker.
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_puzzle_click_square(move |idx: i32| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            if !app.get_puzzle_active() || st.puzzle_pending_promo.is_some() {
                return;
            }
            let sel = app.get_puzzle_selected_square();
            if sel == -1 {
                if square_has_mover_piece(&st.puzzle_chess, idx as usize) {
                    app.set_puzzle_selected_square(idx);
                    app.set_puzzle_legal_targets(legal_targets_model(&st.puzzle_chess, idx));
                }
                return;
            }
            if sel == idx {
                app.set_puzzle_selected_square(-1);
                app.set_puzzle_legal_targets(empty_legal_targets());
                return;
            }
            if square_has_mover_piece(&st.puzzle_chess, idx as usize) {
                app.set_puzzle_selected_square(idx);
                app.set_puzzle_legal_targets(legal_targets_model(&st.puzzle_chess, idx));
                return;
            }
            app.set_puzzle_selected_square(-1);
            app.set_puzzle_legal_targets(empty_legal_targets());
            let from_sq = index_to_square(sel as usize);
            let to_sq = index_to_square(idx as usize);
            if needs_promotion_choice(&st.puzzle_chess, &from_sq, &to_sq) {
                let is_white = st.puzzle_chess.turn() == shakmaty::Color::White;
                st.puzzle_pending_promo = Some((from_sq, to_sq));
                drop(st);
                app.set_promotion_is_white(is_white);
                app.set_puzzle_promotion_open(true);
                return;
            }
            let uci_try = format!("{from_sq}{to_sq}");
            let attempt = handle_puzzle_move(&mut st, &app, &uci_try);
            let finished = st.puzzle_index >= st.puzzle_solution.len();
            drop(st);
            if let Some(a) = attempt {
                commit_attempt(&state, &db_path, &app, &a, &refresh_data_cp);
            }
            if finished {
                crate::puzzle_run::on_finished(&app, &db_path, true);
            }
        });
    }

    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_puzzle_choose_promotion(move |piece: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            app.set_puzzle_promotion_open(false);
            let mut st = lock_state(&state);
            let Some((from_sq, to_sq)) = st.puzzle_pending_promo.take() else {
                return;
            };
            let promo = piece.as_str();
            if promo.is_empty() {
                return;
            }
            let uci_try = format!("{from_sq}{to_sq}{promo}");
            let attempt = handle_puzzle_move(&mut st, &app, &uci_try);
            let finished = st.puzzle_index >= st.puzzle_solution.len();
            drop(st);
            if let Some(a) = attempt {
                commit_attempt(&state, &db_path, &app, &a, &refresh_data_cp);
            }
            if finished {
                crate::puzzle_run::on_finished(&app, &db_path, true);
            }
        });
    }

    // Puzzle trainer: reveal the solution (counts as a fail).
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_puzzle_show_solution(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            if !app.get_puzzle_active() {
                return;
            }
            let Some(puzzle) = st.puzzle_current.clone() else {
                return;
            };
            let line = solution_to_san(&puzzle.fen, &st.puzzle_solution)
                .unwrap_or_else(|| puzzle.solution_uci.clone());
            st.puzzle_pending_promo = None;
            app.set_puzzle_promotion_open(false);
            app.set_puzzle_selected_square(-1);
            app.set_puzzle_legal_targets(empty_legal_targets());
            app.set_puzzle_solution_text(slint::SharedString::from(format!("Solution: {line}")));
            app.set_puzzle_active(false);
            app.set_puzzle_progress(slint::SharedString::from(""));
            app.set_puzzle_status(slint::SharedString::from(
                "Recorded as not solved. Press New Puzzle when ready.",
            ));
            let attempt = pending_attempt(&mut st, false);
            st.puzzle_failed = true;
            drop(st);
            if let Some(a) = attempt {
                commit_attempt(&state, &db_path, &app, &a, &refresh_data_cp);
            }
            crate::puzzle_run::on_finished(&app, &db_path, false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_puzzles_replay_legally_and_end_in_checkmate() {
        let puzzles = starter_puzzles();
        assert!(!puzzles.is_empty());
        for puzzle in puzzles {
            let parsed: Fen = puzzle
                .fen
                .parse()
                .unwrap_or_else(|e| panic!("{}: bad FEN: {e}", puzzle.id));
            let mut pos: Chess = parsed
                .into_position(CastlingMode::Standard)
                .unwrap_or_else(|e| panic!("{}: illegal position: {e}", puzzle.id));
            let moves: Vec<&str> = puzzle.solution_uci.split_whitespace().collect();
            assert!(!moves.is_empty(), "{}: empty solution", puzzle.id);
            for uci_str in &moves {
                let uci: Uci = uci_str
                    .parse()
                    .unwrap_or_else(|e| panic!("{}: bad UCI {uci_str}: {e}", puzzle.id));
                let m = uci
                    .to_move(&pos)
                    .unwrap_or_else(|e| panic!("{}: illegal move {uci_str}: {e}", puzzle.id));
                pos = pos
                    .play(&m)
                    .unwrap_or_else(|e| panic!("{}: cannot play {uci_str}: {e}", puzzle.id));
            }
            assert!(
                pos.is_checkmate(),
                "{}: solution should end in checkmate",
                puzzle.id
            );
        }
    }

    #[test]
    fn solution_to_san_renders_the_philidor_finish() {
        let san = solution_to_san(
            "5r1k/6pp/7N/8/8/1Q6/5PP1/6K1 w - - 0 1",
            &["b3g8".to_string(), "f8g8".to_string(), "h6f7".to_string()],
        )
        .expect("line should replay");
        assert_eq!(san, "Qg8 Rxg8 Nf7");
    }

    #[test]
    fn solution_to_san_rejects_illegal_lines() {
        assert!(solution_to_san(
            "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1",
            &["d1e3".to_string()]
        )
        .is_none());
        assert!(solution_to_san("not a fen", &["e2e4".to_string()]).is_none());
    }

    #[test]
    fn lichess_puzzle_to_record_follows_stored_convention() {
        let fetched = lichess_client::puzzles::LichessPuzzle {
            puzzle: lichess_client::puzzles::PuzzleData {
                id: "abc12".to_string(),
                solution: vec!["h5f7".to_string()],
                themes: vec!["mate".to_string(), "mateIn1".to_string()],
                rating: 1420,
                initial_ply: 5,
            },
            game: lichess_client::puzzles::PuzzleGame {
                pgn: "e4 e5 Bc4 Nc6 Qh5 Nf6".to_string(),
            },
        };
        let record = lichess_puzzle_to_record(&fetched).unwrap();
        assert_eq!(record.id, "lichess_abc12");
        // Same position as seed_scholars_mate: FEN is the position to solve
        // with the solver (White) to move.
        assert_eq!(
            record.fen,
            "r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4"
        );
        assert_eq!(record.solution_uci, "h5f7");
        assert_eq!(record.theme, "mate,mateIn1");
        assert_eq!(record.difficulty, 1420);

        let mut truncated = fetched.clone();
        truncated.puzzle.solution.clear();
        assert!(lichess_puzzle_to_record(&truncated).is_err());
    }

    #[test]
    fn puzzle_progress_text_counts_solver_moves_only() {
        assert_eq!(puzzle_progress_text(0, 1), "Move 1 of 1");
        assert_eq!(puzzle_progress_text(0, 3), "Move 1 of 2");
        assert_eq!(puzzle_progress_text(2, 3), "Move 2 of 2");
    }
}
