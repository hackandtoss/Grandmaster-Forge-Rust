use crate::review_ctrl::update_review_eval_bar;
use crate::state::*;
use crate::util::*;
use crate::*;
use forge_core::service::side_to_move_label;
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Position};
use slint::Model;
use std::rc::Rc;

pub(crate) fn clear_review_hints(st: &mut AppState, app: &AppWindow) {
    st.review_hint_level = 0;
    app.set_review_hint_level(0);
    app.set_review_hint_square(-1);
    app.set_review_hint_arrow(slint::SharedString::default());
    app.set_review_hint_text(slint::SharedString::default());
}

fn resolve_retry_target_side(st: &AppState, app: &AppWindow, for_opponent: bool) -> Option<String> {
    let gid = app.get_selected_game_id().to_string();
    if gid.is_empty() {
        return None;
    }
    let game = st.db.get_game_by_id(&gid).ok().flatten()?;
    let my_side = crate::dashboard_ctrl::resolve_game_user_side(
        &game.white,
        &game.black,
        app.get_lichess_username().as_str(),
        app.get_chesscom_username().as_str(),
    )?;
    if for_opponent {
        Some(if my_side == "White" {
            "Black".to_string()
        } else {
            "White".to_string()
        })
    } else {
        Some(my_side)
    }
}

pub(crate) fn enter_retry_mistake_from(
    st: &mut AppState,
    app: &AppWindow,
    start_idx: usize,
    wrap: bool,
    side_filter: Option<&str>,
) -> bool {
    let classes = app.get_selected_game_classes();
    let len = classes.row_count();
    if len == 0 {
        return false;
    }
    let mut candidate_indices: Vec<usize> = (start_idx.min(len)..len).collect();
    if wrap {
        candidate_indices.extend(0..start_idx.min(len));
    }
    for i in candidate_indices {
        let class = classes.row_data(i).unwrap_or_default();
        if !is_retryable_mistake_class(class.as_str()) {
            continue;
        }
        let Some(fen_before) = app.get_selected_game_before_fens().row_data(i) else {
            continue;
        };
        let mover_side = side_to_move_label(&fen_before);
        if let Some(req_side) = side_filter {
            if mover_side != req_side {
                continue;
            }
        }
        let Ok(parsed) = fen_before.as_str().parse::<Fen>() else {
            continue;
        };
        let Ok(pos) = parsed.into_position::<Chess>(CastlingMode::Standard) else {
            continue;
        };
        let best_uci = app
            .get_selected_game_best_ucis()
            .row_data(i)
            .unwrap_or_default()
            .to_string();
        let played_uci = app
            .get_selected_game_played_ucis()
            .row_data(i)
            .unwrap_or_default()
            .to_string();
        let played_san = app
            .get_selected_game_moves()
            .row_data(i)
            .unwrap_or_default()
            .to_string();

        st.review_retry_chess = pos;
        st.review_retry_best_uci = best_uci;
        st.review_retry_played_uci = played_uci;
        st.review_retry_solved = false;
        st.review_retry_wrong_attempt = false;
        st.review_retry_pending_promo = None;
        clear_review_hints(st, app);
        app.set_review_followup_active(false);

        app.set_retry_mistake_active(true);
        app.set_retry_mistake_wrong_attempt(false);
        app.set_retry_mistake_ply_index(i as i32);
        app.set_selected_move_index(i as i32);
        // Orient board to the side we are retrying (automatically flips when fixing opponent's mistakes!).
        app.set_review_board_flipped(mover_side == "Black");
        app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            fen_to_pieces(&fen_before),
        ))));
        sync_review_captured_pieces(app, &fen_before);
        app.set_review_best_arrow(slint::SharedString::default());
        app.set_review_played_arrow(slint::SharedString::default());
        app.set_review_selected_square(-1);
        app.set_review_legal_targets(empty_legal_targets());
        app.set_review_promotion_open(false);

        if i > 0 {
            let prev_uci = app
                .get_selected_game_played_ucis()
                .row_data(i - 1)
                .unwrap_or_default();
            if let Some((lf, lt)) = board_ui::uci_to_indices(&prev_uci) {
                app.set_review_last_move_from(lf);
                app.set_review_last_move_to(lt);
            } else {
                app.set_review_last_move_from(-1);
                app.set_review_last_move_to(-1);
            }
        } else {
            app.set_review_last_move_from(-1);
            app.set_review_last_move_to(-1);
        }

        crate::live_ctrl::review_cursor_changed(fen_before.to_string());
        update_review_eval_bar(app, i as i32 - 1);
        app.set_selected_move_eval(slint::SharedString::from(format!("Retry mode ({class})")));
        app.set_selected_move_best(slint::SharedString::from(
            "Find the best move on the board (or click Hint)…",
        ));
        app.set_selected_move_motif(slint::SharedString::default());
        app.set_selected_move_note(slint::SharedString::default());
        let side_tag = if app.get_retry_mistake_side_mode().as_str() == "opponent" {
            "Opponent's Mistake"
        } else {
            "Your Mistake"
        };
        app.set_retry_mistake_status(slint::SharedString::from(format!(
            "{side_tag} · Move {} ({class}): {mover_side} to move — find a better move than {played_san}!",
            (i / 2) + 1
        )));
        return true;
    }
    false
}

