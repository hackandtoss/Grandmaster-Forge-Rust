use crate::state::*;
use crate::util::*;
use crate::*;
use db_manager::{EndgameAttempt, EndgameProgress, TrainingEventRecord, TrainingStore};
use forge_core::coach::coach_move;
use forge_core::endgame::{
    builtin_endgame_drills, evaluate_endgame_outcome_with_history, find_drill, EndgameDrill,
    EndgameGoal,
};
use forge_core::service::uuid_now;
use forge_core::tree;
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Position};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;

/// Minimum pacing delay before applying Stockfish's reply so the user's own piece
/// finishes gliding smoothly before the opponent responds.
const ENGINE_REPLY_PACE_MS: u64 = 220;

/// Centipawn threshold (opponent's perspective) above which a `HoldDraw` position is
/// considered clearly losing rather than a held draw.
const HOLD_DRAW_LOSING_CP: i32 = 300;

fn reset_endgame_hints(st: &mut AppState, app: &AppWindow) {
    st.endgame_hint_level = 0;
    st.endgame_hint_uci = None;
    app.set_endgame_hint_level(0);
    app.set_endgame_hint_square(-1);
    app.set_endgame_hint_arrow(slint::SharedString::default());
}

const SETTING_SHOW_EVAL: &str = "endgame_show_eval";

/// Drills passed before attempts were tracked (help used unknown).
fn completed_endgame_ids(db: &db_manager::SqliteStore) -> HashSet<String> {
    let mut completed = HashSet::new();
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT DISTINCT target_id
         FROM training_events
         WHERE kind = 'endgame_drill' AND outcome = 'Passed'",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
            for id in rows.flatten() {
                completed.insert(id);
            }
        }
    }
    completed
}

/// Rebuild the Slint `endgame-drills` model filtered by `endgame-category-filter`
/// and annotated with completion badges from `training_events`.
pub(crate) fn refresh_endgame_list(state: &Arc<Mutex<AppState>>, app: &AppWindow) {
    let raw_filter = app.get_endgame_category_filter().to_string();
    let filter = if raw_filter.trim().is_empty() {
        "All"
    } else {
        raw_filter.as_str()
    };
    let (legacy_passed, progress) = {
        let st = lock_state(state);
        (
            completed_endgame_ids(&st.db),
            st.db.endgame_progress().unwrap_or_default(),
        )
    };
    let entries: Vec<EndgameEntry> = builtin_endgame_drills()
        .iter()
        .filter(|drill| filter == "All" || drill.category.as_str() == filter)
        .map(|drill| EndgameEntry {
            id: slint::SharedString::from(drill.id),
            title: slint::SharedString::from(drill.title),
            category: slint::SharedString::from(drill.category.as_str()),
            goal: slint::SharedString::from(drill.goal.as_str()),
            difficulty: slint::SharedString::from(drill.difficulty),
            completed: progress.get(drill.id).is_some_and(|p| p.mastered),
            helped: progress
                .get(drill.id)
                .map_or(legacy_passed.contains(drill.id), |p| {
                    !p.mastered && (p.passed_with_help || legacy_passed.contains(drill.id))
                }),
            detail: progress
                .get(drill.id)
                .and_then(|p| p.best_accuracy)
                .map(|a| format!("Best {}%", a.round() as u32))
                .unwrap_or_default()
                .into(),
        })
        .collect();
    app.set_endgame_drills(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        entries,
    ))));
}

