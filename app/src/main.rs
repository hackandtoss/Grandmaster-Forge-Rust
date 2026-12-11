#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod analysis_worker;
mod backup;
mod board_ui;
mod builder_ctrl;
mod coach_recommend;
mod console_win;
mod course_catalog;
mod course_ctrl;
mod dashboard_ctrl;
mod drills_ctrl;
mod endgame_ctrl;
mod engine_ctrl;
mod insights_ctrl;
mod line_extras_ctrl;
mod live_ctrl;
mod own_puzzles_ctrl;
mod perf_ctrl;
mod plan_ctrl;
mod play_ctrl;
mod progress_ctrl;
mod puzzle_ctrl;
mod puzzle_library_ctrl;
mod puzzle_run;
mod puzzle_status;
mod repertoire_ctrl;
mod review_analysis;
mod review_ctrl;
mod review_retry;
mod review_session;
mod share;
mod sound;
mod state;
mod stats_ctrl;
mod study_import_ctrl;
mod sync_ctrl;
mod updater;
mod util;

use db_manager::{SqliteStore, TrainingStore};
use forge_core::service::{engine_notice, find_stockfish_path};
use forge_core::tree;
use shakmaty::Chess;
use state::{lock_state, AppCtx, AppState};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

// Generated Slint code is not ours to lint for unwrap().
#[allow(clippy::unwrap_used)]
mod ui {
    slint::include_modules!();
}
use ui::*;

const DEFAULT_DB_PATH: &str = "forge.db";

