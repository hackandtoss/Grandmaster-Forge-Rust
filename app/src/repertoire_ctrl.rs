use crate::state::*;
use crate::util::*;
use crate::*;
use db_manager::{TrainingEventRecord, TrainingStore};
use forge_core::coach::{coach_move, explain_deviation};
use forge_core::service::uuid_now;
use forge_core::{fsrs, tree};
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Position};
use slint::Model;
use std::rc::Rc;

fn reset_drill_hints(st: &mut AppState, app: &AppWindow) {
    st.drill_hint_level = 0;
    app.set_drill_hint_level(0);
    app.set_drill_hint_square(-1);
    app.set_drill_hint_arrow(slint::SharedString::default());
}

fn drill_fen(chess: &shakmaty::Chess) -> String {
    shakmaty::fen::Fen::from_position(chess.clone(), shakmaty::EnPassantMode::Legal).to_string()
}

/// Single entry point for every drill board change: pieces, captured material, and the eval
/// bar (instant heuristic now, real Stockfish refresh in the background when available).
fn set_drill_position(st: &AppState, app: &AppWindow, fen: &str) {
    app.set_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        fen_to_pieces(fen),
    ))));
    sync_drill_captured_pieces(app, fen);
    app.set_drill_eval_ratio(crate::board_ui::eval_white_ratio_for_fen(None, Some(fen)));
    app.set_drill_eval_label(slint::SharedString::from(
        crate::board_ui::eval_bar_label_for_fen(None, Some(fen)),
    ));
    let gen = DRILL_EVAL_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    if !app.get_show_eval_bar() || !is_real_engine_path(&st.stockfish_path) {
        return;
    }
    let sf_path = st.stockfish_path.clone();
    let fen = fen.to_string();
    let app_weak = app.as_weak();
    std::thread::spawn(move || {
        let stale = move || DRILL_EVAL_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen;
        let cp_white = {
            let mut guard = DRILL_EVAL_ENGINE.lock().unwrap_or_else(|e| e.into_inner());
            // Another position was requested while we waited for the engine.
            if stale() {
                return;
            }
            if guard.is_none() {
                if let Ok(engine) = engine_controller::StockfishEngine::new(&sf_path) {
                    *guard = Some(engine);
                }
            }
            let cfg = engine_controller::AnalysisConfig {
                depth: 12,
                multipv: 1,
            };
            let white_to_move = fen.split_whitespace().nth(1) != Some("b");
            match guard.as_mut().map(|e| e.analyze_fen(&fen, cfg)) {
                Some(Ok(res)) => res
                    .variations
                    .first()
                    .map(|v| v.score.to_cp_side_to_move())
                    .map(|cp| {
                        if white_to_move {
                            cp
                        } else {
                            cp.saturating_neg()
                        }
                    }),
                _ => None,
            }
        };
        let Some(cp) = cp_white else {
            return;
        };
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if stale() {
                return;
            }
            app.set_drill_eval_ratio(crate::board_ui::eval_white_ratio_for_fen(
                Some(cp),
                Some(&fen),
            ));
            app.set_drill_eval_label(slint::SharedString::from(
                crate::board_ui::eval_bar_label_for_fen(Some(cp), Some(&fen)),
            ));
        });
    });
}

fn clear_drill_wrong(st: &mut AppState, app: &AppWindow) {
    st.drill_wrong_restore = None;
    app.set_drill_wrong_move(false);
}

/// Shows an off-book move on the board (animated, highlighted) and waits for "Try Again".
fn show_drill_wrong_move(
    st: &mut AppState,
    app: &AppWindow,
    m: &shakmaty::Move,
    played_uci: &str,
    message: &str,
) {
    st.drill_wrong_restore = Some(DrillWrongRestore {
        chess: st.drill_chess.clone(),
        last_from: app.get_drill_last_move_from(),
        last_to: app.get_drill_last_move_to(),
    });
    let anim_spec = extract_move_anim(&st.drill_chess, played_uci);
    let (from_idx, to_idx) = move_feedback(&st.drill_chess, played_uci);
    st.drill_chess.play_unchecked(m);
    app.set_drill_last_move_from(from_idx);
    app.set_drill_last_move_to(to_idx);
    let fen = drill_fen(&st.drill_chess);
    set_drill_position(st, app, &fen);
    if let Some(spec) = anim_spec {
        start_drill_anim(app, spec);
    }
    reset_drill_hints(st, app);
    app.set_drill_wrong_move(true);
    app.set_drill_instructions(slint::SharedString::from(message));
}