fn load_endgame_drill(st: &mut AppState, app: &AppWindow, drill_id: &str) {
    let Some(drill) = find_drill(drill_id) else {
        return;
    };
    let Ok(parsed_fen) = drill.fen.parse::<Fen>() else {
        app.set_endgame_status(slint::SharedString::from(
            "Failed to parse endgame drill FEN.",
        ));
        return;
    };
    let Ok(pos) = parsed_fen.into_position::<Chess>(CastlingMode::Standard) else {
        app.set_endgame_status(slint::SharedString::from(
            "Endgame drill position is invalid.",
        ));
        return;
    };

    st.endgame_generation = st.endgame_generation.wrapping_add(1);
    st.endgame_drill_id = Some(drill.id.to_string());
    st.endgame_history = vec![pos.clone()];
    st.endgame_chess = pos;
    st.endgame_plies = 0;
    st.endgame_pending_promo = None;
    st.endgame_run = Default::default();
    reset_endgame_hints(st, app);
    cancel_endgame_anim(app);
    let bridge = app.global::<EndgameBridge>();
    bridge.set_user_side(drill.side.into());
    bridge.set_eval_ratio(0.5);
    bridge.set_eval_label("".into());
    let progress = st
        .db
        .endgame_progress()
        .ok()
        .and_then(|mut m| m.remove(drill.id));
    show_mastery(app, progress.as_ref());
    show_run(st, app);

    let goal_text = match drill.goal {
        EndgameGoal::Win => format!("Play {} · Win", drill.side),
        EndgameGoal::HoldDraw => {
            format!(
                "Play {} · Hold Draw ({} plies)",
                drill.side, drill.draw_target_plies
            )
        }
    };

    app.set_endgame_selected_id(slint::SharedString::from(drill.id));
    app.set_endgame_title(slint::SharedString::from(drill.title));
    app.set_endgame_goal_text(slint::SharedString::from(goal_text));
    app.set_endgame_coach_brief(slint::SharedString::from(drill.coach_brief));
    app.set_endgame_coach_guidance(slint::SharedString::from(format!(
        "Key principle: {}",
        drill.key_principle
    )));
    app.set_endgame_status(slint::SharedString::from(format!(
        "Your move as {}.",
        drill.side
    )));
    app.set_endgame_active(true);
    app.set_endgame_thinking(false);
    app.set_endgame_board_flipped(drill.side == "Black");
    app.set_endgame_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        fen_to_pieces(drill.fen),
    ))));
    app.set_endgame_selected_square(-1);
    app.set_endgame_last_move_from(-1);
    app.set_endgame_last_move_to(-1);
    app.set_endgame_legal_targets(empty_legal_targets());
    app.set_endgame_promotion_open(false);
}

fn finish_endgame_drill(
    st: &mut AppState,
    app: &AppWindow,
    drill: &EndgameDrill,
    passed: bool,
    message: &str,
) {
    st.endgame_generation = st.endgame_generation.wrapping_add(1);
    st.endgame_pending_promo = None;
    reset_endgame_hints(st, app);
    app.set_endgame_active(false);
    app.set_endgame_thinking(false);
    app.set_endgame_promotion_open(false);
    app.set_endgame_selected_square(-1);
    app.set_endgame_legal_targets(empty_legal_targets());
    app.set_endgame_status(slint::SharedString::from(message));

    let run = &st.endgame_run;
    let attempt = EndgameAttempt {
        drill_id: drill.id.to_string(),
        passed,
        hints: run.hints,
        takebacks: run.takebacks,
        user_moves: run.scores.len() as u32,
        accuracy: run.accuracy(),
        optimal_moves: run.optimal_moves,
        created_at: tree::utc_timestamp_str(),
    };
    if let Err(e) = st.db.record_endgame_attempt(&attempt) {
        eprintln!("endgame: could not store the attempt: {e}");
    }
    let progress = st
        .db
        .endgame_progress()
        .ok()
        .and_then(|mut m| m.remove(drill.id));
    show_mastery(app, progress.as_ref());
    show_run(st, app);
    // A takeback can resume a failed drill.
    app.global::<EndgameBridge>()
        .set_can_takeback(!passed && !st.endgame_run.history.is_empty());

    if passed {
        let event = TrainingEventRecord {
            id: format!("evt_{}", uuid_now()),
            user_id: "default_user".to_string(),
            kind: "endgame_drill".to_string(),
            target_id: drill.id.to_string(),
            outcome: "Passed".to_string(),
            score_delta: 20.0,
            created_at: tree::utc_timestamp_str(),
        };
        let _ = st.db.insert_training_event(&event);
        app.set_endgame_coach_guidance(slint::SharedString::from(if attempt.unassisted() {
            format!("Mastered with no help! Key principle: {}", drill.key_principle)
        } else {
            format!(
                "Passed with help. Reset and do it again without hints or takebacks to master it. Key principle: {}",
                drill.key_principle
            )
        }));
    } else {
        app.set_endgame_coach_guidance(slint::SharedString::from(format!(
            "Take your move back or press Reset to try again. Remember: {}",
            drill.key_principle
        )));
    }
}

