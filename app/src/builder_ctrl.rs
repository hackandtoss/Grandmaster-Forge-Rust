use crate::puzzle_ctrl::solution_to_san;
use crate::state::*;
use crate::util::*;
use crate::*;
use forge_core::{scraper, tree};
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Position};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// Stage a move on the builder board exactly like a board click (explorer / live-line clicks).
pub(crate) fn stage_builder_move(state: &Arc<Mutex<AppState>>, app: &AppWindow, uci: &str) {
    let mut st = lock_state(state);
    if st.builder_pending_promo.is_some() {
        return;
    }
    st.builder_selected_sq = None;
    app.set_builder_selected_square(-1);
    app.set_builder_legal_targets(empty_legal_targets());
    handle_builder_move(&mut st, app, uci);
}

pub(crate) fn handle_builder_move(st: &mut AppState, app: &AppWindow, uci_try: &str) {
    let mv = uci_try
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(&st.builder_chess).ok());
    if let Some(m) = mv {
        let played_uci = Uci::from_move(&m, CastlingMode::Standard).to_string();
        let (from_idx, to_idx) = move_feedback(&st.builder_chess, &played_uci);
        app.set_builder_last_move_from(from_idx);
        app.set_builder_last_move_to(to_idx);
        st.builder_chess.play_unchecked(&m);
        st.builder_staged_uci.push(played_uci);
        let new_fen = shakmaty::fen::Fen::from_position(
            st.builder_chess.clone(),
            shakmaty::EnPassantMode::Legal,
        )
        .to_string();
        let pieces = fen_to_pieces(&new_fen);
        app.set_builder_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(pieces))));
        app.set_builder_fen(slint::SharedString::from(new_fen.clone()));
        app.set_builder_moves(slint::SharedString::from(st.builder_staged_uci.join(" ")));
        crate::live_ctrl::builder_changed(new_fen);
    } else {
        illegal_feedback();
    }
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let db_path = ctx.db_path.clone();
    let app_weak = app.as_weak();
    let refresh_data = ctx.refresh_data.clone();

    // builder-click-square + promotion picker: two-click move entry on the builder board
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_builder_click_square(move |sq_idx: i32| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let sq = sq_idx as usize;
            let mut st = lock_state(&state);
            if st.builder_pending_promo.is_some() {
                return;
            }

            if let Some(from) = st.builder_selected_sq {
                if from == sq {
                    st.builder_selected_sq = None;
                    app.set_builder_selected_square(-1);
                    app.set_builder_legal_targets(empty_legal_targets());
                    return;
                }
                if square_has_mover_piece(&st.builder_chess, sq) {
                    st.builder_selected_sq = Some(sq);
                    app.set_builder_selected_square(sq_idx);
                    app.set_builder_legal_targets(legal_targets_model(&st.builder_chess, sq_idx));
                    return;
                }
                st.builder_selected_sq = None;
                app.set_builder_selected_square(-1);
                app.set_builder_legal_targets(empty_legal_targets());
                let from_sq = index_to_square(from);
                let to_sq = index_to_square(sq);
                if needs_promotion_choice(&st.builder_chess, &from_sq, &to_sq) {
                    let is_white = st.builder_chess.turn() == shakmaty::Color::White;
                    st.builder_pending_promo = Some((from_sq, to_sq));
                    drop(st);
                    app.set_promotion_is_white(is_white);
                    app.set_builder_promotion_open(true);
                    return;
                }
                let uci = format!("{from_sq}{to_sq}");
                handle_builder_move(&mut st, &app, &uci);
            } else if square_has_mover_piece(&st.builder_chess, sq) {
                st.builder_selected_sq = Some(sq);
                app.set_builder_selected_square(sq_idx);
                app.set_builder_legal_targets(legal_targets_model(&st.builder_chess, sq_idx));
            }
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_builder_choose_promotion(move |piece: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            app.set_builder_promotion_open(false);
            let mut st = lock_state(&state);
            let Some((from_sq, to_sq)) = st.builder_pending_promo.take() else {
                return;
            };
            let promo = piece.as_str();
            if promo.is_empty() {
                return;
            }
            let uci = format!("{from_sq}{to_sq}{promo}");
            handle_builder_move(&mut st, &app, &uci);
        });
    }

    // builder-undo: pop last staged move and rebuild position from scratch
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_builder_undo(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            st.builder_pending_promo = None;
            app.set_builder_promotion_open(false);
            if st.builder_staged_uci.pop().is_none() {
                return;
            }
            let mut pos = Chess::default();
            for uci_str in &st.builder_staged_uci {
                if let Ok(uci_move) = uci_str.parse::<Uci>() {
                    if let Ok(m) = uci_move.to_move(&pos) {
                        pos.play_unchecked(&m);
                    }
                }
            }
            st.builder_chess = pos;
            let new_fen = shakmaty::fen::Fen::from_position(
                st.builder_chess.clone(),
                shakmaty::EnPassantMode::Legal,
            )
            .to_string();
            let moves_str = st.builder_staged_uci.join(" ");
            let last_move_pair = st
                .builder_staged_uci
                .last()
                .and_then(|u| board_ui::uci_to_indices(u));
            st.builder_selected_sq = None;
            drop(st);
            let pieces = fen_to_pieces(&new_fen);
            app.set_builder_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                pieces,
            ))));
            app.set_builder_fen(slint::SharedString::from(new_fen.clone()));
            crate::live_ctrl::builder_changed(new_fen);
            app.set_builder_moves(slint::SharedString::from(moves_str));
            app.set_builder_selected_square(-1);
            app.set_builder_legal_targets(empty_legal_targets());
            let (lf, lt) = last_move_pair.unwrap_or((-1, -1));
            app.set_builder_last_move_from(lf);
            app.set_builder_last_move_to(lt);
        });
    }

    // builder-reset: clear staged moves and board
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_builder_reset(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            st.builder_chess = Chess::default();
            st.builder_staged_uci.clear();
            st.builder_selected_sq = None;
            st.builder_pending_promo = None;
            drop(st);
            let start_fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
            app.set_builder_promotion_open(false);
            app.set_builder_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(start_fen),
            ))));
            app.set_builder_fen(slint::SharedString::from(start_fen));
            crate::live_ctrl::builder_changed(start_fen.to_string());
            app.set_builder_moves(slint::SharedString::from(""));
            app.set_builder_line_name(slint::SharedString::from(""));
            app.set_builder_selected_square(-1);
            app.set_builder_legal_targets(empty_legal_targets());
            app.set_builder_last_move_from(-1);
            app.set_builder_last_move_to(-1);
        });
    }

    // builder-set-color
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_builder_set_color(move |color: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let fen = {
                let mut st = lock_state(&state);
                st.builder_color = color.to_string();
                crate::live_ctrl::fen_of(&st.builder_chess)
            };
            app.set_builder_color(color);
            app.set_builder_target_chapter_id(slint::SharedString::from(""));
            crate::live_ctrl::builder_changed(fen);
        });
    }

    // builder-save-line: persist current staged line to DB
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data_save = refresh_data.clone();
        app.on_builder_save_line(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mut st = lock_state(&state);
            if st.builder_staged_uci.is_empty() {
                return;
            }
            let start_fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
            let staged = st.builder_staged_uci.clone();
            let side = st.builder_color.clone();
            let requested_chapter = app.get_builder_target_chapter_id().to_string();
            let line_title = app.get_builder_line_name().to_string();
            let result = if requested_chapter.is_empty() {
                st.db
                    .ensure_uncategorized_chapter(&side)
                    .and_then(|chapter_id| {
                        tree::import_uci_line_as_course_line(
                            &mut st.db,
                            start_fen,
                            &staged,
                            &side,
                            "manual",
                            &chapter_id,
                            if line_title.trim().is_empty() {
                                "Manual Line"
                            } else {
                                line_title.trim()
                            },
                        )
                    })
            } else {
                tree::import_uci_line_as_course_line(
                    &mut st.db,
                    start_fen,
                    &staged,
                    &side,
                    "manual",
                    &requested_chapter,
                    if line_title.trim().is_empty() {
                        "Manual Line"
                    } else {
                        line_title.trim()
                    },
                )
            };
            match result {
                Ok(_) => app.set_tree_status(slint::SharedString::from(format!(
                    "Saved line into a {side} course chapter."
                ))),
                Err(e) => {
                    app.set_tree_status(slint::SharedString::from(format!("Save failed: {e}")));
                    return;
                }
            }
            st.builder_chess = Chess::default();
            st.builder_staged_uci.clear();
            st.builder_selected_sq = None;
            st.builder_pending_promo = None;
            drop(st);
            app.set_builder_promotion_open(false);
            app.set_builder_moves(slint::SharedString::from(""));
            app.set_builder_line_name(slint::SharedString::from(""));
            app.set_builder_fen(slint::SharedString::from(start_fen));
            crate::live_ctrl::builder_changed(start_fen.to_string());
            app.set_builder_selected_square(-1);
            app.set_builder_legal_targets(empty_legal_targets());
            app.set_builder_last_move_from(-1);
            app.set_builder_last_move_to(-1);
            app.set_builder_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(start_fen),
            ))));
            refresh_data_save();
        });
    }

    // suggest-pgn-lines: extract opening moves from the most recent imported game (single-row query)
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_suggest_pgn_lines(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let latest_game = lock_state(&state).db.get_latest_game().ok().flatten();
            if let Some(game) = latest_game {
                let parsed = pgn_processor::parse_pgn(&game.pgn);
                let mut pos = Chess::default();
                let mut first_15: Vec<String> = Vec::new();
                for san_str in parsed.moves.iter().take(15) {
                    let clean = san_str.trim_end_matches(['?', '!', '+', '#']);
                    if let Ok(san) = clean.parse::<San>() {
                        if let Ok(m) = san.to_move(&pos) {
                            let uci = Uci::from_move(&m, CastlingMode::Standard);
                            first_15.push(uci.to_string());
                            pos.play_unchecked(&m);
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                if !first_15.is_empty() {
                    let fen = shakmaty::fen::Fen::from_position(
                        pos.clone(),
                        shakmaty::EnPassantMode::Legal,
                    )
                    .to_string();
                    {
                        let mut st = lock_state(&state);
                        st.builder_chess = pos;
                        st.builder_staged_uci = first_15.clone();
                        st.builder_selected_sq = None;
                        st.builder_pending_promo = None;
                    }
                    app.set_builder_promotion_open(false);
                    app.set_builder_selected_square(-1);
                    app.set_builder_legal_targets(empty_legal_targets());
                    let (lf, lt) = first_15
                        .last()
                        .and_then(|u| board_ui::uci_to_indices(u))
                        .unwrap_or((-1, -1));
                    app.set_builder_last_move_from(lf);
                    app.set_builder_last_move_to(lt);
                    app.set_builder_moves(slint::SharedString::from(first_15.join(" ")));
                    app.set_builder_line_name(slint::SharedString::from(format!(
                        "{} vs {} (opening)",
                        game.white, game.black
                    )));
                    app.set_builder_board_pieces(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(fen_to_pieces(&fen)),
                    )));
                    app.set_builder_fen(slint::SharedString::from(fen.clone()));
                    crate::live_ctrl::builder_changed(fen);
                }
            } else {
                app.set_builder_line_name(slint::SharedString::from("No games imported yet"));
            }
        });
    }

    // Import pasted PGN with variations into the tree (off UI thread so large PGNs never freeze UI)
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let refresh = refresh_data.clone();
        app.on_import_lines(move |pgn: slint::SharedString, side: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if pgn.trim().is_empty() {
                app.set_import_status(slint::SharedString::from("Nothing to import."));
                return;
            }
            let busy = lock_state(&state).import_lines_busy.clone();
            if busy.swap(true, Ordering::SeqCst) {
                app.set_import_status(slint::SharedString::from("PGN import already running…"));
                return;
            }
            let guard = BusyGuard(busy);
            let requested_chapter = app.get_import_target_chapter_id().to_string();
            let pgn_owned = pgn.to_string();
            let side_owned = side.to_string();
            app.set_import_status(slint::SharedString::from("Importing PGN lines…"));
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            let refresh = refresh.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                let result = open_thread_db(&db_path).and_then(|mut db| {
                    let chapter = if requested_chapter.is_empty() {
                        db.ensure_uncategorized_chapter(&side_owned)
                    } else {
                        Ok(requested_chapter)
                    };
                    chapter.and_then(|chapter_id| {
                        tree::import_pgn_as_course_lines(
                            &mut db,
                            &pgn_owned,
                            &side_owned,
                            "pgn",
                            &chapter_id,
                        )
                    })
                });
                let (msg, succeeded) = match result {
                    Ok((new_edges, named_lines)) => (
                        format!(
                            "Imported {new_edges} new move(s) and {named_lines} named line(s) into {side_owned} courses."
                        ),
                        true,
                    ),
                    Err(e) => (format!("Import failed: {e}"), false),
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = app_weak.upgrade() {
                        app.set_import_status(slint::SharedString::from(msg));
                    }
                    if succeeded {
                        refresh();
                    }
                });
            });
        });
    }

    // Adopt master lines from the builder's current position and attach as drillable course lines
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let refresh = refresh_data.clone();
        app.on_adopt_explorer(move |side: slint::SharedString| {
            let busy = lock_state(&state).adopt_explorer_busy.clone();
            if busy.swap(true, Ordering::SeqCst) {
                if let Some(app) = app_weak.upgrade() {
                    app.set_tree_status(slint::SharedString::from("Adoption already running…"));
                }
                return;
            }
            let guard = BusyGuard(busy);
            let Some(app) = app_weak.upgrade() else {
                drop(guard);
                return;
            };
            let start_fen = app.get_builder_fen().to_string();
            let requested_chapter = app.get_builder_target_chapter_id().to_string();
            let side = side.to_string();
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            let refresh = refresh.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                let aw = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = aw.upgrade() {
                        app.set_tree_status(slint::SharedString::from("Adopting master lines…"));
                    }
                });
                let client = lichess_client::LichessClient::new("");
                let msg = match build_http_runtime() {
                    Ok(rt) => {
                        let (pairs, stop_reason) = rt.block_on(scraper::adopt_explorer_lines(
                            &client, &start_fen, &side, 8, 3,
                        ));
                        let mut db = match open_thread_db(&db_path) {
                            Ok(db) => db,
                            Err(e) => {
                                let aw = app_weak.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(app) = aw.upgrade() {
                                        app.set_tree_status(slint::SharedString::from(format!(
                                            "Adoption failed: {e}"
                                        )));
                                    }
                                });
                                return;
                            }
                        };
                        let mut new_edges = 0u32;
                        let mut children_by_parent: std::collections::HashMap<
                            String,
                            Vec<(String, String)>,
                        > = std::collections::HashMap::new();
                        for (parent_fen, uci) in &pairs {
                            match tree::add_move_edge(&mut db, parent_fen, uci, &side, "explorer")
                            {
                                Ok((_, child_fen, was_new)) => {
                                    if was_new {
                                        new_edges += 1;
                                    }
                                    let pkey = db_manager::normalize_fen(parent_fen);
                                    let list = children_by_parent.entry(pkey).or_default();
                                    if !list.iter().any(|(u, _)| u == uci) {
                                        list.push((uci.clone(), child_fen));
                                    }
                                }
                                Err(e) => {
                                    eprintln!(
                                        "adopt: failed to insert edge {parent_fen} {uci}: {e}"
                                    );
                                }
                            }
                        }
                        // Build root-to-leaf UCI branches and attach them as drillable course lines.
                        let mut paths: Vec<Vec<String>> = Vec::new();
                        let root_key = db_manager::normalize_fen(&start_fen);
                        let mut stack = vec![(
                            root_key.clone(),
                            Vec::<String>::new(),
                            std::collections::HashSet::from([root_key]),
                        )];
                        while let Some((node, path, visited)) = stack.pop() {
                            if paths.len() >= 64 {
                                break;
                            }
                            let nexts: Vec<(String, String)> = children_by_parent
                                .get(&node)
                                .map(|kids| {
                                    kids.iter()
                                        .filter(|(_, child)| !visited.contains(child))
                                        .cloned()
                                        .collect()
                                })
                                .unwrap_or_default();
                            if nexts.is_empty() || path.len() >= 16 {
                                if !path.is_empty() {
                                    paths.push(path);
                                }
                                continue;
                            }
                            for (uci, child) in nexts.into_iter().rev() {
                                let mut next_path = path.clone();
                                next_path.push(uci);
                                let mut next_visited = visited.clone();
                                next_visited.insert(child.clone());
                                stack.push((child, next_path, next_visited));
                            }
                        }
                        let mut lines_added = 0u32;
                        let chapter_res = if requested_chapter.is_empty() {
                            db.ensure_uncategorized_chapter(&side)
                        } else {
                            Ok(requested_chapter.clone())
                        };
                        if let Ok(chapter_id) = chapter_res {
                            for (idx, path) in paths.iter().enumerate() {
                                let preview = solution_to_san(&start_fen, path)
                                    .unwrap_or_else(|| path.join(" "));
                                let title = format!("Master Line {}: {}", idx + 1, preview);
                                if tree::import_uci_line_as_course_line(
                                    &mut db,
                                    &start_fen,
                                    path,
                                    &side,
                                    "explorer",
                                    &chapter_id,
                                    &title,
                                )
                                .is_ok()
                                {
                                    lines_added += 1;
                                }
                            }
                        }
                        match stop_reason {
                            None => format!(
                                "Adopted {new_edges} new move(s) and {lines_added} course line(s) from master games."
                            ),
                            Some(reason) => format!(
                                "Adopted {new_edges} new move(s) and {lines_added} course line(s) — stopped early: {reason}"
                            ),
                        }
                    }
                    Err(e) => format!("Runtime error: {e}"),
                };
                let aw = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = aw.upgrade() {
                        app.set_tree_status(slint::SharedString::from(msg));
                    }
                    refresh();
                });
            });
        });
    }
}