fn retry_drill(st: &mut AppState, app: &AppWindow) {
    let restore = st.drill_wrong_restore.take();
    let Some(r) = restore else {
        app.set_drill_wrong_move(false);
        return;
    };
    st.drill_chess = r.chess;
    cancel_drill_anim(app);
    app.set_drill_last_move_from(r.last_from);
    app.set_drill_last_move_to(r.last_to);
    let fen = drill_fen(&st.drill_chess);
    set_drill_position(st, app, &fen);
    app.set_board_selected_square(-1);
    app.set_drill_legal_targets(empty_legal_targets());
    reset_drill_hints(st, app);
    app.set_drill_wrong_move(false);
    app.set_drill_instructions(slint::SharedString::from("Your move."));
    st.drill_prompt_at = Some(std::time::Instant::now());
}

fn update_drill_has_next(app: &AppWindow, line_id: &str) {
    let model = app.get_course_detail();
    let rows: Vec<(String, bool)> = model
        .iter()
        .map(|e| (e.id.to_string(), e.is_chapter))
        .collect();
    let next = next_line_id_after(rows.iter().map(|(id, c)| (id.as_str(), *c)), line_id);
    app.set_drill_has_next_line(next.is_some());
}

fn clear_drill_session(st: &mut AppState, app: &AppWindow) {
    st.drill_session_queue.clear();
    st.drill_session_mode = None;
    st.drill_session_total = 0;
    st.drill_session_index = 0;
    st.drill_show_new_hint = false;
    app.set_drill_session_banner(slint::SharedString::default());
}

pub(crate) fn load_course_line_for_drill(
    st: &mut AppState,
    app: &AppWindow,
    line_id: &str,
    auto_start: bool,
) -> bool {
    let Ok(Some(line)) = st.db.get_course_line(line_id) else {
        return false;
    };
    let Ok(moves) = st.db.get_course_line_moves(line_id) else {
        return false;
    };
    let mut line_edges = Vec::with_capacity(moves.len());
    for (move_id, _, _) in &moves {
        match st.db.get_repertoire_move(*move_id) {
            Ok(Some(edge)) => line_edges.push(edge),
            _ => {
                app.set_drill_instructions(slint::SharedString::from(
                    "Line data is incomplete — cannot load drill.",
                ));
                return false;
            }
        }
    }
    // Validate contiguous node chain so corrupted course lines fail cleanly.
    for pair in line_edges.windows(2) {
        if let (Some(a), Some(b)) = (pair.first(), pair.get(1)) {
            if a.child_id != b.parent_id {
                app.set_drill_instructions(slint::SharedString::from(
                    "Line moves are discontinuous — cannot load drill.",
                ));
                return false;
            }
        }
    }
    let Some(first_edge) = line_edges.first().cloned() else {
        return false;
    };
    let side = st
        .db
        .get_node_side_and_fen(first_edge.parent_id)
        .ok()
        .flatten()
        .map(|(s, _)| s)
        .unwrap_or_else(|| "White".to_string());
    st.drill_start_edge = Some(first_edge.clone());
    st.drill_line_moves = line_edges;
    st.drill_line_cursor = 0;
    st.drill_pending_promo = None;
    let plies = st.drill_line_moves.len();

    app.set_drill_promotion_open(false);
    app.set_drill_line_id(slint::SharedString::from(line_id));
    // Use the browser's display name (opening name / cleaned title), not the raw stored one.
    let display_title = app
        .get_course_detail()
        .iter()
        .find(|e| !e.is_chapter && e.id.as_str() == line_id)
        .map(|e| e.title.to_string())
        .unwrap_or_else(|| crate::course_catalog::parse_line_title(&line.title).1);
    app.set_drill_name(slint::SharedString::from(display_title));
    app.set_drill_instructions(slint::SharedString::from(
        "Press 'Start Drill' to practice this course line.",
    ));
    app.set_drill_branch_info(slint::SharedString::from(format!(
        "{plies} plies ({side} side)"
    )));
    app.set_drill_active(false);
    app.set_drill_board_flipped(side == "Black");
    clear_drill_wrong(st, app);
    app.set_drill_line_complete(false);
    update_drill_has_next(app, line_id);
    set_drill_position(st, app, &first_edge.parent_fen);
    app.set_board_selected_square(-1);
    app.set_drill_last_move_from(-1);
    app.set_drill_last_move_to(-1);
    app.set_drill_legal_targets(empty_legal_targets());
    let tip = if !app.get_hints_enabled() {
        ""
    } else if app.get_show_drill_arrows() {
        "Tip: Hint gives progressive coaching — 1x idea, 2x highlight the piece, 3x move arrow."
    } else {
        "Tip: Hint gives progressive coaching — 1x idea, 2x highlight the piece, 3x name the move."
    };
    app.set_drill_coach_guidance(slint::SharedString::from(tip));
    reset_drill_hints(st, app);
    cancel_drill_anim(app);

    if auto_start {
        start_loaded_drill(st, app);
    }
    true
}