fn apply_endgame_hint_visual(
    st: &AppState,
    app: &AppWindow,
    drill: &EndgameDrill,
    hint_uci: &str,
    level: u8,
) {
    let guidance = coach_move(&st.endgame_chess, hint_uci, None);
    match level {
        1 => {
            app.set_endgame_hint_square(-1);
            app.set_endgame_hint_arrow(slint::SharedString::default());
            let text = match guidance {
                Some(g) => format!("Idea: {} Principle: {}", g.idea_hint, drill.key_principle),
                None => format!("Principle: {}", drill.key_principle),
            };
            app.set_endgame_coach_guidance(slint::SharedString::from(text));
        }
        2 => {
            if let Some((from_idx, _)) = crate::board_ui::uci_to_indices(hint_uci) {
                app.set_endgame_hint_square(from_idx);
            }
            app.set_endgame_hint_arrow(slint::SharedString::default());
            let text = match guidance {
                Some(g) => format!(
                    "Piece highlighted ({}). {} Principle: {}",
                    g.piece_name, g.idea_hint, drill.key_principle
                ),
                None => format!(
                    "Piece highlighted on the board. Principle: {}",
                    drill.key_principle
                ),
            };
            app.set_endgame_coach_guidance(slint::SharedString::from(text));
        }
        _ => {
            if let Some((from_idx, _)) = crate::board_ui::uci_to_indices(hint_uci) {
                app.set_endgame_hint_square(from_idx);
            }
            let flipped = app.get_endgame_board_flipped();
            let arrow =
                crate::board_ui::piece_shaped_arrow_svg(&st.endgame_chess, hint_uci, flipped);
            app.set_endgame_hint_arrow(slint::SharedString::from(arrow));
            let text = match guidance {
                Some(g) => format!("{} Principle: {}", g.explanation, drill.key_principle),
                None => format!("Play {hint_uci}. Principle: {}", drill.key_principle),
            };
            app.set_endgame_coach_guidance(slint::SharedString::from(text));
        }
    }
}

enum EndgameEngineReply {
    Move { uci: String, opp_cp: Option<i32> },
    Error(String),
}

fn apply_endgame_engine_reply(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data: &RefreshFn,
    expected_gen: u64,
    reply: EndgameEngineReply,
) {
    let Some(app) = app_weak.upgrade() else {
        return;
    };
    let mut st = lock_state(state);
    if st.endgame_generation != expected_gen || !app.get_endgame_active() {
        app.set_endgame_thinking(false);
        return;
    }
    app.set_endgame_thinking(false);

    let Some(drill) = st.endgame_drill_id.as_deref().and_then(find_drill) else {
        return;
    };

    match reply {
        EndgameEngineReply::Move { uci, opp_cp } => {
            let valid_mv = uci
                .parse::<Uci>()
                .ok()
                .and_then(|u| u.to_move(&st.endgame_chess).ok());
            let Some(mv) = valid_mv else {
                app.set_endgame_active(false);
                app.set_endgame_status(slint::SharedString::from(format!(
                    "Engine returned an illegal move ({uci}) — drill paused."
                )));
                return;
            };

            let san = San::from_move(&st.endgame_chess, &mv).to_string();
            let anim_spec = extract_move_anim(&st.endgame_chess, &uci);
            let (from_idx, to_idx) = move_feedback(&st.endgame_chess, &uci);
            st.endgame_chess.play_unchecked(&mv);
            let after = st.endgame_chess.clone();
            st.endgame_history.push(after);
            st.endgame_plies = st.endgame_plies.saturating_add(1);
            reset_endgame_hints(&mut st, &app);

            app.set_endgame_last_move_from(from_idx);
            app.set_endgame_last_move_to(to_idx);
            let fen =
                Fen::from_position(st.endgame_chess.clone(), EnPassantMode::Legal).to_string();
            app.set_endgame_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(&fen),
            ))));
            if let Some(spec) = anim_spec {
                start_endgame_anim(&app, spec);
            }

            if let Some(cp) = opp_cp {
                // `opp_cp` is the engine's own score (it searched with itself to move).
                let engine_white = drill.side != "White";
                show_cp_eval(&app, if engine_white { cp } else { -cp });
            }

            let losing_hold_draw = drill.goal == EndgameGoal::HoldDraw
                && opp_cp.is_some_and(|cp| cp >= HOLD_DRAW_LOSING_CP);
            let effective_draw_target = if losing_hold_draw {
                0
            } else {
                drill.draw_target_plies
            };

            if let Some((passed, msg)) = evaluate_endgame_outcome_with_history(
                &st.endgame_history,
                drill.side,
                drill.goal,
                st.endgame_plies,
                effective_draw_target,
            ) {
                finish_endgame_drill(&mut st, &app, drill, passed, &msg);
                drop(st);
                if passed {
                    refresh_endgame_list(state, &app);
                    refresh_data();
                }
                return;
            }

            if losing_hold_draw {
                app.set_endgame_coach_guidance(slint::SharedString::from(format!(
                    "Watch out — the position is currently losing. Keep defending or hit Reset! Principle: {}",
                    drill.key_principle
                )));
            }

            let status = match drill.goal {
                EndgameGoal::Win => format!("Opponent played {san}. Your move."),
                EndgameGoal::HoldDraw => format!(
                    "Opponent played {san}. Your move ({}/{} plies).",
                    st.endgame_plies, drill.draw_target_plies
                ),
            };
            app.set_endgame_status(slint::SharedString::from(status));
            let chess = st.endgame_chess.clone();
            drop(st);
            crate::line_extras_ctrl::tablebase_show_position(state, app_weak, &chess);
        }
        EndgameEngineReply::Error(err) => {
            app.set_endgame_active(false);
            app.set_endgame_status(slint::SharedString::from(format!(
                "Stockfish unavailable: {err}"
            )));
        }
    }
}