fn main() {
    dotenvy::dotenv().ok();
    engine_controller::hw::start_background_detect();
    let stockfish_path = find_stockfish_path();
    let maia_install = engine_controller::maia::discover_maia();
    let maia_status_str = engine_controller::maia::maia_status_summary(maia_install.as_ref());
    let db_path: Arc<str> = Arc::from(
        std::env::var("FORGE_DB")
            .ok()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_DB_PATH.to_string()),
    );

    // Initialize database
    let mut db = SqliteStore::new(&db_path)
        .unwrap_or_else(|e| panic!("failed to open database file {db_path}: {e}"));
    db.bootstrap().expect("failed to bootstrap database tables");
    db.run_migrations()
        .expect("failed to run database migrations");

    let migrated = tree::migrate_legacy_lines(&mut db).unwrap_or_else(|e| {
        eprintln!("legacy line migration failed (continuing on tree): {e}");
        0
    });
    if migrated > 0 {
        println!("Migrated {migrated} legacy opening lines into the repertoire tree.");
        let _ = db.bootstrap();
    }

    // Seed built-in starter puzzles so the Puzzle Trainer has content before
    // any external puzzle import exists. INSERT OR IGNORE keeps this idempotent.
    for puzzle in puzzle_ctrl::starter_puzzles() {
        if let Err(e) = db.insert_puzzle(&puzzle) {
            eprintln!("failed to seed starter puzzle {}: {e}", puzzle.id);
        }
    }

    let state = Arc::new(Mutex::new(AppState {
        db,
        db_path: db_path.clone(),
        stockfish_path,
        top_weakness_motif: None,
        drill_side: "White".to_string(),
        drill_chess: Chess::default(),
        drill_expected: Vec::new(),
        drill_start_edge: None,
        drill_line_moves: Vec::new(),
        drill_line_cursor: 0,
        drill_prompt_at: None,
        drill_pending_promo: None,
        drill_session_queue: Vec::new(),
        drill_session_mode: None,
        drill_session_total: 0,
        drill_session_index: 0,
        drill_show_new_hint: false,
        drill_hint_level: 0,
        drill_wrong_restore: None,
        run_mode: state::RunMode::Learn,
        run_mistakes: 0,
        run_hints: 0,
        run_was_review: false,
        run_marks: Vec::new(),
        ply_wrong: 0,
        guided_ply: false,
        run_dirty: false,
        drill_queue: Vec::new(),
        drill_round_total: 0,
        drill_round_index: 0,
        drill_streak: 0,
        drill_streak_round_best: 0,
        drill_streak_best: 0,
        review_retry_chess: Chess::default(),
        review_retry_best_uci: String::new(),
        review_retry_played_uci: String::new(),
        review_retry_solved: false,
        review_retry_wrong_attempt: false,
        review_retry_pending_promo: None,
        review_retry_side_filter: None,
        review_hint_level: 0,
        review_followup_fens: Vec::new(),
        review_followup_ucis: Vec::new(),
        review_followup_evals: Vec::new(),
        review_followup_cursor: 0,
        review_followup_busy: Arc::new(AtomicBool::new(false)),
        builder_chess: Chess::default(),
        builder_staged_uci: Vec::new(),
        builder_selected_sq: None,
        builder_color: "White".to_string(),
        builder_pending_promo: None,
        play_chess: Chess::default(),
        play_moves_uci: Vec::new(),
        play_eval_history: vec![Some(0)],
        play_side: "White".to_string(),
        play_bot_mode: forge_core::bot::BotMode::FocusedPrep,
        play_bot_style: forge_core::bot::BotStyle::Balanced,
        play_persona_id: Some("merry_and_pippin".to_string()),
        play_endgame_specialty: forge_core::bot::EndgameSpecialty::None,
        play_trap_affinity: 0.95,
        play_engine_kind: "stockfish".to_string(),
        play_maia_install: maia_install,
        play_maia_engine: Arc::new(Mutex::new(None)),
        play_clock: forge_core::clock::ChessClock::new(forge_core::clock::TimeControl::Off),
        play_clock_last_tick: None,
        play_weakness_profile: forge_core::bot::WeaknessSparProfile::default(),
        play_hint_level: 0,
        play_hint_uci: None,
        play_hint_busy: Arc::new(AtomicBool::new(false)),
        play_course_id: None,
        play_course_title: "All Courses (Weighted)".to_string(),
        play_last_opp_capture_sq: None,
        play_engine: Arc::new(Mutex::new(None)),
        play_lichess_cache: Arc::new(Mutex::new(std::collections::HashMap::new())),
        play_generation: 0,
        play_pending_promo: None,
        play_deviations: Vec::new(),
        play_plies_in_book: 0,
        play_left_book_at: None,
        last_play_game_id: None,
        puzzle_current: None,
        puzzle_chess: Chess::default(),
        puzzle_solution: Vec::new(),
        puzzle_index: 0,
        puzzle_failed: false,
        puzzle_pending_promo: None,
        puzzle_started_at: None,
        puzzle_seen_ids: Vec::new(),
        puzzle_attempt_recorded: false,
        puzzle_session: Default::default(),
        endgame_drill_id: None,
        endgame_chess: Chess::default(),
        endgame_history: vec![Chess::default()],
        endgame_plies: 0,
        endgame_generation: 0,
        endgame_pending_promo: None,
        endgame_hint_level: 0,
        endgame_hint_uci: None,
        endgame_hint_busy: Arc::new(AtomicBool::new(false)),
        endgame_run: Default::default(),
        endgame_engine: Arc::new(Mutex::new(None)),
        sync_lichess_busy: Arc::new(AtomicBool::new(false)),
        sync_chesscom_busy: Arc::new(AtomicBool::new(false)),
        fetch_puzzles_busy: Arc::new(AtomicBool::new(false)),
        adopt_explorer_busy: Arc::new(AtomicBool::new(false)),
        build_tree_busy: Arc::new(AtomicBool::new(false)),
        sync_studies_busy: Arc::new(AtomicBool::new(false)),
        import_lines_busy: Arc::new(AtomicBool::new(false)),
        analyzing_games: Arc::new(Mutex::new(std::collections::HashSet::new())),
    }));

    let app = AppWindow::new().expect("failed to create Slint window");
    app.set_play_maia_status(slint::SharedString::from(maia_status_str));
    let cli_console = std::env::args().any(|a| a == "--console");
    let mut show_console_on_startup = false;
    {
        let mut st = lock_state(&state);
        if let Ok(Some(theme)) = st.db.get_setting("board_theme") {
            app.set_board_theme(slint::SharedString::from(theme));
        }
        if let Ok(Some(pset)) = st.db.get_setting("piece_set") {
            app.set_piece_set(slint::SharedString::from(pset));
        }
        if let Ok(Some(size_str)) = st.db.get_setting("board_max_size") {
            if let Ok(px) = size_str.trim().parse::<i32>() {
                app.set_board_size_px(px.clamp(360, 640));
            }
        }
        if let Ok(Some(depth_str)) = st.db.get_setting("deep_review_depth") {
            if let Ok(d) = depth_str.trim().parse::<i32>() {
                app.set_deep_review_depth(d.clamp(14, 26));
            }
        }
        if let Ok(Some(flag)) = st.db.get_setting("show_console_on_startup") {
            show_console_on_startup = flag == "true" || flag == "1";
        }
        app.set_console_on_startup(show_console_on_startup);
        let show_eval = st
            .db
            .get_setting("show_eval_bar")
            .ok()
            .flatten()
            .map(|v| v != "false" && v != "0")
            .unwrap_or(true);
        let show_arrows = st
            .db
            .get_setting("show_review_arrows")
            .ok()
            .flatten()
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
        let hints_on = st
            .db
            .get_setting("hints_enabled")
            .ok()
            .flatten()
            .map(|v| v != "false" && v != "0")
            .unwrap_or(true);
        let sound_on = st
            .db
            .get_setting("sound_enabled")
            .ok()
            .flatten()
            .map(|v| v != "false" && v != "0")
            .unwrap_or(true);
        app.set_show_eval_bar(show_eval);
        app.set_show_review_arrows(show_arrows);
        app.set_hints_enabled(hints_on);
        let drill_arrows_on = st
            .db
            .get_setting("show_drill_arrows")
            .ok()
            .flatten()
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
        app.set_show_drill_arrows(drill_arrows_on);
        app.set_drill_hesitation_secs(forge_core::fsrs::drill_hesitation_secs(&st.db) as i32);
        app.set_puzzle_hesitation_secs(forge_core::fsrs::puzzle_hesitation_secs(&st.db) as i32);
        if let Ok(Some(sort)) = st.db.get_setting("course_sort") {
            if matches!(sort.as_str(), "recent" | "oldest" | "name" | "due") {
                app.set_course_sort(slint::SharedString::from(sort));
            }
        }
        app.set_sound_enabled(sound_on);
        sound::set_enabled(sound_on);
        if let Ok(Some(ca)) = st.db.get_setting("coach_avatar") {
            if !ca.trim().is_empty() {
                app.set_coach_avatar(slint::SharedString::from(ca));
            }
        }
        if let Ok(Some(df)) = st.db.get_setting("date_format") {
            if !df.trim().is_empty() {
                app.set_date_format(slint::SharedString::from(df));
            }
        }
        if let Ok(Some(tf)) = st.db.get_setting("time_format") {
            if !tf.trim().is_empty() {
                app.set_time_format(slint::SharedString::from(tf));
            }
        }
        console_win::log_line(format!(
            "Grandmaster Forge started (db={}, stockfish={})",
            db_path, st.stockfish_path
        ));
        let lichess_u = st
            .db
            .get_setting("lichess_username")
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("LICHESS_USERNAME").ok())
            .unwrap_or_default();
        let chesscom_u = st
            .db
            .get_setting("chesscom_username")
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("CHESSCOM_USERNAME").ok())
            .unwrap_or_default();
        if st
            .db
            .get_setting(review_ctrl::ACCURACY_FORMULA_KEY)
            .ok()
            .flatten()
            .as_deref()
            != Some(review_ctrl::ACCURACY_FORMULA)
        {
            let n = review_ctrl::recompute_stored_accuracies(&mut st.db, &lichess_u, &chesscom_u);
            let _ = st.db.set_setting(
                review_ctrl::ACCURACY_FORMULA_KEY,
                review_ctrl::ACCURACY_FORMULA,
            );
            console_win::log_line(format!(
                "Recomputed accuracy for {n} game(s) with the Lichess formula"
            ));
        }
        app.set_lichess_username(slint::SharedString::from(lichess_u));
        app.set_chesscom_username(slint::SharedString::from(chesscom_u));
    }
    if cli_console || show_console_on_startup {
        let visible = console_win::set_visible(true);
        app.set_console_visible(visible);
    }
    let app_weak = app.as_weak();
    if let Some(notice) = engine_notice(&lock_state(&state).stockfish_path) {
        app.set_engine_notice(slint::SharedString::from(notice));
    }

    let ctx = AppCtx {
        state: state.clone(),
        db_path: db_path.clone(),
        refresh_courses_catalog: dashboard_ctrl::make_refresh_courses_catalog(&state, &app_weak),
        refresh_data: dashboard_ctrl::make_refresh_data(&state, &app_weak, &db_path),
    };

    (ctx.refresh_data)();

    perf_ctrl::wire(&app, &ctx);
    dashboard_ctrl::wire(&app, &ctx);
    course_ctrl::wire(&app, &ctx);
    repertoire_ctrl::wire(&app, &ctx);
    review_ctrl::wire(&app, &ctx);
    review_retry::wire(&app, &ctx);
    sync_ctrl::wire(&app, &ctx);
    puzzle_ctrl::wire(&app, &ctx);
    share::wire(&app, &ctx);
    stats_ctrl::wire(&app, &ctx);
    puzzle_library_ctrl::wire(&app, &ctx);
    own_puzzles_ctrl::wire(&app, &ctx);
    endgame_ctrl::wire(&app, &ctx);
    insights_ctrl::wire(&app, &ctx);
    progress_ctrl::wire(&app, &ctx);
    plan_ctrl::wire(&app, &ctx);
    review_session::wire(&app, &ctx);
    drills_ctrl::wire(&app, &ctx);
    endgame_ctrl::refresh_endgame_list(&state, &app);
    builder_ctrl::wire(&app, &ctx);
    study_import_ctrl::wire(&app, &ctx);
    play_ctrl::wire(&app, &ctx);
    line_extras_ctrl::wire(&app, &ctx);
    play_ctrl::init_personas(&app, &state);
    live_ctrl::wire(&app, &ctx);
    engine_ctrl::wire(&app, &ctx);
    backup::wire(&app, &ctx);
    updater::wire(&app, &ctx);

    // Persisted board theme & piece set selectors
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_set_board_theme(move |theme: slint::SharedString| {
            let _ = lock_state(&state)
                .db
                .set_setting("board_theme", theme.as_str());
            if let Some(app) = app_weak.upgrade() {
                app.set_board_theme(theme);
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_set_piece_set(move |pset: slint::SharedString| {
            let _ = lock_state(&state)
                .db
                .set_setting("piece_set", pset.as_str());
            if let Some(app) = app_weak.upgrade() {
                app.set_piece_set(pset);
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_adjust_board_size(move |delta: i32| {
            if let Some(app) = app_weak.upgrade() {
                let next = (app.get_board_size_px() + delta).clamp(360, 640);
                app.set_board_size_px(next);
                let _ = lock_state(&state)
                    .db
                    .set_setting("board_max_size", &next.to_string());
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_set_deep_review_depth(move |depth: i32| {
            let clamped = depth.clamp(14, 26);
            let _ = lock_state(&state)
                .db
                .set_setting("deep_review_depth", &clamped.to_string());
            if let Some(app) = app_weak.upgrade() {
                app.set_deep_review_depth(clamped);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        app.on_toggle_console(move || {
            if let Some(app) = app_weak.upgrade() {
                let want = !app.get_console_visible();
                let actual = console_win::set_visible(want);
                app.set_console_visible(actual);
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_toggle_console_startup(move || {
            if let Some(app) = app_weak.upgrade() {
                let next = !app.get_console_on_startup();
                app.set_console_on_startup(next);
                let _ = lock_state(&state).db.set_setting(
                    "show_console_on_startup",
                    if next { "true" } else { "false" },
                );
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_toggle_show_eval_bar(move || {
            if let Some(app) = app_weak.upgrade() {
                let next = !app.get_show_eval_bar();
                app.set_show_eval_bar(next);
                let _ = lock_state(&state)
                    .db
                    .set_setting("show_eval_bar", if next { "true" } else { "false" });
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_toggle_show_drill_arrows(move || {
            if let Some(app) = app_weak.upgrade() {
                let next = !app.get_show_drill_arrows();
                app.set_show_drill_arrows(next);
                let _ = lock_state(&state)
                    .db
                    .set_setting("show_drill_arrows", if next { "true" } else { "false" });
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_adjust_drill_hesitation(move |delta: i32| {
            if let Some(app) = app_weak.upgrade() {
                let saved = forge_core::fsrs::save_stepped_hesitation(
                    app.get_drill_hesitation_secs(),
                    delta,
                    |v| {
                        lock_state(&state)
                            .db
                            .set_setting(forge_core::fsrs::DRILL_HESITATION_KEY, v)
                    },
                );
                match saved {
                    Ok(next) => app.set_drill_hesitation_secs(next),
                    Err(e) => eprintln!("settings: could not save the drill hesitation: {e}"),
                }
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_adjust_puzzle_hesitation(move |delta: i32| {
            if let Some(app) = app_weak.upgrade() {
                let saved = forge_core::fsrs::save_stepped_hesitation(
                    app.get_puzzle_hesitation_secs(),
                    delta,
                    |v| {
                        lock_state(&state)
                            .db
                            .set_setting(forge_core::fsrs::PUZZLE_HESITATION_KEY, v)
                    },
                );
                match saved {
                    Ok(next) => app.set_puzzle_hesitation_secs(next),
                    Err(e) => eprintln!("settings: could not save the puzzle hesitation: {e}"),
                }
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_toggle_show_review_arrows(move || {
            if let Some(app) = app_weak.upgrade() {
                let next = !app.get_show_review_arrows();
                app.set_show_review_arrows(next);
                let _ = lock_state(&state)
                    .db
                    .set_setting("show_review_arrows", if next { "true" } else { "false" });
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_toggle_hints_enabled(move || {
            if let Some(app) = app_weak.upgrade() {
                let next = !app.get_hints_enabled();
                app.set_hints_enabled(next);
                let _ = lock_state(&state)
                    .db
                    .set_setting("hints_enabled", if next { "true" } else { "false" });
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_toggle_sound_enabled(move || {
            if let Some(app) = app_weak.upgrade() {
                let next = !app.get_sound_enabled();
                app.set_sound_enabled(next);
                sound::set_enabled(next);
                let _ = lock_state(&state)
                    .db
                    .set_setting("sound_enabled", if next { "true" } else { "false" });
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        app.on_set_coach_avatar(move |avatar: slint::SharedString| {
            let _ = lock_state(&state)
                .db
                .set_setting("coach_avatar", avatar.as_str());
            if let Some(app) = app_weak.upgrade() {
                app.set_coach_avatar(avatar);
            }
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        let refresh = ctx.refresh_data.clone();
        app.on_set_date_format(move |fmt: slint::SharedString| {
            let _ = lock_state(&state)
                .db
                .set_setting("date_format", fmt.as_str());
            if let Some(app) = app_weak.upgrade() {
                app.set_date_format(fmt);
            }
            refresh();
        });
    }
    {
        let state = state.clone();
        let app_weak = app.as_weak();
        let refresh = ctx.refresh_data.clone();
        app.on_set_time_format(move |fmt: slint::SharedString| {
            let _ = lock_state(&state)
                .db
                .set_setting("time_format", fmt.as_str());
            if let Some(app) = app_weak.upgrade() {
                app.set_time_format(fmt);
            }
            refresh();
        });
    }

    app.run().expect("failed to run Slint application");
    // The window is closed. Exiting still runs this thread's thread-local destructors,
    // and dropping the live-analysis worker there waits for its engine thread: seconds
    // mid-search, and sometimes forever, leaving a windowless process behind. Stop it
    // without waiting, then leave. Nothing is saved on close (every change is written
    // when it is made), and the engines quit when their input pipe closes.
    live_ctrl::shutdown();
    std::process::exit(0);
}
