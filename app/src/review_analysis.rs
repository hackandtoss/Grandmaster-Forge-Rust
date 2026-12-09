use crate::review_ctrl::{accuracy_summary_text, review_stat_entries};
use crate::state::*;
use crate::util::*;
use crate::*;
use db_manager::{TrainingEventRecord, TrainingStore};
use forge_core::service::{engine_notice, fnv1a_64, side_to_move_label};
use forge_core::tree;
use slint::Model;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;

pub(crate) fn analysis_complete_text(classified: usize, notice: Option<&str>) -> String {
    match notice {
        Some(notice) => format!("Analysis complete: {classified} moves classified. {notice}"),
        None => format!("Analysis complete: {classified} moves classified."),
    }
}

pub(crate) fn coach_brief_summary(
    accuracy: Option<f32>,
    positions: &[db_manager::PositionRecord],
    user_side: Option<&str>,
) -> String {
    let user_positions: Vec<&db_manager::PositionRecord> = positions
        .iter()
        .filter(|pos| match user_side {
            Some(s) => side_to_move_label(&pos.fen) == s,
            None => true,
        })
        .collect();
    if user_positions.is_empty() {
        return "Click Deep Game Review for full move-by-move coaching.".to_string();
    }
    let blunders = user_positions
        .iter()
        .filter(|p| p.mistake_class.as_deref() == Some("Blunder"))
        .count();
    let mistakes = user_positions
        .iter()
        .filter(|p| p.mistake_class.as_deref() == Some("Mistake"))
        .count();
    let brilliants = user_positions
        .iter()
        .filter(|p| p.mistake_class.as_deref() == Some("Brilliant"))
        .count();
    let greats = user_positions
        .iter()
        .filter(|p| p.mistake_class.as_deref() == Some("Great"))
        .count();

    let worst = user_positions
        .iter()
        .filter(|p| {
            matches!(
                p.mistake_class.as_deref(),
                Some("Blunder" | "Mistake" | "Miss")
            )
        })
        .max_by_key(|p| p.centipawn_loss.unwrap_or(0));

    let mut parts = Vec::new();
    if let Some(acc) = accuracy {
        if acc >= 85.0 {
            parts.push(format!("Sharp game ({acc:.0}% accuracy)!"));
        } else if acc >= 70.0 {
            parts.push(format!("Solid play ({acc:.0}% accuracy)."));
        } else {
            parts.push(format!(
                "Tough battle ({acc:.0}% accuracy) — great material to study."
            ));
        }
    }
    if brilliants > 0 || greats > 0 {
        parts.push(format!(
            "Highlights: {} brilliant, {} great move(s).",
            brilliants, greats
        ));
    }
    if let Some(w) = worst {
        let move_no = w.ply.div_ceil(2);
        let cls = w.mistake_class.as_deref().unwrap_or("Error");
        let note = w
            .tactical_note
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Review the engine's best continuation here.");
        parts.push(format!("Key moment — Move {move_no} ({cls}): {note}"));
    } else if blunders == 0 && mistakes == 0 {
        parts.push("Zero mistakes or blunders — very clean conversion!".to_string());
    }
    parts.join(" ")
}

/// Analyze every stored position of `game_id` on a background thread at quick depth (8).
pub(crate) fn analyze_game_in_background(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data_cp: &RefreshFn,
    game_id: &str,
    white: &str,
    black: &str,
) {
    analyze_game_in_background_with_depth(
        state,
        app_weak,
        refresh_data_cp,
        game_id,
        white,
        black,
        8,
    );
}