fn trigger_endgame_engine_reply(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data: &RefreshFn,
) {
    let Some(app) = app_weak.upgrade() else {
        return;
    };

    let (expected_gen, fen, sf_path, engine_arc, db_path) = {
        let st = lock_state(state);
        let fen = Fen::from_position(st.endgame_chess.clone(), EnPassantMode::Legal).to_string();
        (
            st.endgame_generation,
            fen,
            st.stockfish_path.clone(),
            st.endgame_engine.clone(),
            st.db_path.clone(),
        )
    };

    app.set_endgame_thinking(true);
    app.set_endgame_status(slint::SharedString::from("Opponent is thinking…"));

    let state_bg = state.clone();
    let app_weak_bg = app_weak.clone();
    let refresh_bg = refresh_data.clone();
    thread::spawn(move || {
        let started = std::time::Instant::now();
        // Tablebase best move (<= 7 pieces) beats the engine; any failure falls through to Stockfish.
        let tb_reply = forge_core::tablebase::chess_from_fen(&fen)
            .and_then(|c| crate::line_extras_ctrl::tablebase_reply(&db_path, &c))
            .map(|(uci, cp)| EndgameEngineReply::Move {
                uci,
                opp_cp: Some(cp),
            });
        let reply = if let Some(r) = tb_reply {
            r
        } else {
            let mut guard = engine_arc.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                match engine_controller::StockfishEngine::new(&sf_path) {
                    Ok(engine) => *guard = Some(engine),
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            apply_endgame_engine_reply(
                                &state_bg,
                                &app_weak_bg,
                                &refresh_bg,
                                expected_gen,
                                EndgameEngineReply::Error(e),
                            );
                        });
                        return;
                    }
                }
            }

            let cfg = engine_controller::AnalysisConfig {
                depth: 10,
                multipv: 1,
            };
            match guard.as_mut() {
                Some(engine) => match engine.analyze_fen(&fen, cfg) {
                    Ok(res) => {
                        let opp_cp = res.variations.first().map(|v| v.score.to_cp_side_to_move());
                        let best = res
                            .variations
                            .first()
                            .and_then(|v| v.pv.first().cloned())
                            .or(if res.bestmove.is_empty() {
                                None
                            } else {
                                Some(res.bestmove)
                            });
                        match best {
                            Some(uci) => EndgameEngineReply::Move { uci, opp_cp },
                            None => EndgameEngineReply::Error(
                                "Engine returned no legal move.".to_string(),
                            ),
                        }
                    }
                    Err(e) => {
                        *guard = None;
                        EndgameEngineReply::Error(e)
                    }
                },
                None => EndgameEngineReply::Error("Engine session unavailable.".to_string()),
            }
        };

        if matches!(reply, EndgameEngineReply::Move { .. }) {
            let elapsed = started.elapsed().as_millis() as u64;
            if elapsed < ENGINE_REPLY_PACE_MS {
                thread::sleep(std::time::Duration::from_millis(
                    ENGINE_REPLY_PACE_MS - elapsed,
                ));
            }
        }

        let _ = slint::invoke_from_event_loop(move || {
            apply_endgame_engine_reply(&state_bg, &app_weak_bg, &refresh_bg, expected_gen, reply);
        });
    });
}