pub(crate) fn start_loaded_drill(st: &mut AppState, app: &AppWindow) {
    let Some(edge) = st.drill_start_edge.clone() else {
        return;
    };
    let Ok(Some((side, fen))) = st.db.get_node_side_and_fen(edge.parent_id) else {
        return;
    };
    let parsed: shakmaty::fen::Fen = match fen.parse() {
        Ok(f) => f,
        Err(_) => return,
    };
    let Ok(pos) = parsed.into_position(CastlingMode::Standard) else {
        return;
    };
    st.drill_side = side.clone();
    st.drill_chess = pos;
    st.drill_expected.clear();
    st.drill_line_cursor = 0;
    st.drill_pending_promo = None;
    app.set_drill_promotion_open(false);
    app.set_drill_board_flipped(side == "Black");
    clear_drill_wrong(st, app);
    app.set_drill_line_complete(false);
    set_drill_position(st, app, &fen);
    app.set_board_selected_square(-1);
    app.set_drill_last_move_from(-1);
    app.set_drill_last_move_to(-1);
    app.set_drill_legal_targets(empty_legal_targets());
    app.set_drill_coach_guidance(slint::SharedString::default());
    reset_drill_hints(st, app);
    cancel_drill_anim(app);
    app.set_drill_active(true);
    drill_advance(st, app);
}

pub(crate) fn start_next_smart_session_line(st: &mut AppState, app: &AppWindow) {
    let today = tree::local_now_str();
    while !st.drill_session_queue.is_empty() {
        let next_id = st.drill_session_queue.remove(0);
        st.drill_session_index += 1;
        let line_status = st
            .db
            .course_line_status(&next_id, &today)
            .unwrap_or_default();
        st.drill_show_new_hint =
            st.drill_session_mode.as_deref() == Some("learn_new") && line_status == "Undiscovered";
        app.set_drill_session_banner(slint::SharedString::from(format!(
            "Smart Session: Line {} of {}",
            st.drill_session_index, st.drill_session_total
        )));
        if load_course_line_for_drill(st, app, &next_id, true) {
            return;
        }
    }
    let total = st.drill_session_total;
    st.drill_session_mode = None;
    st.drill_show_new_hint = false;
    app.set_drill_active(false);
    app.set_drill_session_banner(slint::SharedString::from(format!(
        "Smart Session complete ({total} line(s))!"
    )));
    app.set_drill_instructions(slint::SharedString::from(
        "Smart Session complete — great work!",
    ));
}