/// Analyze every stored position of `game_id` on a background thread at a chosen depth
/// (e.g., 8 for Quick Analysis popup, 16 for Deep Game Review).
pub(crate) fn analyze_game_in_background_with_depth(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data_cp: &RefreshFn,
    game_id: &str,
    white: &str,
    black: &str,
    depth: u32,
) {
    let (sf_path, analyzing_set, db_path) = {
        let st = lock_state(state);
        (
            st.stockfish_path.clone(),
            st.analyzing_games.clone(),
            st.db_path.clone(),
        )
    };
    {
        let mut active = analyzing_set.lock().unwrap_or_else(|e| e.into_inner());
        if !active.insert(game_id.to_string()) {
            if let Some(app) = app_weak.upgrade() {
                app.set_review_status(slint::SharedString::from(
                    "Analysis already in progress for this game…",
                ));
            }
            return;
        }
    }
    let guard = GameAnalysisGuard {
        set: analyzing_set,
        game_id: game_id.to_string(),
    };
    let refresh_thread = refresh_data_cp.clone();
    let game_id_thread = game_id.to_string();
    let app_weak_thread = app_weak.clone();
    let white = white.to_string();
    let black = black.to_string();

    thread::spawn(move || {
        let _guard = guard;
        let mut svc =
            match forge_core::service::ForgeService::open_existing(&db_path, Some(&sf_path)) {
                Ok(service) => service,
                Err(e) => {
                    let app_weak_error = app_weak_thread.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = app_weak_error.upgrade() {
                            app.set_review_status(slint::SharedString::from(format!(
                                "Database open failed: {e}"
                            )));
                        }
                    });
                    return;
                }
            };

        let app_weak_start = app_weak_thread.clone();
        let game_id_start = game_id_thread.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = app_weak_start.upgrade() {
                app.set_review_analyzing(true);
                app.set_review_analysis_progress(0.0);
                app.set_review_analysis_done_banner(slint::SharedString::default());
                app.set_review_analysis_progress_text(slint::SharedString::from(format!(
                    "Starting Stockfish analysis (D{depth})..."
                )));
                let user_busy = app.get_review_in_sideline() || app.get_retry_mistake_active();
                if !user_busy && app.get_selected_game_id().as_str() == game_id_start.as_str() {
                    cancel_review_anim(&app);
                    let start_fen = app.get_selected_game_start_fen().to_string();
                    app.set_selected_move_index(-1);
                    app.set_review_last_move_from(-1);
                    app.set_review_last_move_to(-1);
                    app.set_review_best_arrow(slint::SharedString::default());
                    app.set_review_played_arrow(slint::SharedString::default());
                    app.set_review_followup_available(false);
                    app.set_review_followup_active(false);
                    // Clear stale ratings/classes/graph/accuracy from any prior review so
                    // Deep Analysis starts from a clean slate instead of showing old badges.
                    let existing_pairs = app.get_selected_game_move_pairs();
                    let cleared_pairs: Vec<MovePairEntry> = (0..existing_pairs.row_count())
                        .filter_map(|i| existing_pairs.row_data(i))
                        .map(|mut p| {
                            p.white_class = slint::SharedString::default();
                            p.black_class = slint::SharedString::default();
                            p
                        })
                        .collect();
                    app.set_selected_game_move_pairs(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(cleared_pairs),
                    )));
                    let ply_count = app.get_selected_game_moves().row_count();
                    app.set_selected_game_classes(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(vec![slint::SharedString::default(); ply_count]),
                    )));
                    app.set_selected_game_losses(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(vec![slint::SharedString::default(); ply_count]),
                    )));
                    app.set_selected_game_graph_markers(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(Vec::<EvalGraphMarker>::new()),
                    )));
                    app.set_selected_game_eval_area(slint::SharedString::default());
                    app.set_selected_game_eval_line(slint::SharedString::default());
                    app.set_selected_game_eval_heights(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(Vec::<f32>::new()),
                    )));
                    app.set_selected_move_class(slint::SharedString::default());
                    app.set_selected_move_eval(slint::SharedString::from(format!(
                        "Analyzing at depth D{depth}..."
                    )));
                    app.set_selected_move_best(slint::SharedString::from("…"));
                    app.set_selected_move_motif(slint::SharedString::default());
                    app.set_selected_move_note(slint::SharedString::default());
                    app.set_review_white_accuracy(slint::SharedString::from("…"));
                    app.set_review_white_elo(slint::SharedString::from("…"));
                    app.set_review_black_accuracy(slint::SharedString::from("…"));
                    app.set_review_black_elo(slint::SharedString::from("…"));
                    app.set_review_board_pieces(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(fen_to_pieces(&start_fen)),
                    )));
                    sync_review_captured_pieces(&app, &start_fen);
                    app.set_review_eval_ratio(0.5);
                    app.set_review_eval_label(slint::SharedString::from("0.0"));
                }
            }
        });

        let mut prev_chess = svc
            .db
            .get_positions_for_game(&game_id_thread)
            .ok()
            .and_then(|ps| ps.first().map(|p| p.fen.clone()))
            .and_then(|f| f.parse::<shakmaty::fen::Fen>().ok())
            .and_then(|f| {
                f.into_position::<shakmaty::Chess>(shakmaty::CastlingMode::Standard)
                    .ok()
            })
            .unwrap_or_default();

        let summary = match svc.analyze_game_with_progress(&game_id_thread, depth, |prog| {
            let anim_spec = extract_move_anim(&prev_chess, &prog.played_uci);
            let last_sq = board_ui::uci_to_indices(&prog.played_uci);
            if let Ok(parsed) = prog.post_fen.parse::<shakmaty::fen::Fen>() {
                if let Ok(next_pos) =
                    parsed.into_position::<shakmaty::Chess>(shakmaty::CastlingMode::Standard)
                {
                    prev_chess = next_pos;
                }
            }
            let ratio = (prog.ply_index + 1) as f32 / (prog.total_plies.max(1) as f32);
            let prog_text = format!(
                "Analyzing move {} / {} (D{depth})...",
                prog.ply_index + 1,
                prog.total_plies
            );
            let post_fen = prog.post_fen;
            let eval_ratio =
                board_ui::eval_white_ratio_for_fen(prog.white_eval_cp, Some(&post_fen));
            let eval_label = board_ui::eval_bar_label_for_fen(prog.white_eval_cp, Some(&post_fen));
            let ply_i32 = prog.ply_index as i32;
            let aw_ply = app_weak_thread.clone();
            let gid_ply = game_id_thread.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = aw_ply.upgrade() {
                    app.set_review_analysis_progress(ratio);
                    app.set_review_analysis_progress_text(slint::SharedString::from(prog_text));
                    let user_busy = app.get_review_in_sideline() || app.get_retry_mistake_active();
                    if !user_busy && app.get_selected_game_id().as_str() == gid_ply.as_str() {
                        app.set_selected_move_index(ply_i32);
                        app.set_review_board_pieces(slint::ModelRc::from(Rc::new(
                            slint::VecModel::from(fen_to_pieces(&post_fen)),
                        )));
                        sync_review_captured_pieces(&app, &post_fen);
                        if let Some((f_idx, t_idx)) = last_sq {
                            app.set_review_last_move_from(f_idx);
                            app.set_review_last_move_to(t_idx);
                        }
                        app.set_review_eval_ratio(eval_ratio);
                        app.set_review_eval_label(slint::SharedString::from(eval_label));
                        if let Some(spec) = anim_spec {
                            start_review_anim(&app, spec);
                        }
                    }
                }
            });
        }) {
            Ok(summary) => summary,
            Err(e) => {
                let app_weak_error = app_weak_thread.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = app_weak_error.upgrade() {
                        app.set_review_analyzing(false);
                        app.set_review_status(slint::SharedString::from(format!(
                            "Analysis failed: {e}"
                        )));
                    }
                });
                return;
            }
        };

        if summary.mistake_lines_created > 0 {
            let event = TrainingEventRecord {
                id: format!("mistake_tree_{}", game_id_thread),
                user_id: "default_user".to_string(),
                kind: "mistake_tree".to_string(),
                target_id: game_id_thread.clone(),
                outcome: format!(
                    "{} mistake drill line(s) added",
                    summary.mistake_lines_created
                ),
                score_delta: 0.0,
                created_at: tree::utc_timestamp_str(),
            };
            let _ = svc.db.insert_training_event(&event);
        }

        let user_side = tree::user_side_for_game(&white, &black);
        let updated_positions = svc
            .db
            .get_positions_for_game(&game_id_thread)
            .unwrap_or_default();
        let class_names: Vec<&str> = updated_positions
            .iter()
            .filter(|pos| match &user_side {
                Some(s) => side_to_move_label(&pos.fen) == s,
                None => true,
            })
            .filter_map(|pos| pos.mistake_class.as_deref())
            .collect();
        let stats = review_stat_entries(&class_names);
        let accuracy_text = accuracy_summary_text(summary.accuracy_overall);
        let coach_summary = coach_brief_summary(
            summary.accuracy_overall,
            &updated_positions,
            user_side.as_deref(),
        );
        let classified_count = summary.classified_plies;
        let notice = summary.engine_notice.or_else(|| engine_notice(&sf_path));

        let done_banner = match summary.accuracy_overall {
            Some(acc) => format!(
                "Analysis Complete (D{depth}) — {classified_count} moves reviewed · {acc:.0}% Accuracy"
            ),
            None => format!("Analysis Complete (D{depth}) — {classified_count} moves reviewed"),
        };

        // Trigger UI refresh while preserving current ply selection and board orientation.
        let _ = slint::invoke_from_event_loop(move || {
            refresh_thread();
            if let Some(app) = app_weak_thread.upgrade() {
                app.set_review_analyzing(false);
                app.set_review_analysis_progress(1.0);
                cancel_review_anim(&app);
                let current_sel = app.get_selected_game_id().to_string();
                // Re-selecting resets the board, so never yank the user out of a sideline
                // or a retry-mistake attempt; the fresh evals load on their next selection.
                let user_busy = app.get_review_in_sideline() || app.get_retry_mistake_active();
                if !user_busy
                    && (current_sel == game_id_thread
                        || (current_sel.is_empty() && app.get_active_screen().as_str() == "review"))
                {
                    let prev_flipped = if current_sel == game_id_thread {
                        Some(app.get_review_board_flipped())
                    } else {
                        None
                    };
                    app.invoke_select_game(slint::SharedString::from(game_id_thread.clone()));
                    if let Some(flipped) = prev_flipped {
                        app.set_review_board_flipped(flipped);
                    }
                }
                app.set_review_analysis_done_banner(slint::SharedString::from(done_banner));
                let brief_open = app.get_show_game_review_brief();
                let brief_id = app.get_game_review_game_id();
                if brief_open && brief_id.is_empty() {
                    app.set_game_review_game_id(slint::SharedString::from(game_id_thread.clone()));
                }
                if brief_open
                    && (brief_id.is_empty() || brief_id.as_str() == game_id_thread.as_str())
                {
                    app.set_game_review_stats(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(stats),
                    )));
                    app.set_game_review_accuracy_text(slint::SharedString::from(accuracy_text));
                    app.set_game_review_coach_summary(slint::SharedString::from(coach_summary));
                }
                app.set_review_status(slint::SharedString::from(analysis_complete_text(
                    classified_count,
                    notice.as_deref(),
                )));
            }
        });
    });
}