fn handle_endgame_move(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data: &RefreshFn,
    uci_try: &str,
) {
    let Some(app) = app_weak.upgrade() else {
        return;
    };
    let mut st = lock_state(state);
    if !app.get_endgame_active() || app.get_endgame_thinking() {
        return;
    }
    let Some(drill) = st.endgame_drill_id.as_deref().and_then(find_drill) else {
        return;
    };
    let user_turn = (st.endgame_chess.turn() == Color::White) == (drill.side == "White");
    if !user_turn {
        return;
    }

    let mv = uci_try
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(&st.endgame_chess).ok());
    let Some(m) = mv else {
        illegal_feedback();
        app.set_endgame_status(slint::SharedString::from("Illegal move."));
        return;
    };
    let played_uci = Uci::from_move(&m, CastlingMode::Standard).to_string();
    let anim_spec = extract_move_anim(&st.endgame_chess, &played_uci);
    let (from_idx, to_idx) = move_feedback(&st.endgame_chess, &played_uci);
    let fen_before = Fen::from_position(st.endgame_chess.clone(), EnPassantMode::Legal).to_string();
    let judged =
        crate::line_extras_ctrl::tablebase_judge_user_move(&st, &app, &fen_before, &played_uci);
    let snapshot = (st.endgame_chess.clone(), st.endgame_plies);
    st.endgame_run.history.push(snapshot);
    let quality = judged
        .as_ref()
        .and_then(|p| forge_core::tablebase::move_quality(p, &played_uci));
    if st.endgame_run.scores.is_empty() && drill.goal == EndgameGoal::Win {
        st.endgame_run.optimal_moves = judged
            .as_ref()
            .and_then(forge_core::tablebase::mate_in_moves);
    }
    st.endgame_run.scores.push(quality);
    show_run(&st, &app);
    app.global::<EndgameBridge>().set_can_takeback(true);

    st.endgame_chess.play_unchecked(&m);
    let after = st.endgame_chess.clone();
    st.endgame_history.push(after);
    st.endgame_plies = st.endgame_plies.saturating_add(1);
    reset_endgame_hints(&mut st, &app);

    app.set_endgame_last_move_from(from_idx);
    app.set_endgame_last_move_to(to_idx);
    let fen = Fen::from_position(st.endgame_chess.clone(), EnPassantMode::Legal).to_string();
    app.set_endgame_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        fen_to_pieces(&fen),
    ))));
    if let Some(spec) = anim_spec {
        start_endgame_anim(&app, spec);
    }

    // Resolve immediate terminal outcomes (checkmate, stalemate, insufficient material,
    // threefold repetition, 50-move rule) right away.
    // For HoldDraw ply survival, let Stockfish's reply check that the position is non-losing first.
    if st.endgame_chess.is_game_over()
        || forge_core::draw_rules::draw_by_rule(&st.endgame_history).is_some()
    {
        if let Some((passed, msg)) = evaluate_endgame_outcome_with_history(
            &st.endgame_history,
            drill.side,
            drill.goal,
            st.endgame_plies,
            drill.draw_target_plies,
        ) {
            finish_endgame_drill(&mut st, &app, drill, passed, &msg);
            drop(st);
            if passed {
                refresh_endgame_list(state, &app);
                refresh_data();
            }
            return;
        }
    }

    drop(st);
    trigger_endgame_engine_reply(state, app_weak, refresh_data);
}

/// White's share of the eval bar for a centipawn score from White's side.
pub(crate) fn eval_ratio(white_cp: i32) -> f32 {
    1.0 / (1.0 + (-(white_cp as f32) / 250.0).exp())
}

/// "+1.3" / "-0.4" / "M" for mate-range scores.
pub(crate) fn cp_label(white_cp: i32) -> String {
    if white_cp.abs() >= 9_000 {
        if white_cp > 0 { "M" } else { "-M" }.to_string()
    } else {
        format!("{:+.1}", white_cp as f32 / 100.0)
    }
}

fn show_cp_eval(app: &AppWindow, white_cp: i32) {
    let b = app.global::<EndgameBridge>();
    b.set_eval_ratio(eval_ratio(white_cp));
    b.set_eval_label(cp_label(white_cp).into());
}

/// Exact tablebase result on the eval bar: "M5" for a forced mate, "0.0" for a draw.
pub(crate) fn show_tb_eval(
    app: &AppWindow,
    white_to_move: bool,
    pos: &forge_core::tablebase::TbPosition,
) {
    use forge_core::tablebase::Wdl;
    let Some(wdl) = pos.wdl else {
        return;
    };
    // Result for the side to move, then from White's side.
    let stm = match wdl {
        Wdl::Win => 1,
        Wdl::Loss => -1,
        _ => 0,
    };
    let white = if white_to_move { stm } else { -stm };
    let moves = pos
        .dtm
        .filter(|d| *d != 0)
        .map(|d| d.unsigned_abs().div_ceil(2));
    let label = match (white, moves) {
        (0, _) => "0.0".to_string(),
        (w, Some(n)) => format!("{}M{n}", if w < 0 { "-" } else { "" }),
        (w, None) => if w > 0 { "Win" } else { "-Win" }.to_string(),
    };
    let b = app.global::<EndgameBridge>();
    b.set_eval_ratio(match white {
        1 => 1.0,
        -1 => 0.0,
        _ => 0.5,
    });
    b.set_eval_label(label.into());
}