pub(crate) fn handle_drill_move(state: &mut AppState, app: &AppWindow, uci_try: &str) -> bool {
    let legal_mv = uci_try
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(&state.drill_chess).ok());
    let Some(m) = legal_mv else {
        app.set_drill_instructions(slint::SharedString::from(
            "Illegal move — select one of your pieces and a legal destination.",
        ));
        return false;
    };
    let played_uci = Uci::from_move(&m, CastlingMode::Standard).to_string();
    let played_san = San::from_move(&state.drill_chess, &m).to_string();

    let today_days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86400;
    let course_id_str = app.get_selected_course_id().to_string();
    let line_id_str = app.get_drill_line_id().to_string();
    let course_opt = (!course_id_str.is_empty()).then_some(course_id_str.as_str());
    let line_opt = (!line_id_str.is_empty()).then_some(line_id_str.as_str());

    let matched = state
        .drill_expected
        .iter()
        .find(|e| e.uci == played_uci)
        .cloned();

    if let Some(edge) = matched {
        let elapsed = state
            .drill_prompt_at
            .take()
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        if let Err(e) = tree::grade_edge_with_event(
            &mut state.db,
            &edge,
            fsrs::drill_rating(true, elapsed),
            today_days,
            "drill",
            course_opt,
            line_opt,
        ) {
            eprintln!(
                "drill: failed to persist FSRS grade for edge {}: {e}",
                edge.id
            );
        }
        let event = TrainingEventRecord {
            id: format!("evt_{}", uuid_now()),
            user_id: "default_user".to_string(),
            kind: "repertoire_drill".to_string(),
            target_id: format!("{} {}", edge.san, edge.uci),
            outcome: "Correct".to_string(),
            score_delta: 15.0,
            created_at: tree::utc_timestamp_str(),
        };
        let _ = state.db.insert_training_event(&event);
        let coach_note = coach_move(&state.drill_chess, &played_uci, edge.comment.as_deref())
            .map(|g| g.explanation)
            .unwrap_or_default();
        let anim_spec = extract_move_anim(&state.drill_chess, &played_uci);
        let (from_idx, to_idx) = move_feedback(&state.drill_chess, &played_uci);
        state.drill_chess.play_unchecked(&m);
        app.set_drill_last_move_from(from_idx);
        app.set_drill_last_move_to(to_idx);
        let fen = drill_fen(&state.drill_chess);
        set_drill_position(state, app, &fen);
        if let Some(spec) = anim_spec {
            start_drill_anim(app, spec);
        }
        reset_drill_hints(state, app);
        if !coach_note.is_empty() {
            app.set_drill_coach_guidance(slint::SharedString::from(coach_note));
        }
        if !state.drill_line_moves.is_empty() {
            state.drill_line_cursor += 1;
        }
        let prev_line_id = app.get_drill_line_id();
        drill_advance(state, app);
        !app.get_drill_active() || app.get_drill_line_id() != prev_line_id
    } else {
        // In line-scoped mode, if the user played a different valid move from their repertoire
        // at the same position, prompt them without penalizing FSRS stability!
        if !state.drill_line_moves.is_empty() {
            let key = tree::position_key(&state.drill_chess);
            let is_other_rep_move = state
                .db
                .get_repertoire_moves_from(&key, &state.drill_side)
                .unwrap_or_default()
                .iter()
                .any(|e| e.is_my_move && e.uci == played_uci);
            if is_other_rep_move {
                let expected_san = state
                    .drill_expected
                    .first()
                    .map(|e| e.san.as_str())
                    .unwrap_or("the target move");
                let msg = format!(
                    "Good repertoire move ({played_san}), but this line practices {expected_san}. Press Try Again to reset the piece."
                );
                show_drill_wrong_move(state, app, &m, &played_uci, &msg);
                return false;
            }
        }
        for edge in state.drill_expected.clone() {
            if let Err(e) = tree::grade_edge_with_event(
                &mut state.db,
                &edge,
                fsrs::Rating::Again,
                today_days,
                "drill",
                course_opt,
                line_opt,
            ) {
                eprintln!(
                    "drill: failed to persist FSRS fail for edge {}: {e}",
                    edge.id
                );
            }
        }
        let event = TrainingEventRecord {
            id: format!("evt_{}", uuid_now()),
            user_id: "default_user".to_string(),
            kind: "repertoire_drill".to_string(),
            target_id: played_uci.clone(),
            outcome: "Failed".to_string(),
            score_delta: -5.0,
            created_at: tree::utc_timestamp_str(),
        };
        let _ = state.db.insert_training_event(&event);
        illegal_feedback();
        if let Some(expected) = state.drill_expected.first() {
            let dev = explain_deviation(
                &state.drill_chess,
                &played_uci,
                &expected.uci,
                expected.comment.as_deref(),
            );
            app.set_drill_coach_guidance(slint::SharedString::from(dev));
        }
        show_drill_wrong_move(
            state,
            app,
            &m,
            &played_uci,
            "Not in your repertoire — press Try Again to reset the piece.",
        );
        true
    }
}