pub(crate) fn import_and_analyze_pgn(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data_cp: &RefreshFn,
    pgn_text: &str,
    switch_to_review: bool,
) -> Option<String> {
    if pgn_text.trim().is_empty() {
        return None;
    }

    let mut state_lock = lock_state(state);
    let parsed = pgn_processor::parse_pgn(pgn_text);

    let white = parsed
        .headers
        .get("White")
        .cloned()
        .unwrap_or_else(|| "WhitePlayer".to_string());
    let black = parsed
        .headers
        .get("Black")
        .cloned()
        .unwrap_or_else(|| "BlackPlayer".to_string());
    let date = parsed
        .headers
        .get("Date")
        .filter(|d| !d.is_empty() && !d.contains('?'))
        .cloned()
        .unwrap_or_else(tree::local_now_str);
    let content_hash = fnv1a_64(pgn_text.trim().as_bytes()) as u32;
    let game_id = format!("{}_{}_{}_{:08x}", white, black, date, content_hash).replace(' ', "_");

    if let Err(e) = ingest_pgn_game(
        &mut state_lock.db,
        &game_id,
        "Imported PGN",
        pgn_text,
        Some(date),
    ) {
        drop(state_lock);
        if let Some(app) = app_weak.upgrade() {
            app.set_review_status(slint::SharedString::from(format!("Import failed: {e}")));
        }
        return None;
    }

    drop(state_lock);
    analyze_game_in_background(state, app_weak, refresh_data_cp, &game_id, &white, &black);

    refresh_data_cp();
    if let Some(app) = app_weak.upgrade() {
        if switch_to_review {
            app.set_pgn_import_text(slint::SharedString::from(""));
            app.set_active_screen(slint::SharedString::from("review"));
        }
        app.set_review_status(slint::SharedString::from("Analyzing with Stockfish..."));
        app.invoke_select_game(slint::SharedString::from(game_id.clone()));
    }
    Some(game_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_complete_text_appends_engine_notice() {
        assert_eq!(
            analysis_complete_text(42, None),
            "Analysis complete: 42 moves classified."
        );
        assert_eq!(
            analysis_complete_text(3, Some("mock warning")),
            "Analysis complete: 3 moves classified. mock warning"
        );
    }
}
