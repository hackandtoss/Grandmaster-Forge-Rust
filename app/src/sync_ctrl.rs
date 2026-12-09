use crate::state::*;
use crate::util::*;
use crate::*;
use forge_core::{scraper, tree};
use std::sync::atomic::Ordering;

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let db_path = ctx.db_path.clone();
    let app_weak = app.as_weak();
    let refresh_data = ctx.refresh_data.clone();

    // Lichess sync callback
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_sync_lichess(move |username: slint::SharedString| {
            let busy = lock_state(&state).sync_lichess_busy.clone();
            if busy.swap(true, Ordering::SeqCst) {
                if let Some(app) = app_weak.upgrade() {
                    app.set_sync_status(slint::SharedString::from("Lichess sync already running…"));
                }
                return;
            }
            let guard = BusyGuard(busy);
            let typed = username.to_string();
            let username = if !typed.trim().is_empty() {
                let clean = typed.trim().to_string();
                let _ = lock_state(&state)
                    .db
                    .set_setting("lichess_username", &clean);
                clean
            } else {
                lock_state(&state)
                    .db
                    .get_setting("lichess_username")
                    .ok()
                    .flatten()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| std::env::var("LICHESS_USERNAME").ok())
                    .unwrap_or_default()
            };
            if username.trim().is_empty() {
                drop(guard);
                if let Some(app) = app_weak.upgrade() {
                    app.set_sync_status(slint::SharedString::from(
                        "Enter your Lichess username in the box and click Sync Lichess.",
                    ));
                }
                return;
            }
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            let refresh_data_cp = refresh_data_cp.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                let aw = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = aw.upgrade() {
                        app.set_sync_status(slint::SharedString::from("Syncing…"));
                    }
                });
                let token = std::env::var("LICHESS_API_KEY").unwrap_or_default();
                let client = lichess_client::LichessClient::new(&token);
                let msg = match build_http_runtime() {
                    Ok(rt) => match rt.block_on(client.fetch_user_games(&username, 50)) {
                        Ok(games) => match open_thread_db(&db_path) {
                            Err(e) => format!("Sync failed: {e}"),
                            Ok(mut db) => {
                                let mut new_count = 0u32;
                                let mut skipped = 0u32;
                                // Own WAL connection; each game ingests in its own savepoint.
                                for g in &games {
                                    if db.is_synced("lichess", &g.id) {
                                        continue;
                                    }
                                    if !g.is_standard() {
                                        let _ = db.mark_synced(
                                            "lichess",
                                            &g.id,
                                            &tree::local_now_str(),
                                        );
                                        skipped += 1;
                                        continue;
                                    }
                                    let Some(pgn) = g.pgn.clone() else {
                                        let _ = db.mark_synced(
                                            "lichess",
                                            &g.id,
                                            &tree::local_now_str(),
                                        );
                                        skipped += 1;
                                        continue;
                                    };
                                    if pgn_processor::parse_pgn(&pgn).moves.is_empty() {
                                        let _ = db.mark_synced(
                                            "lichess",
                                            &g.id,
                                            &tree::local_now_str(),
                                        );
                                        crate::console_win::log_line(format!(
                                            "sync: skipped 0-move/aborted lichess game {}",
                                            g.id
                                        ));
                                        skipped += 1;
                                        continue;
                                    }
                                    let date = g
                                        .created_at
                                        .and_then(|ms| format_unix_secs_local((ms / 1_000) as i64));
                                    match ingest_pgn_game(
                                        &mut db,
                                        &format!("lichess_{}", g.id),
                                        "lichess",
                                        &pgn,
                                        date,
                                    ) {
                                        Ok(()) => {
                                            new_count += 1;
                                            let _ = db.mark_synced(
                                                "lichess",
                                                &g.id,
                                                &tree::local_now_str(),
                                            );
                                        }
                                        Err(e) => {
                                            crate::console_win::log_line(format!(
                                                "sync: skipped unparseable lichess game {}: {e}",
                                                g.id
                                            ));
                                            skipped += 1;
                                        }
                                    }
                                }
                                let _ = slint::invoke_from_event_loop(move || {
                                    refresh_data_cp();
                                });
                                format!("Lichess: {new_count} new game(s), {skipped} skipped")
                            }
                        },
                        Err(e) => format!("Sync failed: {}", e),
                    },
                    Err(e) => format!("Runtime init failed: {e}"),
                };
                let aw = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = aw.upgrade() {
                        app.set_sync_status(slint::SharedString::from(msg));
                    }
                });
            });
        });
    }

    // Chess.com sync
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_sync_chesscom(move |username_arg: slint::SharedString| {
            let busy = lock_state(&state).sync_chesscom_busy.clone();
            if busy.swap(true, Ordering::SeqCst) {
                if let Some(app) = app_weak.upgrade() {
                    app.set_chesscom_sync_status(slint::SharedString::from(
                        "Chess.com sync already running…",
                    ));
                }
                return;
            }
            let guard = BusyGuard(busy);
            let typed = username_arg.to_string();
            let resolved_username = if !typed.trim().is_empty() {
                let clean = typed.trim().to_string();
                let _ = lock_state(&state)
                    .db
                    .set_setting("chesscom_username", &clean);
                clean
            } else {
                lock_state(&state)
                    .db
                    .get_setting("chesscom_username")
                    .ok()
                    .flatten()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| std::env::var("CHESSCOM_USERNAME").ok())
                    .unwrap_or_default()
            };
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            let refresh_data_cp = refresh_data_cp.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                let set_status = |aw: slint::Weak<AppWindow>, msg: String| {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = aw.upgrade() {
                            app.set_chesscom_sync_status(slint::SharedString::from(msg));
                        }
                    });
                };
                if resolved_username.trim().is_empty() {
                    set_status(
                        app_weak,
                        "Enter your Chess.com username in the box and click Sync Chess.com.".into(),
                    );
                    return;
                }
                let ua = std::env::var("CHESSCOM_USER_AGENT")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        format!(
                            "GrandmasterForge/1.0 (username: {})",
                            resolved_username.trim()
                        )
                    });
                let username = resolved_username;
                set_status(app_weak.clone(), "Syncing…".into());
                let client = chesscom_client::ChesscomClient::new(&ua);
                let msg = (|| -> Result<String, String> {
                    let mut db = open_thread_db(&db_path)?;
                    let rt = build_http_runtime()?;
                    let archives = rt.block_on(client.fetch_archives(&username))?;
                    let mut new_count = 0u32;
                    let mut skipped = 0u32;
                    // Newest months first; stop after 50 new games or when an older month is fully synced.
                    'outer: for (month_idx, url) in archives.iter().rev().enumerate() {
                        if month_idx > 0 {
                            std::thread::sleep(std::time::Duration::from_millis(250));
                        }
                        let games = rt.block_on(client.fetch_month(url))?;
                        let mut month_had_unsynced = false;
                        for g in games.iter().rev() {
                            let ext_id = chesscom_client::game_external_id(g);
                            if db.is_synced("chesscom", &ext_id) {
                                continue;
                            }
                            month_had_unsynced = true;
                            if !g.is_standard() {
                                let _ = db.mark_synced("chesscom", &ext_id, &tree::local_now_str());
                                skipped += 1;
                                continue;
                            }
                            let Some(pgn) = g.pgn.clone() else {
                                let _ = db.mark_synced("chesscom", &ext_id, &tree::local_now_str());
                                skipped += 1;
                                continue;
                            };
                            if pgn_processor::parse_pgn(&pgn).moves.is_empty() {
                                let _ = db.mark_synced("chesscom", &ext_id, &tree::local_now_str());
                                crate::console_win::log_line(format!(
                                    "sync: skipped 0-move/aborted chesscom game {ext_id}"
                                ));
                                skipped += 1;
                                continue;
                            }
                            let date = g
                                .end_time
                                .and_then(|secs| format_unix_secs_local(secs as i64));
                            match ingest_pgn_game(
                                &mut db,
                                &format!("chesscom_{ext_id}"),
                                "chesscom",
                                &pgn,
                                date,
                            ) {
                                Ok(()) => {
                                    new_count += 1;
                                    let _ =
                                        db.mark_synced("chesscom", &ext_id, &tree::local_now_str());
                                }
                                Err(e) => {
                                    crate::console_win::log_line(format!(
                                        "sync: skipped unparseable chesscom game {ext_id}: {e}"
                                    ));
                                    skipped += 1;
                                }
                            }
                            if new_count >= 50 {
                                break 'outer;
                            }
                        }
                        if month_idx > 0 && !month_had_unsynced {
                            break;
                        }
                    }
                    Ok(format!(
                        "Chess.com: {new_count} new game(s), {skipped} skipped"
                    ))
                })()
                .unwrap_or_else(|e| format!("Chess.com sync failed: {e}"));
                let _ = slint::invoke_from_event_loop(move || {
                    refresh_data_cp();
                });
                set_status(app_weak, msg);
            });
        });
    }

    // Build opening tree callback
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        app.on_build_opening_tree(move || {
            let busy = lock_state(&state).build_tree_busy.clone();
            if busy.swap(true, Ordering::SeqCst) {
                if let Some(app) = app_weak.upgrade() {
                    app.set_tree_status(slint::SharedString::from(
                        "Opening tree build already running…",
                    ));
                }
                return;
            }
            let guard = BusyGuard(busy);
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                let aw = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = aw.upgrade() {
                        app.set_tree_status(slint::SharedString::from("Building tree…"));
                    }
                });
                let client = lichess_client::LichessClient::new("");
                let msg = match build_http_runtime() {
                    Ok(rt) => match rt.block_on(scraper::collect_opening_nodes(&client, 4, 1000)) {
                        Ok(nodes) => match open_thread_db(&db_path) {
                            Err(e) => format!("Tree error: {e}"),
                            Ok(mut db) => {
                                let count = nodes.len();
                                let _ = db.run_in_savepoint(|db| {
                                    for node in &nodes {
                                        let _ = db.insert_opening_node(node);
                                    }
                                    Ok(())
                                });
                                format!("Tree built: {} master nodes cached", count)
                            }
                        },
                        Err(e) => format!("Tree error: {}", e),
                    },
                    Err(e) => format!("Runtime error: {e}"),
                };
                let aw = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = aw.upgrade() {
                        app.set_tree_status(slint::SharedString::from(msg));
                    }
                });
            });
        });
    }

    // Sync Lichess studies into the tree
    {
        let state = state.clone();
        let db_path = db_path.clone();
        let app_weak = app_weak.clone();
        let refresh = refresh_data.clone();
        app.on_sync_studies(move |side: slint::SharedString| {
            let busy = lock_state(&state).sync_studies_busy.clone();
            if busy.swap(true, Ordering::SeqCst) {
                if let Some(app) = app_weak.upgrade() {
                    app.set_import_status(slint::SharedString::from("Study sync already running…"));
                }
                return;
            }
            let guard = BusyGuard(busy);
            let requested_chapter = app_weak
                .upgrade()
                .map(|app| app.get_import_target_chapter_id().to_string())
                .unwrap_or_default();
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            let refresh = refresh.clone();
            let side = side.to_string();
            std::thread::spawn(move || {
                let _guard = guard;
                let aw = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = aw.upgrade() {
                        app.set_import_status(slint::SharedString::from("Fetching studies…"));
                    }
                });
                let token = std::env::var("LICHESS_API_KEY").unwrap_or_default();
                let username = std::env::var("LICHESS_USERNAME").unwrap_or_default();
                let msg = if username.trim().is_empty() {
                    "Set LICHESS_USERNAME in .env to sync Lichess studies.".to_string()
                } else {
                    let client = lichess_client::LichessClient::new(&token);
                    match build_http_runtime() {
                        Ok(rt) => match rt.block_on(client.fetch_studies_pgn(&username)) {
                            Ok(pgn_text) => match open_thread_db(&db_path) {
                                Err(e) => format!("Study import failed: {e}"),
                                Ok(mut db) => {
                                    let chapter = if requested_chapter.is_empty() {
                                        db.ensure_uncategorized_chapter(&side)
                                    } else {
                                        Ok(requested_chapter.clone())
                                    };
                                    match chapter.and_then(|chapter_id| {
                                        tree::import_pgn_as_course_lines(
                                            &mut db,
                                            &pgn_text,
                                            &side,
                                            "study",
                                            &chapter_id,
                                        )
                                    }) {
                                        Ok((new_edges, named_lines)) => format!(
                                            "Studies: {new_edges} new move(s), {named_lines} named line(s)."
                                        ),
                                        Err(e) => format!("Study import failed: {e}"),
                                    }
                                }
                            },
                            Err(e) => format!("Studies fetch failed: {e}"),
                        },
                        Err(e) => format!("Runtime error: {e}"),
                    }
                };
                let aw = app_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = aw.upgrade() {
                        app.set_import_status(slint::SharedString::from(msg));
                    }
                    refresh();
                });
            });
        });
    }
}