/// "Accuracy 92% · 6 moves (fastest mate: 5)" / help used this run.
pub(crate) fn run_texts(run: &crate::state::EndgameRun) -> (String, String) {
    let moves = run.scores.len();
    let accuracy = if moves == 0 {
        String::new()
    } else {
        let mut t = match run.accuracy() {
            Some(a) => format!("Accuracy {}% · ", a.round() as u32),
            None => String::new(),
        };
        t.push_str(&format!(
            "{moves} move{}",
            if moves == 1 { "" } else { "s" }
        ));
        if let Some(best) = run.optimal_moves {
            t.push_str(&format!(" (fastest mate: {best})"));
        }
        t
    };
    let help = if run.assisted() {
        format!(
            "{} hint{}, {} takeback{}: this run counts as passed with help, not mastered.",
            run.hints,
            if run.hints == 1 { "" } else { "s" },
            run.takebacks,
            if run.takebacks == 1 { "" } else { "s" }
        )
    } else {
        String::new()
    };
    (accuracy, help)
}

fn show_run(st: &AppState, app: &AppWindow) {
    let (accuracy, help) = run_texts(&st.endgame_run);
    let b = app.global::<EndgameBridge>();
    b.set_accuracy(accuracy.into());
    b.set_help_used(help.into());
    b.set_can_takeback(!st.endgame_run.history.is_empty());
}

fn show_mastery(app: &AppWindow, progress: Option<&EndgameProgress>) {
    let (kind, text) = match progress {
        Some(p) if p.mastered => (
            "mastered",
            match p.best_accuracy {
                Some(a) => format!("Mastered · best accuracy {}%", a.round() as u32),
                None => "Mastered".to_string(),
            },
        ),
        Some(p) if p.passed_with_help => (
            "helped",
            "Passed with help. Pass it without hints or takebacks to master it.".to_string(),
        ),
        _ => (
            "",
            "Not mastered yet. Pass it without hints or takebacks to master it.".to_string(),
        ),
    };
    let b = app.global::<EndgameBridge>();
    b.set_mastery(kind.into());
    b.set_mastery_text(text.into());
}

