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
    if st.run_mode == RunMode::Practice && st.ply_wrong >= 2 && !st.drill_line_moves.is_empty() {
        st.guided_ply = true;
        apply_guidance(st, app, "Let's walk through this one. ");
    }
    sync_progress(st, app);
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

fn set_mode(st: &mut AppState, app: &AppWindow, mode: RunMode) {
    st.run_mode = mode;
    app.set_drill_mode(slint::SharedString::from(mode.as_str()));
    app.set_drill_next_review(slint::SharedString::default());
}

/// Pushes the progress bar, label, mistake count and streak numbers to the UI.
fn sync_progress(st: &AppState, app: &AppWindow) {
    let total = st.drill_line_moves.len();
    let marks = ply_marks_view(&st.run_marks, st.drill_line_cursor, app.get_drill_active());
    app.set_drill_ply_marks(slint::ModelRc::from(Rc::new(slint::VecModel::from(marks))));
    let queue =
        (st.run_mode == RunMode::Drill).then_some((st.drill_round_index, st.drill_round_total));
    app.set_drill_progress_label(slint::SharedString::from(progress_label(
        st.run_mode.as_str(),
        st.drill_line_cursor,
        total,
        st.run_mistakes,
        st.run_hints,
        queue,
    )));
    crate::line_extras_ctrl::refresh_note(st, app);
    app.set_drill_mistakes(st.run_mistakes as i32);
    app.set_drill_streak(st.drill_streak as i32);
    app.set_drill_streak_round_best(st.drill_streak_round_best as i32);
    app.set_drill_streak_best(st.drill_streak_best as i32);
    app.set_drill_queue_label(slint::SharedString::from(match queue {
        Some((i, n)) if n > 0 => format!("Line {i} of {n}"),
        _ => String::new(),
    }));
}

fn set_mark(st: &mut AppState, idx: usize, mark: u8) {
    if let Some(m) = st.run_marks.get_mut(idx) {
        *m = mark;
    }
}

/// Lesson-style guidance for the expected move: names it, highlights the piece and (if the
/// arrow setting is on) draws the arrow.
fn apply_guidance(st: &mut AppState, app: &AppWindow, lead: &str) {
    let Some(expected) = st.drill_expected.first().cloned() else {
        return;
    };
    app.set_drill_guided(true);
    let expl = coach_move(&st.drill_chess, &expected.uci, expected.comment.as_deref())
        .map(|g| g.explanation)
        .unwrap_or_else(|| format!("{}.", expected.san));
    app.set_drill_coach_guidance(slint::SharedString::from(format!("{lead}Play {expl}")));
    if let Some((from_idx, _)) = crate::board_ui::uci_to_indices(&expected.uci) {
        app.set_drill_hint_square(from_idx);
    }
    if app.get_show_drill_arrows() {
        let arrow = crate::board_ui::piece_shaped_arrow_svg(
            &st.drill_chess,
            &expected.uci,
            app.get_drill_board_flipped(),
        );
        app.set_drill_hint_arrow(slint::SharedString::from(arrow));
    }
}

fn clear_drill_session(st: &mut AppState, app: &AppWindow) {
    st.drill_session_queue.clear();
    st.drill_session_mode = None;
    st.drill_session_total = 0;
    st.drill_session_index = 0;
    st.drill_show_new_hint = false;
    app.set_drill_session_banner(slint::SharedString::default());
}

/// Loads a line with the mode picked automatically (Learn until the lesson is done, then Practice).
pub(crate) fn load_course_line_for_drill(
    st: &mut AppState,
    app: &AppWindow,
    line_id: &str,
    auto_start: bool,
) -> bool {
    load_line(st, app, line_id, None, auto_start)
}