/// Advance the drill: auto-play opponent edges, load expected my-moves, detect session end.
/// When drilling a selected named course line, follows that exact line's edges rather
/// than jumping across unrelated courses sharing the same start position.
pub(crate) fn drill_advance(state: &mut AppState, app: &AppWindow) {
    let mut last_opp_san: Option<String> = None;

    if !state.drill_line_moves.is_empty() {
        while let Some(edge) = state.drill_line_moves.get(state.drill_line_cursor).cloned() {
            let fresh_edge = state
                .db
                .get_repertoire_move(edge.id)
                .ok()
                .flatten()
                .unwrap_or(edge);
            let side_to_move_is_mine = (state.drill_chess.turn() == shakmaty::Color::White)
                == (state.drill_side == "White");
            // Fail closed if edge ownership disagrees with the board's side to move.
            if side_to_move_is_mine != fresh_edge.is_my_move {
                app.set_drill_active(false);
                app.set_drill_instructions(slint::SharedString::from(
                    "Line side-to-move mismatch — drill stopped.",
                ));
                return;
            }
            if side_to_move_is_mine {
                let total_plies = state.drill_line_moves.len();
                app.set_drill_branch_info(slint::SharedString::from(format!(
                    "Ply {} of {} (line-scoped)",
                    state.drill_line_cursor + 1,
                    total_plies
                )));
                let mut prompt = match &last_opp_san {
                    Some(san) => format!("Opponent played {san}. Your move."),
                    None => "Your move.".to_string(),
                };
                if state.drill_show_new_hint
                    && fresh_edge.srs_reps == 0
                    && fresh_edge.fsrs_last_review.is_none()
                {
                    prompt.push_str(&format!(" New move hint: try {}", fresh_edge.san));
                }
                app.set_drill_instructions(slint::SharedString::from(prompt));
                state.drill_expected = vec![fresh_edge];
                state.drill_prompt_at = Some(std::time::Instant::now());
                return;
            }
            // Opponent's move in this line: auto-play it and advance cursor.
            if let Ok(uci) = fresh_edge.uci.parse::<shakmaty::uci::Uci>() {
                if let Ok(m) = uci.to_move(&state.drill_chess) {
                    last_opp_san = Some(San::from_move(&state.drill_chess, &m).to_string());
                    let anim_spec = extract_move_anim(&state.drill_chess, &fresh_edge.uci);
                    let (from_idx, to_idx) = move_feedback(&state.drill_chess, &fresh_edge.uci);
                    state.drill_chess.play_unchecked(&m);
                    state.drill_line_cursor += 1;
                    app.set_drill_last_move_from(from_idx);
                    app.set_drill_last_move_to(to_idx);
                    let fen = drill_fen(&state.drill_chess);
                    set_drill_position(state, app, &fen);
                    if let Some(spec) = anim_spec {
                        start_drill_anim(app, spec);
                    }
                    continue;
                }
            }
            app.set_drill_active(false);
            app.set_drill_instructions(slint::SharedString::from(
                "Could not replay next line move — drill stopped.",
            ));
            return;
        }
        if state.drill_session_mode.is_some() {
            start_next_smart_session_line(state, app);
            return;
        }
        app.set_drill_active(false);
        app.set_drill_line_complete(true);
        app.set_drill_instructions(slint::SharedString::from("Line complete — well done!"));
        return;
    }

    loop {
        let key = tree::position_key(&state.drill_chess);
        let edges = state
            .db
            .get_repertoire_moves_from(&key, &state.drill_side)
            .unwrap_or_default();
        let (mine, theirs): (Vec<_>, Vec<_>) = edges.into_iter().partition(|e| e.is_my_move);

        let side_to_move_is_mine =
            (state.drill_chess.turn() == shakmaty::Color::White) == (state.drill_side == "White");

        if side_to_move_is_mine {
            if mine.is_empty() {
                app.set_drill_active(false);
                app.set_drill_instructions(slint::SharedString::from("Line complete — well done!"));
                return;
            }
            app.set_drill_branch_info(slint::SharedString::from(format!(
                "{} accepted move(s) here",
                mine.len()
            )));
            let prompt = match &last_opp_san {
                Some(san) => format!("Opponent played {san}. Your move."),
                None => "Your move.".to_string(),
            };
            app.set_drill_instructions(slint::SharedString::from(prompt));
            state.drill_expected = mine;
            state.drill_prompt_at = Some(std::time::Instant::now());
            return;
        }
        if theirs.is_empty() {
            app.set_drill_active(false);
            app.set_drill_instructions(slint::SharedString::from("Line complete — well done!"));
            return;
        }
        let pick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos() as usize
            % theirs.len();
        if let Some(mv) = theirs.get(pick) {
            if let Ok(uci) = mv.uci.parse::<shakmaty::uci::Uci>() {
                if let Ok(m) = uci.to_move(&state.drill_chess) {
                    last_opp_san = Some(San::from_move(&state.drill_chess, &m).to_string());
                    let anim_spec = extract_move_anim(&state.drill_chess, &mv.uci);
                    let (from_idx, to_idx) = move_feedback(&state.drill_chess, &mv.uci);
                    state.drill_chess.play_unchecked(&m);
                    app.set_drill_last_move_from(from_idx);
                    app.set_drill_last_move_to(to_idx);
                    let fen = drill_fen(&state.drill_chess);
                    set_drill_position(state, app, &fen);
                    if let Some(spec) = anim_spec {
                        start_drill_anim(app, spec);
                    }
                    continue;
                }
            }
        }
        app.set_drill_active(false);
        return;
    }
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let app_weak = app.as_weak();
    let refresh_data = ctx.refresh_data.clone();

    // One-click Smart Sessions ("review_due" / "learn_new"), globally or scoped to selected course
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_start_smart_session(move |mode: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mode_str = mode.to_string();
            let selected_course_id = app.get_selected_course_id().to_string();
            let course_opt =
                (!selected_course_id.is_empty()).then_some(selected_course_id.as_str());
            let today = tree::local_now_str();

            let mut st = lock_state(&state);
            let line_ids = st
                .db
                .get_smart_session_lines(course_opt, &mode_str, &today, 20)
                .unwrap_or_default();
            if line_ids.is_empty() {
                st.drill_session_queue.clear();
                st.drill_session_mode = None;
                st.drill_session_total = 0;
                st.drill_session_index = 0;
                st.drill_show_new_hint = false;
                drop(st);
                app.set_drill_session_banner(slint::SharedString::default());
                let empty_msg = if mode_str == "learn_new" {
                    "No undiscovered lines left to learn right now!"
                } else {
                    "No due review lines right now!"
                };
                app.set_drill_instructions(slint::SharedString::from(empty_msg));
                return;
            }
            st.drill_session_total = line_ids.len();
            st.drill_session_index = 0;
            st.drill_session_mode = Some(mode_str);
            st.drill_session_queue = line_ids;
            start_next_smart_session_line(&mut st, &app);
        });
    }

    // Resolve a named course line to its ordered repertoire edges for line-scoped drilling.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_select_repertoire_line(move |line_id: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            clear_drill_session(&mut st, &app);
            let _ = load_course_line_for_drill(&mut st, &app, &line_id, false);
        });
    }

    // Wrong-move recovery, replay, and next-line navigation.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_drill_retry(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            retry_drill(&mut st, &app);
        });
    }
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_drill_practice_again(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let line_id = app.get_drill_line_id().to_string();
            if line_id.is_empty() {
                return;
            }
            let mut st = lock_state(&state);
            clear_drill_session(&mut st, &app);
            let _ = load_course_line_for_drill(&mut st, &app, &line_id, true);
        });
    }
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_drill_next_line(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let current = app.get_drill_line_id().to_string();
            let model = app.get_course_detail();
            let rows: Vec<(String, bool)> = model
                .iter()
                .map(|e| (e.id.to_string(), e.is_chapter))
                .collect();
            let Some(next) =
                next_line_id_after(rows.iter().map(|(id, c)| (id.as_str(), *c)), &current)
            else {
                return;
            };
            let mut st = lock_state(&state);
            clear_drill_session(&mut st, &app);
            let _ = load_course_line_for_drill(&mut st, &app, &next, true);
        });
    }

    // Drill execution callbacks
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_start_drill(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            start_loaded_drill(&mut st, &app);
        });
    }

    // 3-Tier Progressive Hint for Repertoire Training:
    //   1x -> Coaching Idea (non-spoiler)
    //   2x -> Highlight origin piece square
    //   3x -> Piece-shaped move arrow (L-shaped knight, double-arrow castle, straight slider)
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_drill_request_hint(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_drill_active() || app.get_drill_wrong_move() || !app.get_hints_enabled() {
                return;
            }
            let mut st = lock_state(&state);
            let Some(expected) = st.drill_expected.first().cloned() else {
                return;
            };
            let next_level = (st.drill_hint_level + 1).min(3);
            st.drill_hint_level = next_level;
            app.set_drill_hint_level(i32::from(next_level));

            match next_level {
                1 => {
                    let hint_text = coach_move(
                        &st.drill_chess,
                        &expected.uci,
                        expected.comment.as_deref(),
                    )
                    .map(|g| format!("Idea: {}", g.idea_hint))
                    .unwrap_or_else(|| {
                        "Idea: Look for the move that best improves your coordination and central control."
                            .to_string()
                    });
                    app.set_drill_coach_guidance(slint::SharedString::from(hint_text));
                }
                2 => {
                    if let Some((from_idx, _)) = crate::board_ui::uci_to_indices(&expected.uci) {
                        app.set_drill_hint_square(from_idx);
                    }
                    let piece_note = coach_move(
                        &st.drill_chess,
                        &expected.uci,
                        expected.comment.as_deref(),
                    )
                    .map(|g| {
                        format!(
                            "Piece highlighted ({}). {}",
                            g.piece_name, g.idea_hint
                        )
                    })
                    .unwrap_or_else(|| "Piece highlighted on the board.".to_string());
                    app.set_drill_coach_guidance(slint::SharedString::from(piece_note));
                }
                _ => {
                    if let Some((from_idx, _)) = crate::board_ui::uci_to_indices(&expected.uci) {
                        app.set_drill_hint_square(from_idx);
                    }
                    if app.get_show_drill_arrows() {
                        let flipped = app.get_drill_board_flipped();
                        let arrow = crate::board_ui::piece_shaped_arrow_svg(
                            &st.drill_chess,
                            &expected.uci,
                            flipped,
                        );
                        app.set_drill_hint_arrow(slint::SharedString::from(arrow));
                    }
                    let full_note = coach_move(
                        &st.drill_chess,
                        &expected.uci,
                        expected.comment.as_deref(),
                    )
                    .map(|g| g.explanation)
                    .unwrap_or_else(|| format!("Play {}.", expected.san));
                    app.set_drill_coach_guidance(slint::SharedString::from(full_note));
                }
            }
        });
    }

    // Click square + promotion picker on interactive board (drills)
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_click_board_square(move |idx: i32| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            if !app.get_drill_active()
                || app.get_drill_wrong_move()
                || st.drill_pending_promo.is_some()
            {
                return;
            }
            let sel = app.get_board_selected_square();
            if sel == -1 {
                if square_has_mover_piece(&st.drill_chess, idx as usize) {
                    app.set_board_selected_square(idx);
                    app.set_drill_legal_targets(legal_targets_model(&st.drill_chess, idx));
                }
                return;
            }
            if sel == idx {
                app.set_board_selected_square(-1);
                app.set_drill_legal_targets(empty_legal_targets());
                return;
            }
            if square_has_mover_piece(&st.drill_chess, idx as usize) {
                app.set_board_selected_square(idx);
                app.set_drill_legal_targets(legal_targets_model(&st.drill_chess, idx));
                return;
            }
            app.set_board_selected_square(-1);
            app.set_drill_legal_targets(empty_legal_targets());
            let from_sq = index_to_square(sel as usize);
            let to_sq = index_to_square(idx as usize);
            if needs_promotion_choice(&st.drill_chess, &from_sq, &to_sq) {
                let is_white = st.drill_chess.turn() == shakmaty::Color::White;
                st.drill_pending_promo = Some((from_sq, to_sq));
                drop(st);
                app.set_promotion_is_white(is_white);
                app.set_drill_promotion_open(true);
                return;
            }
            let uci_try = format!("{from_sq}{to_sq}");
            let needs_refresh = handle_drill_move(&mut st, &app, &uci_try);
            drop(st);
            if needs_refresh {
                refresh_data_cp();
            }
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_drill_choose_promotion(move |piece: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            app.set_drill_promotion_open(false);
            let mut st = lock_state(&state);
            let Some((from_sq, to_sq)) = st.drill_pending_promo.take() else {
                return;
            };
            let promo = piece.as_str();
            if promo.is_empty() {
                return;
            }
            let uci_try = format!("{from_sq}{to_sq}{promo}");
            let needs_refresh = handle_drill_move(&mut st, &app, &uci_try);
            drop(st);
            if needs_refresh {
                refresh_data_cp();
            }
        });
    }
}

/// Called by course_ctrl after a progress reset: reloads the loaded line (if any) so its
/// mode, unlock state and trackers reflect the reset. Contract hook — the modes worker may
/// extend it but must keep the signature.
pub(crate) fn reload_drill_after_reset(st: &mut AppState, app: &AppWindow) {
    let id = app.get_drill_line_id().to_string();
    if !id.is_empty() {
        clear_drill_session(st, app);
        let _ = load_course_line_for_drill(st, app, &id, false);
    }
}