/// Undo the user's last move (and the reply to it). Counts as help.
fn take_back(state: &Arc<Mutex<AppState>>, app_weak: &slint::Weak<AppWindow>) {
    let Some(app) = app_weak.upgrade() else {
        return;
    };
    if app.get_endgame_thinking() {
        return;
    }
    let chess = {
        let mut st = lock_state(state);
        let Some(drill) = st.endgame_drill_id.as_deref().and_then(find_drill) else {
            return;
        };
        let Some((chess, plies)) = st.endgame_run.history.pop() else {
            return;
        };
        st.endgame_run.scores.pop();
        st.endgame_run.takebacks += 1;
        st.endgame_generation = st.endgame_generation.wrapping_add(1);
        st.endgame_chess = chess.clone();
        st.endgame_history.truncate(plies as usize + 1);
        st.endgame_plies = plies;
        st.endgame_pending_promo = None;
        reset_endgame_hints(&mut st, &app);
        cancel_endgame_anim(&app);
        app.set_endgame_active(true);
        app.set_endgame_thinking(false);
        app.set_endgame_promotion_open(false);
        app.set_endgame_selected_square(-1);
        app.set_endgame_legal_targets(empty_legal_targets());
        app.set_endgame_last_move_from(-1);
        app.set_endgame_last_move_to(-1);
        let fen = Fen::from_position(chess.clone(), EnPassantMode::Legal).to_string();
        app.set_endgame_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            fen_to_pieces(&fen),
        ))));
        app.set_endgame_status(slint::SharedString::from(format!(
            "Move taken back. Your move as {}.",
            drill.side
        )));
        show_run(&st, &app);
        chess
    };
    crate::line_extras_ctrl::tablebase_clear(&app, false);
    crate::line_extras_ctrl::tablebase_show_position(state, app_weak, &chess);
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let app_weak = app.as_weak();
    let refresh_data = ctx.refresh_data.clone();

    // Populate the initial endgame drill catalog with completion badges.
    refresh_endgame_list(&state, app);

    // Eval bar on/off (remembered), and takeback.
    {
        let st = lock_state(&state);
        if let Ok(Some(v)) = st.db.get_setting(SETTING_SHOW_EVAL) {
            app.global::<EndgameBridge>().set_show_eval(v != "false");
        }
    }
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.global::<EndgameBridge>().on_toggle_eval(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let b = app.global::<EndgameBridge>();
            let show = !b.get_show_eval();
            b.set_show_eval(show);
            let _ = lock_state(&state)
                .db
                .set_setting(SETTING_SHOW_EVAL, if show { "true" } else { "false" });
        });
    }
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.global::<EndgameBridge>()
            .on_takeback(move || take_back(&state, &app_weak));
    }

    // Filter drills by category
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_endgame_filter_category(move |category: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            app.set_endgame_category_filter(category);
            refresh_endgame_list(&state, &app);
        });
    }

    // Select a drill from the catalog and start immediately
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_endgame_select_drill(move |drill_id: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let chess = {
                let mut st = lock_state(&state);
                load_endgame_drill(&mut st, &app, drill_id.as_str());
                st.endgame_chess.clone()
            };
            crate::line_extras_ctrl::tablebase_clear(&app, false);
            crate::line_extras_ctrl::tablebase_show_position(&state, &app_weak, &chess);
        });
    }

    // Reset the currently selected drill back to its starting FEN
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_endgame_reset_drill(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let chess = {
                let mut st = lock_state(&state);
                let Some(current_id) = st.endgame_drill_id.clone() else {
                    return;
                };
                load_endgame_drill(&mut st, &app, &current_id);
                st.endgame_chess.clone()
            };
            crate::line_extras_ctrl::tablebase_clear(&app, false);
            crate::line_extras_ctrl::tablebase_show_position(&state, &app_weak, &chess);
        });
    }

    // 3-Tier Progressive Hint:
    //   1/3 -> Coach non-spoiler idea + drill key principle
    //   2/3 -> Highlight origin square of best move
    //   3/3 -> Piece-shaped SVG move arrow + full explanation
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_endgame_request_hint(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_endgame_active() || app.get_endgame_thinking() {
                return;
            }

            let (expected_gen, plies_snapshot, next_level, fen, sf_path, hint_busy) = {
                let mut st = lock_state(&state);
                let Some(drill) = st.endgame_drill_id.as_deref().and_then(find_drill) else {
                    return;
                };
                let user_turn =
                    (st.endgame_chess.turn() == Color::White) == (drill.side == "White");
                if !user_turn {
                    return;
                }
                let next_level = (st.endgame_hint_level + 1).min(3);
                if next_level > st.endgame_hint_level {
                    st.endgame_run.hints += 1;
                    show_run(&st, &app);
                }

                if let Some(cached_uci) = st.endgame_hint_uci.clone() {
                    st.endgame_hint_level = next_level;
                    app.set_endgame_hint_level(i32::from(next_level));
                    apply_endgame_hint_visual(&st, &app, drill, &cached_uci, next_level);
                    return;
                }

                let fen =
                    Fen::from_position(st.endgame_chess.clone(), EnPassantMode::Legal).to_string();
                (
                    st.endgame_generation,
                    st.endgame_plies,
                    next_level,
                    fen,
                    st.stockfish_path.clone(),
                    st.endgame_hint_busy.clone(),
                )
            };

            if hint_busy.swap(true, Ordering::SeqCst) {
                return;
            }
            app.set_endgame_coach_guidance(slint::SharedString::from(
                "Coach: Calculating best endgame technique…",
            ));

            let state_bg = state.clone();
            let app_weak_bg = app_weak.clone();
            thread::spawn(move || {
                let _guard = BusyGuard(hint_busy);
                let best_uci = engine_controller::StockfishEngine::new(&sf_path)
                    .ok()
                    .and_then(|mut eng| {
                        eng.analyze_fen(
                            &fen,
                            engine_controller::AnalysisConfig {
                                depth: 10,
                                multipv: 1,
                            },
                        )
                        .ok()
                    })
                    .and_then(|res| {
                        res.variations
                            .first()
                            .and_then(|v| v.pv.first().cloned())
                            .or(if res.bestmove.is_empty() {
                                None
                            } else {
                                Some(res.bestmove)
                            })
                    });

                let _ = slint::invoke_from_event_loop(move || {
                    let Some(app) = app_weak_bg.upgrade() else {
                        return;
                    };
                    let mut st = lock_state(&state_bg);
                    if st.endgame_generation != expected_gen
                        || st.endgame_plies != plies_snapshot
                        || !app.get_endgame_active()
                    {
                        return;
                    }
                    let Some(drill) = st.endgame_drill_id.as_deref().and_then(find_drill) else {
                        return;
                    };
                    if let Some(uci) = best_uci {
                        st.endgame_hint_uci = Some(uci.clone());
                        st.endgame_hint_level = next_level;
                        app.set_endgame_hint_level(i32::from(next_level));
                        apply_endgame_hint_visual(&st, &app, drill, &uci, next_level);
                    } else {
                        app.set_endgame_coach_guidance(slint::SharedString::from(format!(
                            "Coach: Engine unavailable right now. Principle: {}",
                            drill.key_principle
                        )));
                    }
                });
            });
        });
    }

    // Interactive board clicks (click-to-move and drag-to-move) + pawn promotion picker
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data = refresh_data.clone();
        app.on_endgame_click_square(move |idx: i32| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !(0..64).contains(&idx) || !app.get_endgame_active() || app.get_endgame_thinking() {
                return;
            }
            let mut st = lock_state(&state);
            if st.endgame_pending_promo.is_some() {
                return;
            }
            let Some(drill) = st.endgame_drill_id.as_deref().and_then(find_drill) else {
                return;
            };
            let user_turn = (st.endgame_chess.turn() == Color::White) == (drill.side == "White");
            if !user_turn {
                return;
            }
            let sel = app.get_endgame_selected_square();
            if sel == -1 {
                if square_has_mover_piece(&st.endgame_chess, idx as usize) {
                    app.set_endgame_selected_square(idx);
                    app.set_endgame_legal_targets(legal_targets_model(&st.endgame_chess, idx));
                }
                return;
            }
            if sel == idx {
                app.set_endgame_selected_square(-1);
                app.set_endgame_legal_targets(empty_legal_targets());
                return;
            }
            if square_has_mover_piece(&st.endgame_chess, idx as usize) {
                app.set_endgame_selected_square(idx);
                app.set_endgame_legal_targets(legal_targets_model(&st.endgame_chess, idx));
                return;
            }
            app.set_endgame_selected_square(-1);
            app.set_endgame_legal_targets(empty_legal_targets());
            let from_sq = index_to_square(sel as usize);
            let to_sq = index_to_square(idx as usize);
            if needs_promotion_choice(&st.endgame_chess, &from_sq, &to_sq) {
                let is_white = st.endgame_chess.turn() == Color::White;
                st.endgame_pending_promo = Some((from_sq, to_sq));
                drop(st);
                app.set_promotion_is_white(is_white);
                app.set_endgame_promotion_open(true);
                return;
            }
            drop(st);
            let uci_try = format!("{from_sq}{to_sq}");
            handle_endgame_move(&state, &app_weak, &refresh_data, &uci_try);
        });
    }

    // Pawn promotion piece selection
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data = refresh_data.clone();
        app.on_endgame_choose_promotion(move |piece: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            app.set_endgame_promotion_open(false);
            let pending = lock_state(&state).endgame_pending_promo.take();
            let Some((from_sq, to_sq)) = pending else {
                return;
            };
            let promo = piece.as_str();
            if promo.is_empty() {
                return;
            }
            let uci_try = format!("{from_sq}{to_sq}{promo}");
            handle_endgame_move(&state, &app_weak, &refresh_data, &uci_try);
        });
    }
}

#[cfg(test)]
mod run_tests {
    use super::*;
    use crate::state::EndgameRun;

    #[test]
    fn eval_bar_maps_scores() {
        assert!((eval_ratio(0) - 0.5).abs() < 1e-6);
        assert!(eval_ratio(900) > 0.95);
        assert!(eval_ratio(-900) < 0.05);
        assert_eq!(cp_label(130), "+1.3");
        assert_eq!(cp_label(-40), "-0.4");
        assert_eq!(cp_label(10_000), "M");
    }

    #[test]
    fn run_texts_show_accuracy_and_help() {
        let mut run = EndgameRun::default();
        assert_eq!(run_texts(&run), (String::new(), String::new()));
        run.scores = vec![Some(1.0), Some(0.5), None];
        run.optimal_moves = Some(5);
        let (acc, help) = run_texts(&run);
        assert_eq!(acc, "Accuracy 75% · 3 moves (fastest mate: 5)");
        assert!(help.is_empty());
        run.hints = 1;
        assert!(run_texts(&run).1.starts_with("1 hint, 0 takebacks"));
        assert!(run.assisted());
    }
}
