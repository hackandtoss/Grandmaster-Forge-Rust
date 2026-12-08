use crate::state::*;
use crate::util::*;
use crate::*;
use db_manager::SqliteStore;
use std::rc::Rc;

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let app_weak = app.as_weak();
    let refresh_data = ctx.refresh_data.clone();
    let db_path = ctx.db_path.clone();

    // Course catalog/detail selection.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh = refresh_data.clone();
        app.on_select_course(move |course_id| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            {
                let mut st = lock_state(&state);
                st.drill_start_edge = None;
                st.drill_line_moves.clear();
                st.drill_line_cursor = 0;
                st.drill_expected.clear();
                st.drill_pending_promo = None;
                st.drill_session_queue.clear();
                st.drill_session_mode = None;
                st.drill_session_total = 0;
                st.drill_session_index = 0;
                st.drill_show_new_hint = false;
                // Leave any Learn/Practice/Drill run of the previous course.
                st.drill_queue.clear();
                st.drill_round_total = 0;
                st.drill_round_index = 0;
                st.run_marks.clear();
                st.run_mistakes = 0;
                st.run_hints = 0;
                st.ply_wrong = 0;
                st.guided_ply = false;
                if st.run_mode == crate::state::RunMode::Drill {
                    st.run_mode = crate::state::RunMode::Learn;
                    app.set_drill_mode(slint::SharedString::from("learn"));
                }
                st.drill_wrong_restore = None;
            }
            app.set_drill_ply_marks(slint::ModelRc::default());
            app.set_drill_progress_label(slint::SharedString::default());
            app.set_drill_complete_kind(slint::SharedString::default());
            app.set_drill_line_complete(false);
            app.set_drill_wrong_move(false);
            app.set_drill_guided(false);
            app.set_drill_queue_label(slint::SharedString::default());
            app.set_drill_mistakes(0);
            app.set_drill_practice_unlocked(false);
            app.set_drill_coach_guidance(slint::SharedString::default());
            app.set_drill_hint_square(-1);
            app.set_drill_hint_arrow(slint::SharedString::default());
            app.set_course_action_status(slint::SharedString::default());
            app.set_drill_promotion_open(false);
            app.set_drill_line_id(slint::SharedString::default());
            app.set_drill_name(slint::SharedString::default());
            app.set_drill_instructions(slint::SharedString::from("Select a named line to drill."));
            app.set_drill_branch_info(slint::SharedString::default());
            app.set_drill_session_banner(slint::SharedString::default());
            app.set_drill_active(false);
            app.set_board_selected_square(-1);
            app.set_drill_last_move_from(-1);
            app.set_drill_last_move_to(-1);
            app.set_drill_legal_targets(empty_legal_targets());
            app.set_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR"),
            ))));
            if !course_id.is_empty() {
                let mut st = lock_state(&state);
                let _ = st
                    .db
                    .set_setting(crate::course_catalog::SETTING_LAST_COURSE, &course_id);
            }
            app.set_selected_course_id(course_id);
            refresh();
        });
    }

    // Catalog sort order (persisted).
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_catalog = ctx.refresh_courses_catalog.clone();
        app.on_set_course_sort(move |sort| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let sort = sort.to_string();
            if !crate::course_catalog::is_valid_sort(&sort) {
                return;
            }
            app.set_course_sort(slint::SharedString::from(sort.as_str()));
            {
                let mut st = lock_state(&state);
                let _ = st
                    .db
                    .set_setting(crate::course_catalog::SETTING_COURSE_SORT, &sort);
            }
            refresh_catalog();
        });
    }

    // Per-course avatar override ("" = back to auto).
    {
        let state = state.clone();
        let refresh = refresh_data.clone();
        app.on_set_course_avatar(move |course_id, avatar_id| {
            let (cid, aid) = (course_id.to_string(), avatar_id.to_string());
            if cid.is_empty()
                || (!aid.is_empty() && !crate::course_catalog::AVATAR_IDS.contains(&aid.as_str()))
            {
                return;
            }
            {
                let mut st = lock_state(&state);
                let _ = st.db.set_setting(&format!("course_avatar:{cid}"), &aid);
            }
            refresh();
        });
    }

    // Inline New Course creation from Repertoire Browser catalog
    {
        let app_weak = app_weak.clone();
        let db_path = db_path.clone();
        let refresh = refresh_data.clone();
        app.on_create_course(
            move |title: slint::SharedString, side: slint::SharedString| {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let result = SqliteStore::new(&db_path)
                    .map(|db| forge_core::service::ForgeService::from_store(db, &db_path, ""))
                    .and_then(|mut svc| svc.create_course(&title, &side, "", ""));
                match result {
                    Ok(created) => {
                        app.set_new_course_title(slint::SharedString::default());
                        app.set_course_action_status(slint::SharedString::from(format!(
                            "Created {} course '{}'.",
                            created.side, created.title
                        )));
                        refresh();
                    }
                    Err(e) => {
                        app.set_course_action_status(slint::SharedString::from(format!(
                            "Create failed: {e}"
                        )));
                    }
                }
            },
        );
    }

    // Reset Learn/Practice progress while preserving shared move-level FSRS data.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh = refresh_data.clone();
        let db_path = db_path.clone();
        app.on_reset_line_progress(move |line_id| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let line_id = line_id.to_string();
            if line_id.is_empty() {
                return;
            }
            let result = {
                let mut st = lock_state(&state);
                let line_name = st
                    .db
                    .get_course_line(&line_id)
                    .ok()
                    .flatten()
                    .map(|line| line.title)
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| line_id.clone());
                let backup_saved =
                    match crate::backup::snapshot_before_reset(&st.db, &db_path, "reset-line") {
                        Ok(_) => true,
                        Err(error) => {
                            eprintln!("Failed to back up before line reset: {error}");
                            false
                        }
                    };
                st.db
                    .reset_line_progress(&line_id)
                    .map(|()| (line_name, backup_saved))
            };
            match result {
                Ok((line_name, backup_saved)) => {
                    refresh();
                    {
                        let mut st = lock_state(&state);
                        crate::repertoire_ctrl::reload_drill_after_reset(&mut st, &app);
                    }
                    let backup_note = if backup_saved { " (backup saved)" } else { "" };
                    app.set_course_action_status(slint::SharedString::from(format!(
                        "Progress reset for {line_name}{backup_note}"
                    )));
                }
                Err(error) => app.set_course_action_status(slint::SharedString::from(format!(
                    "Progress reset failed: {error}"
                ))),
            }
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh = refresh_data.clone();
        let db_path = db_path.clone();
        app.on_reset_course_progress(move |course_id| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let course_id = course_id.to_string();
            if course_id.is_empty() {
                return;
            }
            let result = {
                let mut st = lock_state(&state);
                let course_name = st
                    .db
                    .get_course(&course_id)
                    .ok()
                    .flatten()
                    .map(|course| course.title)
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| course_id.clone());
                let backup_saved =
                    match crate::backup::snapshot_before_reset(&st.db, &db_path, "reset-course") {
                        Ok(_) => true,
                        Err(error) => {
                            eprintln!("Failed to back up before course reset: {error}");
                            false
                        }
                    };
                st.db
                    .reset_course_progress(&course_id)
                    .map(|()| (course_name, backup_saved))
            };
            match result {
                Ok((course_name, backup_saved)) => {
                    refresh();
                    {
                        let mut st = lock_state(&state);
                        crate::repertoire_ctrl::reload_drill_after_reset(&mut st, &app);
                    }
                    let backup_note = if backup_saved { " (backup saved)" } else { "" };
                    app.set_course_action_status(slint::SharedString::from(format!(
                        "Progress reset for {course_name}{backup_note}"
                    )));
                }
                Err(error) => app.set_course_action_status(slint::SharedString::from(format!(
                    "Progress reset failed: {error}"
                ))),
            }
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh = refresh_data.clone();
        let db_path = db_path.clone();
        app.on_reset_all_progress(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let result = {
                let mut st = lock_state(&state);
                let backup_saved =
                    match crate::backup::snapshot_before_reset(&st.db, &db_path, "reset-all") {
                        Ok(_) => true,
                        Err(error) => {
                            eprintln!("Failed to back up before full progress reset: {error}");
                            false
                        }
                    };
                st.db.reset_all_learning_progress().map(|()| backup_saved)
            };
            match result {
                Ok(backup_saved) => {
                    refresh();
                    {
                        let mut st = lock_state(&state);
                        crate::repertoire_ctrl::reload_drill_after_reset(&mut st, &app);
                    }
                    let backup_note = if backup_saved { " (backup saved)" } else { "" };
                    app.set_course_action_status(slint::SharedString::from(format!(
                        "All learning progress reset{backup_note}"
                    )));
                }
                Err(error) => app.set_course_action_status(slint::SharedString::from(format!(
                    "Progress reset failed: {error}"
                ))),
            }
        });
    }

    // Export selected course to `<course_id>.pgn`
    {
        let app_weak = app_weak.clone();
        let db_path = db_path.clone();
        app.on_export_course_pgn(move |course_id: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let cid = course_id.to_string();
            if cid.is_empty() {
                return;
            }
            let result = SqliteStore::new(&db_path)
                .map(|db| forge_core::service::ForgeService::from_store(db, &db_path, ""))
                .and_then(|svc| svc.export_course_pgn(&cid));
            match result {
                Ok(pgn) => {
                    let safe_id: String = cid
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                        .collect();
                    let filename = if safe_id.is_empty() {
                        "course.pgn".to_string()
                    } else {
                        format!("{safe_id}.pgn")
                    };
                    match std::fs::write(&filename, &pgn) {
                        Ok(()) => {
                            let msg = if pgn.trim().is_empty() {
                                format!(
                                    "Exported empty PGN to {filename} (course has no lines yet)."
                                )
                            } else {
                                format!("Exported course PGN to {filename}.")
                            };
                            app.set_course_action_status(slint::SharedString::from(msg));
                        }
                        Err(e) => {
                            app.set_course_action_status(slint::SharedString::from(format!(
                                "Failed to write {filename}: {e}"
                            )));
                        }
                    }
                }
                Err(e) => {
                    app.set_course_action_status(slint::SharedString::from(format!(
                        "Export failed: {e}"
                    )));
                }
            }
        });
    }
}