pub(crate) fn handle_review_retry_move(st: &mut AppState, app: &AppWindow, uci_try: &str) {
    let mv = uci_try
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(&st.review_retry_chess).ok());
    let Some(m) = mv else {
        app.set_retry_mistake_status(slint::SharedString::from(
            "Illegal move — select one of your pieces and a legal destination.",
        ));
        return;
    };
    let played_uci = Uci::from_move(&m, CastlingMode::Standard).to_string();
    let played_san = San::from_move(&st.review_retry_chess, &m).to_string();
    let anim_spec = extract_move_anim(&st.review_retry_chess, &played_uci);
    let mut next_pos = st.review_retry_chess.clone();
    next_pos.play_unchecked(&m);

    let is_correct = (!st.review_retry_best_uci.is_empty()
        && played_uci.eq_ignore_ascii_case(&st.review_retry_best_uci))
        || next_pos.is_checkmate();
    crate::review_session::checklist_attempt(
        app.get_retry_mistake_ply_index(),
        is_correct,
        st.review_hint_level > 0,
    );

    if is_correct {
        let before_pos = st.review_retry_chess.clone();
        st.review_retry_chess = next_pos;
        st.review_retry_solved = true;
        st.review_retry_wrong_attempt = false;
        app.set_retry_mistake_wrong_attempt(false);
        clear_review_hints(st, app);
        let fen = shakmaty::fen::Fen::from_position(
            st.review_retry_chess.clone(),
            shakmaty::EnPassantMode::Legal,
        )
        .to_string();
        crate::live_ctrl::review_cursor_changed(fen.clone());
        app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            fen_to_pieces(&fen),
        ))));
        sync_review_captured_pieces(app, &fen);
        app.set_review_played_arrow(slint::SharedString::default());
        if let Some((from_idx, to_idx)) = board_ui::uci_to_indices(&played_uci) {
            app.set_review_last_move_from(from_idx);
            app.set_review_last_move_to(to_idx);
            let flipped = app.get_review_board_flipped();
            app.set_review_best_arrow(slint::SharedString::from(board_ui::piece_shaped_arrow_svg(
                &before_pos,
                &played_uci,
                flipped,
            )));
        }
        if let Some(spec) = anim_spec {
            start_review_anim(app, spec);
        }
        app.set_retry_mistake_status(slint::SharedString::from(format!(
            "Correct! {played_san} is the winning continuation. Click Next or Exit."
        )));
    } else {
        // Visibly move & animate the piece to the attempted square so the user sees their move,
        // keep `st.review_retry_chess` at the pre-move position, and prompt them to click Try Again.
        let wrong_fen =
            shakmaty::fen::Fen::from_position(next_pos, shakmaty::EnPassantMode::Legal).to_string();
        st.review_retry_wrong_attempt = true;
        app.set_retry_mistake_wrong_attempt(true);
        app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            fen_to_pieces(&wrong_fen),
        ))));
        sync_review_captured_pieces(app, &wrong_fen);
        if let Some((from_idx, to_idx)) = board_ui::uci_to_indices(&played_uci) {
            app.set_review_last_move_from(from_idx);
            app.set_review_last_move_to(to_idx);
            let flipped = app.get_review_board_flipped();
            app.set_review_played_arrow(slint::SharedString::from(
                board_ui::piece_shaped_arrow_svg(&st.review_retry_chess, &played_uci, flipped),
            ));
        }
        if let Some(spec) = anim_spec {
            start_review_anim(app, spec);
        }
        let msg = if played_uci.eq_ignore_ascii_case(&st.review_retry_played_uci) {
            format!(
                "That was the {played_san} mistake played in the game — click Try Again to find a stronger move!"
            )
        } else {
            format!(
                "Not quite ({played_san}) — click Try Again to reset the piece and try another move!"
            )
        };
        app.set_retry_mistake_status(slint::SharedString::from(msg));
    }
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let app_weak = app.as_weak();

    // Game Review interactive "Retry My Mistakes" mode — starts AT the currently selected
    // ply (not cur + 1) so clicking Retry on your 2nd Miss retries THAT exact miss!
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_start_retry_mistakes(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            let target_side = resolve_retry_target_side(&st, &app, false);
            st.review_retry_side_filter = target_side.clone();
            app.set_retry_mistake_side_mode(slint::SharedString::from("mine"));
            let cur = app.get_selected_move_index();
            let start = if cur < 0 { 0 } else { cur as usize };
            if !enter_retry_mistake_from(&mut st, &app, start, true, target_side.as_deref()) {
                app.set_retry_mistake_active(false);
                app.set_retry_mistake_status(slint::SharedString::from(
                    "No Miss, Mistake, or Blunder plies found for your side — run Analyze Game first or try Fix Opp.",
                ));
            }
        });
    }

    // Game Review interactive "Fix Opponent's Mistakes" mode
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_start_retry_opponent(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            let target_side = resolve_retry_target_side(&st, &app, true);
            st.review_retry_side_filter = target_side.clone();
            app.set_retry_mistake_side_mode(slint::SharedString::from("opponent"));
            let cur = app.get_selected_move_index();
            let start = if cur < 0 { 0 } else { cur as usize };
            if !enter_retry_mistake_from(&mut st, &app, start, true, target_side.as_deref()) {
                app.set_retry_mistake_active(false);
                app.set_retry_mistake_status(slint::SharedString::from(
                    "Opponent had no Miss, Mistake, or Blunder plies in this game!",
                ));
            }
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_next_mistake(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            let cur = app.get_retry_mistake_ply_index();
            let start = if cur < 0 { 0 } else { (cur + 1) as usize };
            let side_filter = st.review_retry_side_filter.clone();
            if !enter_retry_mistake_from(&mut st, &app, start, false, side_filter.as_deref()) {
                let msg = crate::review_session::checklist_done(&app, &st).unwrap_or_else(|| {
                    "All mistakes reviewed! Click Exit to return to the game timeline.".to_string()
                });
                app.set_retry_mistake_status(slint::SharedString::from(msg));
            }
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_retry_try_again(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_retry_mistake_active() {
                return;
            }
            let (fen_before, ply_idx) = {
                let mut st = lock_state(&state);
                st.review_retry_wrong_attempt = false;
                st.review_retry_pending_promo = None;
                let fen = shakmaty::fen::Fen::from_position(
                    st.review_retry_chess.clone(),
                    shakmaty::EnPassantMode::Legal,
                )
                .to_string();
                (fen, app.get_retry_mistake_ply_index())
            };
            cancel_review_anim(&app);
            app.set_retry_mistake_wrong_attempt(false);
            app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(&fen_before),
            ))));
            sync_review_captured_pieces(&app, &fen_before);
            app.set_review_selected_square(-1);
            app.set_review_legal_targets(empty_legal_targets());
            app.set_review_promotion_open(false);
            app.set_review_played_arrow(slint::SharedString::default());
            if ply_idx > 0 {
                let prev_uci = app
                    .get_selected_game_played_ucis()
                    .row_data((ply_idx - 1) as usize)
                    .unwrap_or_default();
                if let Some((lf, lt)) = board_ui::uci_to_indices(&prev_uci) {
                    app.set_review_last_move_from(lf);
                    app.set_review_last_move_to(lt);
                } else {
                    app.set_review_last_move_from(-1);
                    app.set_review_last_move_to(-1);
                }
            } else {
                app.set_review_last_move_from(-1);
                app.set_review_last_move_to(-1);
            }
            app.set_retry_mistake_status(slint::SharedString::from(
                "Position reset — try another move (or click Hint)!",
            ));
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_exit_retry(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            {
                let mut st = lock_state(&state);
                st.review_retry_pending_promo = None;
                st.review_retry_solved = false;
                st.review_retry_wrong_attempt = false;
                st.review_retry_side_filter = None;
                clear_review_hints(&mut st, &app);
            }
            crate::review_session::checklist_cancel();
            let idx = app.get_selected_move_index();
            app.set_retry_mistake_active(false);
            app.set_retry_mistake_wrong_attempt(false);
            app.set_retry_mistake_status(slint::SharedString::default());
            app.set_review_selected_square(-1);
            app.set_review_legal_targets(empty_legal_targets());
            app.set_review_promotion_open(false);
            app.invoke_select_game_move(idx);
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_click_square(move |idx: i32| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_retry_mistake_active() {
                // Not in retry mode: clicks drive the live-analysis sideline.
                crate::live_ctrl::sideline_click(&app, idx);
                return;
            }
            let mut st = lock_state(&state);
            if st.review_retry_solved
                || st.review_retry_wrong_attempt
                || st.review_retry_pending_promo.is_some()
            {
                return;
            }
            let sel = app.get_review_selected_square();
            if sel == -1 {
                if square_has_mover_piece(&st.review_retry_chess, idx as usize) {
                    app.set_review_selected_square(idx);
                    app.set_review_legal_targets(legal_targets_model(&st.review_retry_chess, idx));
                }
                return;
            }
            if sel == idx {
                app.set_review_selected_square(-1);
                app.set_review_legal_targets(empty_legal_targets());
                return;
            }
            if square_has_mover_piece(&st.review_retry_chess, idx as usize) {
                app.set_review_selected_square(idx);
                app.set_review_legal_targets(legal_targets_model(&st.review_retry_chess, idx));
                return;
            }
            app.set_review_selected_square(-1);
            app.set_review_legal_targets(empty_legal_targets());
            let from_sq = index_to_square(sel as usize);
            let to_sq = index_to_square(idx as usize);
            if needs_promotion_choice(&st.review_retry_chess, &from_sq, &to_sq) {
                let is_white = st.review_retry_chess.turn() == shakmaty::Color::White;
                st.review_retry_pending_promo = Some((from_sq, to_sq));
                drop(st);
                app.set_promotion_is_white(is_white);
                app.set_review_promotion_open(true);
                return;
            }
            let uci_try = format!("{from_sq}{to_sq}");
            handle_review_retry_move(&mut st, &app, &uci_try);
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_choose_promotion(move |piece: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_retry_mistake_active() {
                crate::live_ctrl::sideline_choose_promotion(&app, piece.as_str());
                return;
            }
            app.set_review_promotion_open(false);
            let mut st = lock_state(&state);
            let Some((from_sq, to_sq)) = st.review_retry_pending_promo.take() else {
                return;
            };
            let promo = piece.as_str();
            if promo.is_empty() {
                return;
            }
            let uci_try = format!("{from_sq}{to_sq}{promo}");
            handle_review_retry_move(&mut st, &app, &uci_try);
        });
    }
}