/// `requested`: None = auto-pick; Practice falls back to Learn while the lesson is not done.
fn load_line(
    st: &mut AppState,
    app: &AppWindow,
    line_id: &str,
    requested: Option<RunMode>,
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
    let progress = st.db.line_progress(line_id).ok().flatten();
    let unlocked = progress
        .as_ref()
        .is_some_and(|p| p.lesson_done_at.is_some());
    let review_due = progress
        .as_ref()
        .is_some_and(|p| p.review_due(&tree::local_now_str()));
    let mode = match requested {
        Some(RunMode::Drill) => RunMode::Drill,
        Some(RunMode::Learn) => RunMode::Learn,
        Some(RunMode::Practice) | None if unlocked => RunMode::Practice,
        _ => RunMode::Learn,
    };
    set_mode(st, app, mode);
    st.run_was_review = mode == RunMode::Practice && review_due;
    app.set_drill_next_review(slint::SharedString::default());
    app.set_drill_practice_unlocked(unlocked);
    if mode != RunMode::Drill {
        st.drill_queue.clear();
        st.drill_round_total = 0;
        st.drill_round_index = 0;
        st.drill_streak = 0;
        st.drill_streak_round_best = 0;
        let course = app.get_selected_course_id().to_string();
        st.drill_streak_best = if course.is_empty() {
            0
        } else {
            st.db.drill_best_streak(&course).unwrap_or(0)
        };
    }
    st.run_mistakes = 0;
    st.run_hints = 0;
    st.ply_wrong = 0;
    st.guided_ply = false;
    st.run_marks = vec![0; line_edges.len()];
    app.set_drill_complete_kind(slint::SharedString::default());
    app.set_drill_guided(false);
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
    app.set_drill_instructions(slint::SharedString::from(match mode {
        RunMode::Learn => "Press Start to walk through this line.",
        RunMode::Practice => "Press Start to practice this line from memory.",
        RunMode::Drill => "Drill: play the line from memory.",
    }));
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
    let tip = if mode == RunMode::Learn {
        "The coach will show you each move to play and explain the idea behind it."
    } else if !app.get_hints_enabled() {
        ""
    } else if app.get_show_drill_arrows() {
        "Tip: Hint gives progressive coaching — 1x idea, 2x highlight the piece, 3x move arrow."
    } else {
        "Tip: Hint gives progressive coaching — 1x idea, 2x highlight the piece, 3x name the move."
    };
    app.set_drill_coach_guidance(slint::SharedString::from(tip));
    reset_drill_hints(st, app);
    cancel_drill_anim(app);
    sync_progress(st, app);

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
    st.run_mistakes = 0;
    st.run_hints = 0;
    st.ply_wrong = 0;
    st.guided_ply = false;
    st.run_marks = vec![0; st.drill_line_moves.len()];
    app.set_drill_guided(false);
    app.set_drill_complete_kind(slint::SharedString::default());
    if st.run_mode != RunMode::Drill {
        let line_id = app.get_drill_line_id().to_string();
        if !line_id.is_empty() {
            let _ = st
                .db
                .touch_line_progress(&line_id, &tree::utc_timestamp_str());
        }
    }
    app.set_drill_active(true);
    drill_advance(st, app);
    sync_progress(st, app);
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
        let requested =
            (st.drill_session_mode.as_deref() == Some("learn_new")).then_some(RunMode::Learn);
        if load_line(st, app, &next_id, requested, true) {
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
    sync_progress(st, app);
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
    let line_scoped = !state.drill_line_moves.is_empty();
    // Tree-wide drilling (no loaded line) behaves like Practice.
    let mode = if line_scoped {
        state.run_mode
    } else {
        RunMode::Practice
    };
    let cursor = state.drill_line_cursor;

    if let Some(edge) = matched {
        let hinted = state.drill_hint_level > 0;
        let ungraded = mode == RunMode::Learn || (mode == RunMode::Practice && state.guided_ply);
        let elapsed_ms = state
            .drill_prompt_at
            .take()
            .map(|t| t.elapsed().as_millis() as u64);
        let elapsed = elapsed_ms.map_or(0, |ms| ms / 1000);
        if !ungraded {
            let hesitation = fsrs::drill_hesitation_secs(&state.db);
            if let Err(e) = tree::grade_edge_timed(
                &mut state.db,
                &edge,
                fsrs::drill_rating(true, elapsed, hesitation),
                today_days,
                "drill",
                course_opt,
                line_opt,
                elapsed_ms,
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
        }
        if line_scoped {
            let missed = state.ply_wrong > 0 || hinted;
            set_mark(state, cursor, if missed { 2 } else { 1 });
        }
        if mode == RunMode::Drill {
            state.drill_streak += 1;
            if state.drill_streak > state.drill_streak_round_best {
                state.drill_streak_round_best = state.drill_streak;
                if let Some(course) = course_opt {
                    let best = state
                        .db
                        .record_drill_streak(
                            course,
                            state.drill_streak_round_best,
                            &tree::utc_timestamp_str(),
                        )
                        .unwrap_or(state.drill_streak_best);
                    state.drill_streak_best = best.max(state.drill_streak_best);
                }
            }
        }
        state.ply_wrong = 0;
        state.guided_ply = false;
        app.set_drill_guided(false);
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
        sync_progress(state, app);
        crate::line_extras_ctrl::show_note_in_coach(state, app, &edge);
        let dirty = std::mem::take(&mut state.run_dirty);
        dirty || !app.get_drill_active() || app.get_drill_line_id() != prev_line_id
    } else {
        state.ply_wrong += 1;
        state.run_mistakes += 1;
        if line_scoped {
            set_mark(state, cursor, 2);
        }
        if mode == RunMode::Drill {
            state.drill_streak = 0;
        }
        if mode == RunMode::Learn {
            // The wrong move is not played: the piece stays and the coach repeats the lesson move.
            app.set_board_selected_square(-1);
            app.set_drill_legal_targets(empty_legal_targets());
            illegal_feedback();
            if let Some(expected) = state.drill_expected.first().cloned() {
                // Short lead: the full lesson explanation follows from apply_guidance.
                reset_drill_hints(state, app);
                apply_guidance(
                    state,
                    app,
                    &format!("{played_san} isn't the move in this lesson. Let's try again. "),
                );
                app.set_drill_instructions(slint::SharedString::from(format!(
                    "That is not the lesson move — play {}.",
                    expected.san
                )));
                crate::line_extras_ctrl::show_note_in_coach(state, app, &expected);
            }
            sync_progress(state, app);
            return false;
        }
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
                if let Some(expected) = state.drill_expected.first().cloned() {
                    crate::line_extras_ctrl::show_note_in_coach(state, app, &expected);
                }
                sync_progress(state, app);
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
            let expected = expected.clone();
            crate::line_extras_ctrl::show_note_in_coach(state, app, &expected);
        }
        show_drill_wrong_move(
            state,
            app,
            &m,
            &played_uci,
            "Not in your repertoire — press Try Again to reset the piece.",
        );
        sync_progress(state, app);
        true
    }
}

/// Inside a Smart Session, a lesson finished with a mistake is not done yet, so the
/// same lesson runs again before the session moves on. Practice runs move on either way
/// (a missed review is rescheduled for tomorrow).
fn session_repeats_line(mode: RunMode, clean: bool) -> bool {
    mode == RunMode::Learn && !clean
}

/// End of a loaded line: record the Learn/Practice run, or move on inside a Drill round.
fn finish_line(st: &mut AppState, app: &AppWindow) {
    app.set_drill_guided(false);
    st.guided_ply = false;
    let line_id = app.get_drill_line_id().to_string();
    let now = tree::utc_timestamp_str();
    if st.run_mode == RunMode::Drill {
        let clean = st.run_mistakes == 0;
        if !line_id.is_empty() {
            if let Err(e) = st.db.record_line_mistakes(&line_id, st.run_mistakes, &now) {
                eprintln!("drill: failed to record mistakes for {line_id}: {e}");
            }
            insert_line_run_event(st, &line_id, clean);
        }
        drill_next_in_round(st, app);
        return;
    }
    let (kind, clean) = if st.run_mode == RunMode::Learn {
        (db_manager::LineRunKind::Lesson, st.run_mistakes == 0)
    } else {
        (
            db_manager::LineRunKind::Practice,
            st.run_mistakes == 0 && st.run_hints == 0,
        )
    };
    match st.db.record_line_run(&line_id, kind, clean, &now) {
        Ok(p) => app.set_drill_practice_unlocked(p.lesson_done_at.is_some()),
        Err(e) => eprintln!("drill: failed to record line run for {line_id}: {e}"),
    }
    let mut next_days = None;
    if st.run_mode == RunMode::Practice {
        let today = tree::local_now_str();
        match st.db.schedule_line_review(&line_id, clean, &today) {
            Ok(p) => next_days = p.review_due_in_days(&today),
            Err(e) => eprintln!("drill: failed to schedule review for {line_id}: {e}"),
        }
        if let Err(e) = st.db.record_line_mistakes(&line_id, st.run_mistakes, &now) {
            eprintln!("drill: failed to record mistakes for {line_id}: {e}");
        }
        app.set_drill_next_review(slint::SharedString::from(next_review_text(next_days)));
    }
    insert_line_run_event(st, &line_id, clean);
    st.run_dirty = true;
    if st.drill_session_mode.is_some() {
        if session_repeats_line(st.run_mode, clean)
            && load_line(st, app, &line_id, Some(RunMode::Learn), true)
        {
            app.set_drill_session_banner(slint::SharedString::from(format!(
                "Smart Session: Line {} of {} \u{2014} once more: finish the lesson without a mistake to move on",
                st.drill_session_index, st.drill_session_total
            )));
            return;
        }
        start_next_smart_session_line(st, app);
        return;
    }
    let review = st.run_mode == RunMode::Practice && st.run_was_review;
    let (kind_str, msg) = match (st.run_mode, clean) {
        (RunMode::Learn, true) => (
            "lesson-clean",
            "Lesson complete \u{2014} Practice is unlocked.".to_string(),
        ),
        (RunMode::Learn, false) => (
            "lesson-retry",
            "Finish the lesson without a mistake to complete it.".to_string(),
        ),
        (_, true) if review => ("practice-clean", review_result_message(true, next_days)),
        (_, false) if review => ("practice-retry", review_result_message(false, next_days)),
        (_, true) => (
            "practice-clean",
            "Practiced \u{2014} no mistakes, no hints.".to_string(),
        ),
        (_, false) => (
            "practice-retry",
            "Complete it without a mistake to mark it practiced.".to_string(),
        ),
    };
    reset_drill_hints(st, app);
    app.set_drill_active(false);
    app.set_drill_line_complete(true);
    app.set_drill_complete_kind(slint::SharedString::from(kind_str));
    app.set_drill_run_review(review);
    app.set_drill_instructions(slint::SharedString::from(msg));
    sync_progress(st, app);
}

/// One `line_run` training event per finished run (Learn, Practice, each Drill line).
fn insert_line_run_event(st: &mut AppState, line_id: &str, clean: bool) {
    let review = st.run_mode == RunMode::Practice && st.run_was_review;
    let event = TrainingEventRecord {
        id: format!("evt_{}", uuid_now()),
        user_id: "default_user".to_string(),
        kind: db_manager::LINE_RUN_EVENT.to_string(),
        target_id: line_id.to_string(),
        outcome: db_manager::line_run_outcome(st.run_mode.as_str(), clean, review).to_string(),
        score_delta: if clean { 10.0 } else { 0.0 },
        created_at: tree::utc_timestamp_str(),
    };
    let _ = st.db.insert_training_event(&event);
}

/// Plays the next line of the Drill round, or shows the round summary when the queue is empty.
fn drill_next_in_round(st: &mut AppState, app: &AppWindow) {
    while !st.drill_queue.is_empty() {
        let id = st.drill_queue.remove(0);
        st.drill_round_index += 1;
        if load_line(st, app, &id, Some(RunMode::Drill), true) {
            return;
        }
    }
    reset_drill_hints(st, app);
    app.set_drill_active(false);
    app.set_drill_line_complete(true);
    app.set_drill_has_next_line(false);
    app.set_drill_complete_kind(slint::SharedString::from("drill-done"));
    app.set_drill_instructions(slint::SharedString::from(format!(
        "Drill complete — best streak this round: {}.",
        st.drill_streak_round_best
    )));
    sync_progress(st, app);
}

/// Starts a Drill round over every lesson-done line of the selected course.
pub(crate) fn start_course_drill(st: &mut AppState, app: &AppWindow) {
    let course = app.get_selected_course_id().to_string();
    let weak = app.get_drill_order() == "weak";
    let mut ids = if course.is_empty() {
        Vec::new()
    } else if weak {
        st.db.weak_line_ids(&course).unwrap_or_default()
    } else {
        st.db.drillable_line_ids(&course).unwrap_or_default()
    };
    if ids.is_empty() && weak {
        let msg = "No weak spots yet \u{2014} lines you miss in Practice or Drill show up here.";
        app.set_drill_coach_guidance(slint::SharedString::from(msg));
        app.set_drill_instructions(slint::SharedString::from(msg));
        app.set_drill_mode(slint::SharedString::from(st.run_mode.as_str()));
        return;
    }
    if ids.is_empty() {
        let msg = "Finish at least one lesson in this course to unlock Drill.";
        app.set_drill_coach_guidance(slint::SharedString::from(msg));
        app.set_drill_instructions(slint::SharedString::from(msg));
        app.set_drill_mode(slint::SharedString::from(st.run_mode.as_str()));
        return;
    }
    if !weak {
        shuffle_with(&mut ids, &mut XorShift64::from_clock());
    }
    clear_drill_session(st, app);
    st.drill_round_total = ids.len();
    st.drill_round_index = 0;
    st.drill_queue = ids;
    st.drill_streak = 0;
    st.drill_streak_round_best = 0;
    st.drill_streak_best = st.db.drill_best_streak(&course).unwrap_or(0);
    set_mode(st, app, RunMode::Drill);
    app.set_drill_complete_kind(slint::SharedString::default());
    drill_next_in_round(st, app);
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
                    "Move {} of {}",
                    state.drill_line_cursor + 1,
                    total_plies
                )));
                let mut prompt = match &last_opp_san {
                    Some(san) => format!("Opponent played {san}. Your move."),
                    None => "Your move.".to_string(),
                };
                let opp_note = last_opp_san
                    .as_ref()
                    .map(|san| format!("Opponent replies {san}. "))
                    .unwrap_or_default();
                if state.drill_show_new_hint
                    && fresh_edge.srs_reps == 0
                    && fresh_edge.fsrs_last_review.is_none()
                {
                    prompt.push_str(&format!(" New move hint: try {}", fresh_edge.san));
                }
                app.set_drill_instructions(slint::SharedString::from(prompt));
                state.drill_expected = vec![fresh_edge];
                state.drill_prompt_at = Some(std::time::Instant::now());
                if state.run_mode == RunMode::Learn || state.guided_ply {
                    apply_guidance(state, app, &opp_note);
                } else {
                    app.set_drill_guided(false);
                    app.set_drill_coach_guidance(slint::SharedString::from(
                        opp_note.trim().to_string(),
                    ));
                }
                return;
            }
            // Opponent's move in this line: auto-play it and advance cursor.
            if let Ok(uci) = fresh_edge.uci.parse::<shakmaty::uci::Uci>() {
                if let Ok(m) = uci.to_move(&state.drill_chess) {
                    last_opp_san = Some(San::from_move(&state.drill_chess, &m).to_string());
                    let anim_spec = extract_move_anim(&state.drill_chess, &fresh_edge.uci);
                    let (from_idx, to_idx) = move_feedback(&state.drill_chess, &fresh_edge.uci);
                    state.drill_chess.play_unchecked(&m);
                    let opp_idx = state.drill_line_cursor;
                    set_mark(state, opp_idx, 3);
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
        finish_line(state, app);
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
            if st.run_mode == RunMode::Drill {
                start_course_drill(&mut st, &app);
                return;
            }
            clear_drill_session(&mut st, &app);
            let mode = st.run_mode;
            let _ = load_line(&mut st, &app, &line_id, Some(mode), true);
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
            if st.run_mode == RunMode::Drill {
                start_course_drill(&mut st, &app);
            } else {
                start_loaded_drill(&mut st, &app);
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_start_course_drill(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            start_course_drill(&mut st, &app);
        });
    }
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_drill_start_practice(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let line_id = app.get_drill_line_id().to_string();
            if line_id.is_empty() {
                return;
            }
            let mut st = lock_state(&state);
            clear_drill_session(&mut st, &app);
            let _ = load_line(&mut st, &app, &line_id, Some(RunMode::Practice), true);
        });
    }
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_set_drill_mode(move |mode: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            let line_id = app.get_drill_line_id().to_string();
            match mode.as_str() {
                "drill" => start_course_drill(&mut st, &app),
                "practice" => {
                    if !app.get_drill_practice_unlocked() {
                        let msg = "Finish this lesson without a mistake to unlock Practice.";
                        app.set_drill_coach_guidance(slint::SharedString::from(msg));
                        app.set_drill_instructions(slint::SharedString::from(msg));
                        app.set_drill_mode(slint::SharedString::from(st.run_mode.as_str()));
                    } else if line_id.is_empty() {
                        set_mode(&mut st, &app, RunMode::Practice);
                    } else {
                        clear_drill_session(&mut st, &app);
                        let _ = load_line(&mut st, &app, &line_id, Some(RunMode::Practice), false);
                    }
                }
                _ => {
                    if line_id.is_empty() {
                        set_mode(&mut st, &app, RunMode::Learn);
                    } else {
                        clear_drill_session(&mut st, &app);
                        let _ = load_line(&mut st, &app, &line_id, Some(RunMode::Learn), false);
                    }
                }
            }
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
            // Learn already walks through every move.
            if st.run_mode == RunMode::Learn && !st.drill_line_moves.is_empty() {
                return;
            }
            let Some(expected) = st.drill_expected.first().cloned() else {
                return;
            };
            if st.drill_hint_level == 0 {
                st.run_hints += 1;
                sync_progress(&st, &app);
            }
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
        st.drill_queue.clear();
        // Auto-picks Learn or Practice from the (possibly reset) progress.
        let _ = load_line(st, app, &id, None, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_repeats_a_lesson_finished_with_a_mistake() {
        assert!(session_repeats_line(RunMode::Learn, false));
        assert!(!session_repeats_line(RunMode::Learn, true));
        assert!(!session_repeats_line(RunMode::Practice, false));
        assert!(!session_repeats_line(RunMode::Practice, true));
    }
}
