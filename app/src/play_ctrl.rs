use crate::dashboard_ctrl::build_play_course_entries;
use crate::review_analysis::import_and_analyze_pgn;
use crate::state::*;
use crate::util::*;
use crate::*;
use db_manager::SqliteStore;
use engine_controller::maia::{select_nearest_weights, MaiaEngine};
use forge_core::bot::{
    last_move_capture_square, offline_elo_book_move, runtime_seed, sample_lichess_explorer_move,
    select_human_move_with_options, select_weakness_book_move, select_weakness_maia_move,
    select_weighted_book_move, BotMode, BotSelectionOptions, BotStyle, EloProfile,
    EndgameSpecialty, WeaknessSparProfile,
};
use forge_core::clock::{
    format_clock_ms, simulated_bot_think_ms, time_pressure_elo_penalty, ChessClock, TimeControl,
};
use forge_core::coach::coach_move;
use forge_core::personas::{
    all_personas, find_persona, persona_book_move, BotCategory, BotPersona,
};
use forge_core::service::uuid_now;
use forge_core::{fsrs, tree};
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Position};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;

thread_local! {
    static PLAY_CLOCK_TIMER: std::cell::RefCell<Option<slint::Timer>> =
        const { std::cell::RefCell::new(None) };
}

/// Sync the Slint clock display properties from `st.play_clock`.
fn sync_clock_ui(clock: &ChessClock, app: &AppWindow) {
    app.set_play_white_clock(slint::SharedString::from(format_clock_ms(clock.white_ms)));
    app.set_play_black_clock(slint::SharedString::from(format_clock_ms(clock.black_ms)));
    app.set_play_white_low_time(clock.is_time_trouble(true));
    app.set_play_black_low_time(clock.is_time_trouble(false));
}

fn reset_play_hints(st: &mut AppState, app: &AppWindow) {
    st.play_hint_level = 0;
    st.play_hint_uci = None;
    app.set_play_hint_level(0);
    app.set_play_hint_square(-1);
    app.set_play_hint_arrow(slint::SharedString::default());
}

/// Build an adaptive `WeaknessSparProfile` from analyzed game motifs + recent opening deviations.
fn build_weakness_spar_profile(db: &SqliteStore, db_path: &str) -> WeaknessSparProfile {
    let mut profile = WeaknessSparProfile::default();

    // 1. Collect top tactical weakness motifs from analyzed game positions.
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT LOWER(tactical_theme), COUNT(*) AS cnt
         FROM positions
         WHERE tactical_theme IS NOT NULL AND TRIM(tactical_theme) <> ''
           AND mistake_class IN ('Miss', 'Mistake', 'Blunder')
         GROUP BY LOWER(tactical_theme)
         ORDER BY cnt DESC
         LIMIT 5",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
            for motif in rows.flatten() {
                if !motif.trim().is_empty() && !profile.target_motifs.contains(&motif) {
                    profile.target_motifs.push(motif);
                }
            }
        }
    }

    // 2. Collect recent opening deviation FENs and opponent novelties so Spar Weaknesses steers there.
    if let Ok(read_db) = SqliteStore::new(db_path) {
        let svc = forge_core::service::ForgeService::from_store(read_db, db_path, "");
        if let Ok(report) = svc.opening_deviation_report(40) {
            for entry in report.top_user_deviations {
                let key4: String = entry
                    .fen
                    .split_whitespace()
                    .take(4)
                    .collect::<Vec<_>>()
                    .join(" ");
                if !key4.is_empty() {
                    profile.user_deviation_keys.insert(key4);
                }
            }
            for opp in report.top_opponent_novelties {
                let key4: String = opp
                    .fen
                    .split_whitespace()
                    .take(4)
                    .collect::<Vec<_>>()
                    .join(" ");
                if !key4.is_empty() && !opp.played_uci.is_empty() {
                    profile
                        .target_opponent_ucis
                        .entry(key4)
                        .or_default()
                        .push(opp.played_uci);
                }
            }
        }
    }

    profile
}

/// Apply the current hint tier (1 = highlight origin piece, 2 = piece-shaped move arrow)
/// for a resolved `hint_uci`.
fn apply_play_hint_visual(st: &AppState, app: &AppWindow, hint_uci: &str, level: u8) {
    if let Some((from_idx, _)) = crate::board_ui::uci_to_indices(hint_uci) {
        app.set_play_hint_square(from_idx);
    }
    if level >= 2 {
        let flipped = app.get_play_board_flipped();
        let arrow = crate::board_ui::piece_shaped_arrow_svg(&st.play_chess, hint_uci, flipped);
        app.set_play_hint_arrow(slint::SharedString::from(arrow));
    } else {
        app.set_play_hint_arrow(slint::SharedString::default());
    }
}

/// Rule-based draw (threefold repetition / 50-move rule) in the current bot game, rebuilt
/// from the start position and the recorded moves.
pub(crate) fn play_draw_rule(st: &AppState) -> Option<forge_core::draw_rules::DrawRule> {
    use forge_core::draw_rules::{draw_by_rule, position_from_fen, positions_from_uci};
    let start = crate::line_extras_ctrl::play_start_fen()
        .and_then(|f| position_from_fen(&f))
        .unwrap_or_default();
    draw_by_rule(&positions_from_uci(&start, &st.play_moves_uci))
}

/// True when the bot game is over: mate, stalemate, insufficient material or a rule draw.
fn play_game_over(st: &AppState) -> bool {
    st.play_chess.is_game_over() || play_draw_rule(st).is_some()
}

/// Reason text for the end-of-game summary ("Game over" unless a rule draw applies).
fn play_end_reason(st: &AppState) -> &'static str {
    play_draw_rule(st).map_or("Game over", |r| r.text())
}

/// Determine a finished bot game's PGN result tag and a user-facing header,
/// from the user's perspective (`side` is `state.play_side`).
pub(crate) fn bot_game_outcome(
    chess: &Chess,
    side: &str,
    resigned: bool,
) -> (&'static str, &'static str) {
    if resigned {
        let tag = if side == "White" { "0-1" } else { "1-0" };
        return (tag, "Forge Bot won");
    }
    match chess.outcome() {
        Some(shakmaty::Outcome::Decisive { winner }) => {
            let tag = if winner == Color::White { "1-0" } else { "0-1" };
            let user_won = (winner == Color::White) == (side == "White");
            let header = if user_won {
                "You beat Forge Bot!"
            } else {
                "Forge Bot won"
            };
            (tag, header)
        }
        Some(shakmaty::Outcome::Draw) => ("1/2-1/2", "Draw"),
        None => ("*", "Game over"),
    }
}

/// Rebuild a bot game's PGN (SAN movetext) from its recorded UCI moves, embedding
/// the real bot opponent name, Elo, BotId, and local timestamp.
pub(crate) fn build_bot_game_pgn_for_opponent(
    moves: &[String],
    side: &str,
    result_tag: &str,
    opponent_name: &str,
    opponent_elo: Option<u32>,
    bot_id: Option<&str>,
    start_fen: Option<&str>,
) -> Option<String> {
    if moves.is_empty() {
        return None;
    }
    let mut pos = start_fen
        .and_then(forge_core::tablebase::chess_from_fen)
        .unwrap_or_default();
    let mut movetext = String::new();
    for (i, uci_str) in moves.iter().enumerate() {
        let Ok(uci) = uci_str.parse::<Uci>() else {
            break;
        };
        let Ok(m) = uci.to_move(&pos) else { break };
        let san = San::from_move(&pos, &m).to_string();
        if pos.turn() == Color::White {
            movetext.push_str(&format!("{}. ", pos.fullmoves()));
        } else if i == 0 {
            movetext.push_str(&format!("{}... ", pos.fullmoves()));
        }
        movetext.push_str(&san);
        movetext.push(' ');
        pos.play_unchecked(&m);
    }
    let setup_hdr = start_fen
        .map(forge_core::line_notes::start_fen_headers)
        .unwrap_or_default();
    let user_name = std::env::var("LICHESS_USERNAME")
        .or_else(|_| std::env::var("CHESSCOM_USERNAME"))
        .unwrap_or_else(|_| "You".to_string());
    let opp = if opponent_name.trim().is_empty() {
        "Forge Bot"
    } else {
        opponent_name.trim()
    };
    let (w, b, elo_hdr) = if side == "White" {
        (
            user_name.as_str(),
            opp,
            opponent_elo
                .map(|e| format!("[BlackElo \"{e}\"]\n"))
                .unwrap_or_default(),
        )
    } else {
        (
            opp,
            user_name.as_str(),
            opponent_elo
                .map(|e| format!("[WhiteElo \"{e}\"]\n"))
                .unwrap_or_default(),
        )
    };
    let bot_hdr = bot_id
        .filter(|id| !id.trim().is_empty())
        .map(|id| format!("[BotId \"{id}\"]\n"))
        .unwrap_or_default();
    let now = chrono::Local::now();
    let pgn_date = now.format("%Y.%m.%d").to_string();
    let pgn_time = now.format("%H:%M:%S").to_string();
    Some(format!(
        "[Event \"Bot Game\"]\n[White \"{w}\"]\n[Black \"{b}\"]\n{elo_hdr}{bot_hdr}[Result \"{result_tag}\"]\n[Date \"{pgn_date}\"]\n[StartTime \"{pgn_time}\"]\n{setup_hdr}[Round \"{}\"]\n\n{movetext}{result_tag}",
        uuid_now()
    ))
}

/// Rebuild a bot game's PGN (SAN movetext) from its recorded UCI moves.
#[allow(dead_code)]
pub(crate) fn build_bot_game_pgn(moves: &[String], side: &str, result_tag: &str) -> Option<String> {
    build_bot_game_pgn_for_opponent(moves, side, result_tag, "Forge Bot", None, None, None)
}

fn category_ui_label(cat: BotCategory) -> &'static str {
    match cat {
        BotCategory::Beginner => "Beginner",
        BotCategory::Club => "Club",
        BotCategory::GambitsAndTraps => "Gambits",
        BotCategory::EndgameSpecialist => "Endgame",
        BotCategory::Grandmaster => "GM",
    }
}

fn specialty_ui_label(spec: EndgameSpecialty) -> &'static str {
    match spec {
        EndgameSpecialty::None => "",
        EndgameSpecialty::RookActivity => "Rook Endgames",
        EndgameSpecialty::PawnEndgames => "Pawn Endgames",
        EndgameSpecialty::KnightForks => "Knight Tactics",
        EndgameSpecialty::BackRankAndQueens => "Back-Rank & Queens",
        EndgameSpecialty::BishopPair => "Bishop Pair",
    }
}

fn apply_persona_to_ui(app: &AppWindow, p: &BotPersona) {
    app.set_play_persona_id(slint::SharedString::from(p.id));
    app.set_play_persona_name(slint::SharedString::from(p.name));
    app.set_play_persona_title(slint::SharedString::from(p.title));
    app.set_play_persona_bio(slint::SharedString::from(p.bio));
    app.set_play_persona_opening_tag(slint::SharedString::from(p.opening_tag));
    app.set_play_persona_specialty(slint::SharedString::from(specialty_ui_label(
        p.endgame_specialty,
    )));
    app.set_play_elo(p.elo as i32);
    app.set_play_style(slint::SharedString::from(p.style.as_str()));
}

/// Populate the PlayPage character roster and select the default character persona.
pub(crate) fn init_personas(app: &AppWindow, state: &Arc<Mutex<AppState>>) {
    let entries: Vec<BotPersonaEntry> = all_personas()
        .iter()
        .map(|p| BotPersonaEntry {
            id: slint::SharedString::from(p.id),
            name: slint::SharedString::from(p.name),
            title: slint::SharedString::from(p.title),
            category: slint::SharedString::from(category_ui_label(p.category)),
            elo: p.elo as i32,
            style: slint::SharedString::from(p.style.as_str()),
            bio: slint::SharedString::from(p.bio),
            opening_tag: slint::SharedString::from(p.opening_tag),
            specialty: slint::SharedString::from(specialty_ui_label(p.endgame_specialty)),
        })
        .collect();
    app.set_play_personas(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        entries,
    ))));
    let initial = find_persona("merry_and_pippin").or_else(|| all_personas().first());
    if let Some(p) = initial {
        apply_persona_to_ui(app, p);
        let mut st = lock_state(state);
        st.play_persona_id = Some(p.id.to_string());
        st.play_bot_style = p.style;
        st.play_endgame_specialty = p.endgame_specialty;
        st.play_trap_affinity = p.trap_affinity;
    }
}

pub(crate) enum BotTurnOutcome {
    Played {
        uci: String,
        in_book: bool,
        source_label: String,
        eval_cp_white: Option<i32>,
    },
    GameOver(String),
    EngineError(String),
}

pub(crate) fn handle_play_move(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data: &RefreshFn,
    uci_try: &str,
) {
    let Some(app) = app_weak.upgrade() else {
        return;
    };
    let mut st = lock_state(state);
    let mv = uci_try
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(&st.play_chess).ok());
    let Some(m) = mv else {
        illegal_feedback();
        app.set_play_status(slint::SharedString::from("Illegal move."));
        return;
    };
    let played_uci = Uci::from_move(&m, CastlingMode::Standard).to_string();

    // Clear hints & prior coach alert on the user's move.
    reset_play_hints(&mut st, &app);
    app.set_play_coach_note(slint::SharedString::default());

    // Book check BEFORE playing: was this position in book, and did we deviate?
    let key = tree::position_key(&st.play_chess);
    let side = st.play_side.clone();
    let raw_edges = match (st.play_bot_mode, st.play_course_id.as_deref()) {
        (BotMode::FocusedPrep | BotMode::SparWeaknesses, Some(cid)) => st
            .db
            .get_repertoire_moves_for_course(&key, &side, cid)
            .unwrap_or_default(),
        _ => st
            .db
            .get_repertoire_moves_from(&key, &side)
            .unwrap_or_default(),
    };
    let my_edges: Vec<_> = raw_edges.into_iter().filter(|e| e.is_my_move).collect();
    if !my_edges.is_empty() {
        if my_edges.iter().any(|e| e.uci == played_uci) {
            st.play_plies_in_book += 1;
        } else {
            let today_days = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                / 86400;
            let expected: Vec<String> = my_edges.iter().map(|e| e.san.clone()).collect();
            for e in &my_edges {
                if let Err(err) = tree::grade_edge_with_event(
                    &mut st.db,
                    e,
                    fsrs::Rating::Again,
                    today_days,
                    "bot_deviation",
                    None,
                    None,
                ) {
                    eprintln!("play: failed to record deviation for edge {}: {err}", e.id);
                }
            }
            let move_no = st.play_moves_uci.len() / 2 + 1;
            st.play_deviations.push(format!(
                "Move {}: played {played_uci}, book expected {}",
                move_no,
                expected.join(" / ")
            ));
            if st.play_left_book_at.is_none() {
                st.play_left_book_at = Some(st.play_moves_uci.len() as u32);
            }
            // Non-spoiler mid-game coach alert!
            let non_spoiler_idea = my_edges
                .first()
                .and_then(|e| coach_move(&st.play_chess, &e.uci, e.comment.as_deref()))
                .map(|g| g.idea_hint)
                .unwrap_or_else(|| "Your repertoire had a different plan here.".to_string());
            app.set_play_coach_note(slint::SharedString::from(format!(
                "Coach: Left repertoire book (added to review). Idea: {non_spoiler_idea} Hit 'Takeback & Retry' to retry!"
            )));
        }
    }

    // Track capture square for human-like recapture recognition & extract smooth animation before playing.
    let mover_is_white = st.play_chess.turn() == Color::White;
    st.play_last_opp_capture_sq = last_move_capture_square(&st.play_chess, &played_uci);
    let anim_spec = extract_move_anim(&st.play_chess, &played_uci);

    let (from_idx, to_idx) = move_feedback(&st.play_chess, &played_uci);
    st.play_chess.play_unchecked(&m);
    if st.play_clock.tc.is_timed() {
        st.play_clock.commit_move(mover_is_white);
        st.play_clock.start();
        st.play_clock_last_tick = Some(std::time::Instant::now());
        sync_clock_ui(&st.play_clock, &app);
    }

    app.set_play_last_move_from(from_idx);
    app.set_play_last_move_to(to_idx);
    st.play_moves_uci.push(played_uci);
    st.play_eval_history.push(None);
    app.set_play_can_takeback(!st.play_moves_uci.is_empty());
    let fen = Fen::from_position(st.play_chess.clone(), EnPassantMode::Legal).to_string();
    let game_over = play_game_over(&st);
    app.set_play_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        fen_to_pieces(&fen),
    ))));
    sync_play_captured_pieces(&app, &fen);
    if let Some(spec) = anim_spec {
        start_play_anim(&app, spec);
    }

    if game_over {
        app.set_play_eval_ratio(board_ui::eval_white_ratio_for_fen(None, Some(&fen)));
        app.set_play_eval_label(slint::SharedString::from(board_ui::eval_bar_label_for_fen(
            None,
            Some(&fen),
        )));
        let reason = play_end_reason(&st);
        let pgn = finish_play_game(&mut st, &app, reason, None);
        drop(st);
        if let Some(pgn) = pgn {
            if let Some(gid) = import_and_analyze_pgn(state, app_weak, refresh_data, &pgn, false) {
                lock_state(state).last_play_game_id = Some(gid.clone());
                app.set_game_review_game_id(slint::SharedString::from(gid));
            }
        }
        return;
    }
    drop(st);
    trigger_bot_turn(state, app_weak, refresh_data);
}

/// Apply a bot turn outcome on the UI thread (for both instant book replies and async engine/API).
pub(crate) fn apply_bot_turn_outcome(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data: &RefreshFn,
    expected_gen: u64,
    outcome: BotTurnOutcome,
) {
    let Some(app) = app_weak.upgrade() else {
        return;
    };
    let mut st = lock_state(state);
    if st.play_generation != expected_gen || !app.get_play_active() {
        app.set_play_thinking(false);
        return;
    }
    app.set_play_thinking(false);
    match outcome {
        BotTurnOutcome::Played {
            uci: uci_str,
            in_book,
            source_label,
            eval_cp_white,
        } => {
            if in_book {
                st.play_plies_in_book += 1;
            } else if st.play_left_book_at.is_none() {
                st.play_left_book_at = Some(st.play_moves_uci.len() as u32);
            }
            app.set_play_book_state(slint::SharedString::from(source_label));
            let valid_move = uci_str
                .parse::<Uci>()
                .ok()
                .and_then(|u| u.to_move(&st.play_chess).ok());
            let Some(m) = valid_move else {
                app.set_play_status(slint::SharedString::from(format!(
                    "Bot move {uci_str} not legal here — game ended."
                )));
                let pgn = finish_play_game(&mut st, &app, "Game over", None);
                drop(st);
                if let Some(pgn) = pgn {
                    if let Some(gid) =
                        import_and_analyze_pgn(state, app_weak, refresh_data, &pgn, false)
                    {
                        lock_state(state).last_play_game_id = Some(gid.clone());
                        app.set_game_review_game_id(slint::SharedString::from(gid));
                    }
                }
                return;
            };
            let bot_is_white = st.play_chess.turn() == Color::White;
            let san = San::from_move(&st.play_chess, &m).to_string();
            let anim_spec = extract_move_anim(&st.play_chess, &uci_str);
            let (from_idx, to_idx) = move_feedback(&st.play_chess, &uci_str);
            st.play_chess.play_unchecked(&m);
            if st.play_clock.tc.is_timed() {
                st.play_clock.commit_move(bot_is_white);
                st.play_clock.start();
                st.play_clock_last_tick = Some(std::time::Instant::now());
                sync_clock_ui(&st.play_clock, &app);
            }
            reset_play_hints(&mut st, &app);
            app.set_play_last_move_from(from_idx);
            app.set_play_last_move_to(to_idx);
            st.play_moves_uci.push(uci_str);
            st.play_eval_history.push(eval_cp_white);
            app.set_play_can_takeback(!st.play_moves_uci.is_empty());
            let fen = Fen::from_position(st.play_chess.clone(), EnPassantMode::Legal).to_string();
            app.set_play_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(&fen),
            ))));
            sync_play_captured_pieces(&app, &fen);
            let need_bg_eval = eval_cp_white.is_none() && !play_game_over(&st);
            let bg_eval_args = if need_bg_eval {
                Some((
                    st.play_generation,
                    st.play_moves_uci.clone(),
                    fen.clone(),
                    st.play_chess.turn() == Color::White,
                    st.stockfish_path.clone(),
                    st.play_engine.clone(),
                ))
            } else {
                None
            };
            if eval_cp_white.is_some() || play_game_over(&st) {
                app.set_play_eval_ratio(board_ui::eval_white_ratio_for_fen(
                    eval_cp_white,
                    Some(&fen),
                ));
                app.set_play_eval_label(slint::SharedString::from(
                    board_ui::eval_bar_label_for_fen(eval_cp_white, Some(&fen)),
                ));
            }
            if let Some(spec) = anim_spec {
                start_play_anim(&app, spec);
            }
            if play_game_over(&st) {
                let reason = play_end_reason(&st);
                app.set_play_status(slint::SharedString::from(if reason == "Game over" {
                    format!("Bot played {san}. Game over.")
                } else {
                    format!("Bot played {san}. {reason}.")
                }));
                let pgn = finish_play_game(&mut st, &app, reason, None);
                drop(st);
                if let Some(pgn) = pgn {
                    if let Some(gid) =
                        import_and_analyze_pgn(state, app_weak, refresh_data, &pgn, false)
                    {
                        lock_state(state).last_play_game_id = Some(gid.clone());
                        app.set_game_review_game_id(slint::SharedString::from(gid));
                    }
                }
            } else {
                app.set_play_status(slint::SharedString::from(format!(
                    "Bot played {san}. Your move."
                )));
                drop(st);
                if let Some((gen, moves_snap, fen_snap, side_white, sf_path, play_engine)) =
                    bg_eval_args
                {
                    spawn_play_eval_refresh(PlayEvalRefreshReq {
                        state: state.clone(),
                        app_weak: app_weak.clone(),
                        expected_gen: gen,
                        moves_uci: moves_snap,
                        fen: fen_snap,
                        side_is_white: side_white,
                        sf_path,
                        play_engine,
                    });
                }
            }
        }
        BotTurnOutcome::GameOver(msg) | BotTurnOutcome::EngineError(msg) => {
            app.set_play_status(slint::SharedString::from(msg));
            let pgn = finish_play_game(&mut st, &app, "Game over", None);
            drop(st);
            if let Some(pgn) = pgn {
                if let Some(gid) =
                    import_and_analyze_pgn(state, app_weak, refresh_data, &pgn, false)
                {
                    lock_state(state).last_play_game_id = Some(gid.clone());
                    app.set_game_review_game_id(slint::SharedString::from(gid));
                }
            }
        }
    }
}

/// Snapshot needed to evaluate the active Play board off the UI thread.
struct PlayEvalRefreshReq {
    state: Arc<Mutex<AppState>>,
    app_weak: slint::Weak<AppWindow>,
    expected_gen: u64,
    moves_uci: Vec<String>,
    fen: String,
    side_is_white: bool,
    sf_path: String,
    play_engine: Arc<Mutex<Option<engine_controller::StockfishEngine>>>,
}

/// Runs a fast depth-12 Stockfish evaluation off the UI thread (e.g., after a takeback
/// to a book/Maia position or after an instant book reply) and updates the live eval bar
/// if the game generation is still current.
fn spawn_play_eval_refresh(req: PlayEvalRefreshReq) {
    thread::spawn(move || {
        let eval_cp_white = {
            let mut guard = req.play_engine.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                if let Ok(engine) = engine_controller::StockfishEngine::new(&req.sf_path) {
                    *guard = Some(engine);
                }
            }
            let cfg = engine_controller::AnalysisConfig {
                depth: 12,
                multipv: 1,
            };
            match guard.as_mut() {
                Some(engine) => match engine.analyze_moves_from(
                    crate::line_extras_ctrl::play_start_fen().as_deref(),
                    &req.moves_uci,
                    cfg,
                ) {
                    Ok(res) => res
                        .variations
                        .first()
                        .map(|v| v.score.to_cp_side_to_move())
                        .map(|cp| {
                            if req.side_is_white {
                                cp
                            } else {
                                cp.saturating_neg()
                            }
                        }),
                    Err(_) => None,
                },
                None => None,
            }
        };

        let Some(cp_white) = eval_cp_white else {
            return;
        };
        let target_ply = req.moves_uci.len();
        let state_ui = req.state;
        let app_weak_ui = req.app_weak;
        let expected_gen = req.expected_gen;
        let fen_ui = req.fen;
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = app_weak_ui.upgrade() else {
                return;
            };
            let mut st = lock_state(&state_ui);
            if st.play_generation != expected_gen || !app.get_play_active() {
                return;
            }
            if let Some(slot) = st.play_eval_history.get_mut(target_ply) {
                *slot = Some(cp_white);
            }
            drop(st);
            app.set_play_eval_ratio(board_ui::eval_white_ratio_for_fen(
                Some(cp_white),
                Some(&fen_ui),
            ));
            app.set_play_eval_label(slint::SharedString::from(board_ui::eval_bar_label_for_fen(
                Some(cp_white),
                Some(&fen_ui),
            )));
        });
    });
}

/// Bot plays one move according to the active mode (`FocusedPrep`, `NaturalHuman`, or
/// `SparWeaknesses`), engine backend (`stockfish` or `maia`), and simulated clock/time pressure.
pub(crate) fn trigger_bot_turn(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    refresh_data: &RefreshFn,
) {
    let Some(app) = app_weak.upgrade() else {
        return;
    };

    let (
        gen,
        bot_mode,
        bot_style,
        endgame_specialty,
        trap_affinity,
        active_persona,
        engine_kind,
        maia_install,
        maia_engine,
        weakness_profile,
        bot_remaining_ms,
        book_pick,
        chess_snapshot,
        moves_uci,
        last_cap_sq,
        sf_path,
        play_engine,
        lichess_cache,
        game_over,
    ) = {
        let st = lock_state(state);
        if play_game_over(&st) {
            (
                st.play_generation,
                st.play_bot_mode,
                st.play_bot_style,
                st.play_endgame_specialty,
                st.play_trap_affinity,
                None,
                st.play_engine_kind.clone(),
                st.play_maia_install.clone(),
                st.play_maia_engine.clone(),
                st.play_weakness_profile.clone(),
                None,
                None,
                st.play_chess.clone(),
                Vec::new(),
                None,
                String::new(),
                st.play_engine.clone(),
                st.play_lichess_cache.clone(),
                true,
            )
        } else {
            let bot_is_white = st.play_chess.turn() == Color::White;
            let bot_rem = st
                .play_clock
                .tc
                .is_timed()
                .then(|| st.play_clock.remaining_ms(bot_is_white));
            let persona = st.play_persona_id.as_deref().and_then(find_persona);
            let seed = runtime_seed(st.play_generation ^ (st.play_moves_uci.len() as u64));
            let book_pick = if let Some(p) = persona {
                // 1. Persona's signature opening/trap book first.
                if let Some(uci) = persona_book_move(p, &st.play_chess, &st.play_moves_uci, seed) {
                    Some((
                        uci,
                        format!("{} signature book ({})", p.name, p.opening_tag),
                    ))
                } else {
                    // 2. Persona's linked courses in the user's repertoire DB.
                    let key = tree::position_key(&st.play_chess);
                    let mut db_pick = None;
                    for cid in p.preferred_course_ids {
                        let weighted = st
                            .db
                            .get_weighted_opponent_moves(&key, &st.play_side, Some(cid))
                            .unwrap_or_default();
                        if let Some(rec) = select_weighted_book_move(&weighted, seed) {
                            db_pick = Some((
                                rec.uci.clone(),
                                format!("{} repertoire ({})", p.name, p.opening_tag),
                            ));
                            break;
                        }
                    }
                    db_pick
                }
            } else if matches!(
                st.play_bot_mode,
                BotMode::FocusedPrep | BotMode::SparWeaknesses
            ) {
                let key = tree::position_key(&st.play_chess);
                let weighted = st
                    .db
                    .get_weighted_opponent_moves(&key, &st.play_side, st.play_course_id.as_deref())
                    .unwrap_or_default();
                let picked = if st.play_bot_mode == BotMode::SparWeaknesses {
                    select_weakness_book_move(
                        &weighted,
                        &st.play_chess,
                        &st.play_weakness_profile,
                        seed,
                    )
                } else {
                    select_weighted_book_move(&weighted, seed)
                };
                picked.map(|rec| {
                    let label = match (st.play_bot_mode, st.play_course_id.is_some()) {
                        (BotMode::SparWeaknesses, true) => {
                            format!("Sparring book: {}", st.play_course_title)
                        }
                        (BotMode::SparWeaknesses, false) => {
                            "Sparring your weak lines (book)".to_string()
                        }
                        (_, true) => format!("Course book: {}", st.play_course_title),
                        (_, false) => "Repertoire book (weighted)".to_string(),
                    };
                    (rec.uci.clone(), label)
                })
            } else {
                None
            };
            (
                st.play_generation,
                st.play_bot_mode,
                st.play_bot_style,
                st.play_endgame_specialty,
                st.play_trap_affinity,
                persona,
                st.play_engine_kind.clone(),
                st.play_maia_install.clone(),
                st.play_maia_engine.clone(),
                st.play_weakness_profile.clone(),
                bot_rem,
                book_pick,
                st.play_chess.clone(),
                st.play_moves_uci.clone(),
                st.play_last_opp_capture_sq,
                st.stockfish_path.clone(),
                st.play_engine.clone(),
                st.play_lichess_cache.clone(),
                false,
            )
        }
    };

    if game_over {
        apply_bot_turn_outcome(
            state,
            app_weak,
            refresh_data,
            gen,
            BotTurnOutcome::GameOver("Game over.".to_string()),
        );
        return;
    }

    let elo = (app.get_play_elo().clamp(600, 2600)) as u32;
    let time_penalty = bot_remaining_ms.map(time_pressure_elo_penalty).unwrap_or(0);
    let effective_elo = elo.saturating_sub(time_penalty).clamp(600, 2600);

    // Book move reply: run with a brief natural pace off the UI thread so the user sees
    // their own piece finish gliding before the bot smoothly glides its reply!
    if let Some((uci, source_label)) = book_pick {
        app.set_play_thinking(true);
        app.set_play_status(slint::SharedString::from("Bot is thinking…"));
        let state_bg = state.clone();
        let app_weak_bg = app_weak.clone();
        let refresh_bg = refresh_data.clone();
        let seed = runtime_seed(gen ^ ((moves_uci.len() as u64) << 12));
        let delay_ms = simulated_bot_think_ms(elo, true, false, 0, bot_remaining_ms, seed);
        thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(delay_ms));
            let _ = slint::invoke_from_event_loop(move || {
                apply_bot_turn_outcome(
                    &state_bg,
                    &app_weak_bg,
                    &refresh_bg,
                    gen,
                    BotTurnOutcome::Played {
                        uci,
                        in_book: true,
                        source_label,
                        eval_cp_white: None,
                    },
                );
            });
        });
        return;
    }

    let profile = EloProfile::for_elo(effective_elo);
    app.set_play_thinking(true);
    app.set_play_status(slint::SharedString::from("Bot is thinking…"));

    let state_bg = state.clone();
    let app_weak_bg = app_weak.clone();
    let refresh_bg = refresh_data.clone();
    thread::spawn(move || {
        let started_think = std::time::Instant::now();
        let seed = runtime_seed(gen ^ ((moves_uci.len() as u64) << 16));

        // 1. In NaturalHuman mode, consult the Lichess human opening explorer (or offline Elo book).
        if bot_mode == BotMode::NaturalHuman && moves_uci.len() < profile.opening_book_max_plies {
            let fen = Fen::from_position(chess_snapshot.clone(), EnPassantMode::Legal).to_string();
            let cache_key = format!(
                "{}|{:?}",
                tree::position_key(&chess_snapshot),
                profile.lichess_brackets
            );
            let cached = lichess_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&cache_key)
                .cloned();

            let explorer_resp = match cached {
                Some(resp) => Some(resp),
                None => {
                    let fetched = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .ok()
                        .and_then(|rt| {
                            let client = lichess_client::LichessClient::new("");
                            rt.block_on(client.explorer_lichess(
                                &fen,
                                profile.lichess_brackets,
                                &["blitz", "rapid", "classical"],
                            ))
                            .ok()
                        });
                    if let Some(ref resp) = fetched {
                        let mut guard = lichess_cache.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.len() > 256 {
                            guard.clear();
                        }
                        guard.insert(cache_key, resp.clone());
                    }
                    fetched
                }
            };

            if let Some(resp) = explorer_resp {
                if let Some((uci, _san)) =
                    sample_lichess_explorer_move(&resp, &chess_snapshot, seed)
                {
                    let lo = profile.lichess_brackets.first().copied().unwrap_or(elo);
                    let hi = profile.lichess_brackets.last().copied().unwrap_or(elo);
                    let target_ms =
                        simulated_bot_think_ms(elo, true, false, 0, bot_remaining_ms, seed);
                    let elapsed = started_think.elapsed().as_millis() as u64;
                    if target_ms > elapsed {
                        thread::sleep(std::time::Duration::from_millis(target_ms - elapsed));
                    }
                    let outcome = BotTurnOutcome::Played {
                        uci,
                        in_book: true,
                        source_label: format!("Lichess {lo}–{hi} human book"),
                        eval_cp_white: None,
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        apply_bot_turn_outcome(&state_bg, &app_weak_bg, &refresh_bg, gen, outcome);
                    });
                    return;
                }
            }

            if let Some(uci) = offline_elo_book_move(&chess_snapshot, elo, seed) {
                let target_ms = simulated_bot_think_ms(elo, true, false, 0, bot_remaining_ms, seed);
                let elapsed = started_think.elapsed().as_millis() as u64;
                if target_ms > elapsed {
                    thread::sleep(std::time::Duration::from_millis(target_ms - elapsed));
                }
                let outcome = BotTurnOutcome::Played {
                    uci,
                    in_book: true,
                    source_label: format!("Elo {elo} opening book (offline)"),
                    eval_cp_white: None,
                };
                let _ = slint::invoke_from_event_loop(move || {
                    apply_bot_turn_outcome(&state_bg, &app_weak_bg, &refresh_bg, gen, outcome);
                });
                return;
            }
        }

        // 2. Optional Maia (Lc0) backend when selected and installed.
        if engine_kind == "maia" {
            if let Some(install) = maia_install.as_ref() {
                if let Some(weight) = select_nearest_weights(&install.weights, effective_elo) {
                    let maia_move = {
                        let mut guard = maia_engine.lock().unwrap_or_else(|e| e.into_inner());
                        let needs_spawn = match guard.as_ref() {
                            Some((loaded_elo, _)) => *loaded_elo != weight.elo,
                            None => true,
                        };
                        if needs_spawn {
                            let backend = engine_controller::maia::current_backend_choice(install);
                            *guard = MaiaEngine::new_with_backend(
                                &install.lc0_path,
                                &weight.path,
                                backend.name.as_deref(),
                            )
                            .ok()
                            .map(|eng| (weight.elo, eng));
                        }
                        match guard.as_mut() {
                            Some((_, eng)) => {
                                if bot_mode == BotMode::SparWeaknesses {
                                    match eng.candidate_moves_from_start(
                                        crate::line_extras_ctrl::play_start_fen().as_deref(),
                                        &moves_uci,
                                    ) {
                                        Ok(candidates) => select_weakness_maia_move(
                                            &candidates,
                                            &chess_snapshot,
                                            &weakness_profile,
                                            seed,
                                        ),
                                        Err(_) => {
                                            *guard = None;
                                            None
                                        }
                                    }
                                } else {
                                    match eng.best_move_from_start(
                                        crate::line_extras_ctrl::play_start_fen().as_deref(),
                                        &moves_uci,
                                    ) {
                                        Ok(uci) => Some(uci),
                                        Err(_) => {
                                            *guard = None;
                                            None
                                        }
                                    }
                                }
                            }
                            None => None,
                        }
                    };
                    if let Some(uci) = maia_move {
                        let target_ms =
                            simulated_bot_think_ms(elo, false, false, 0, bot_remaining_ms, seed);
                        let elapsed = started_think.elapsed().as_millis() as u64;
                        if target_ms > elapsed {
                            thread::sleep(std::time::Duration::from_millis(target_ms - elapsed));
                        }
                        let tp_note = if time_penalty > 0 {
                            " [time trouble]"
                        } else {
                            ""
                        };
                        let outcome = BotTurnOutcome::Played {
                            uci,
                            in_book: false,
                            source_label: format!("Maia {} (Lc0){tp_note}", weight.elo),
                            eval_cp_white: None,
                        };
                        let _ = slint::invoke_from_event_loop(move || {
                            apply_bot_turn_outcome(
                                &state_bg,
                                &app_weak_bg,
                                &refresh_bg,
                                gen,
                                outcome,
                            );
                        });
                        return;
                    }
                }
            }
        }

        // 3. Stockfish MultiPV + human-plausibility / weakness-sparring / time-pressure model.
        let mut pv1_gap_cp = 0i32;
        let mut is_recap = false;
        let outcome = {
            let mut guard = play_engine.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                match engine_controller::StockfishEngine::new(&sf_path) {
                    Ok(engine) => *guard = Some(engine),
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            apply_bot_turn_outcome(
                                &state_bg,
                                &app_weak_bg,
                                &refresh_bg,
                                gen,
                                BotTurnOutcome::EngineError(format!(
                                    "Engine unavailable — book-only mode ended the game. ({e})"
                                )),
                            );
                        });
                        return;
                    }
                }
            }

            let cfg = engine_controller::AnalysisConfig {
                depth: profile.search_depth,
                multipv: profile.multipv,
            };

            match guard.as_mut() {
                Some(engine) => match engine.analyze_moves_from(
                    crate::line_extras_ctrl::play_start_fen().as_deref(),
                    &moves_uci,
                    cfg,
                ) {
                    Ok(res) => {
                        if res.variations.len() >= 2 {
                            let c1 = res.variations[0].score.to_cp_side_to_move();
                            let c2 = res.variations[1].score.to_cp_side_to_move();
                            pv1_gap_cp = c1.saturating_sub(c2).max(0);
                        }
                        if let (Some(cap_sq), Some(first_uci)) = (
                            last_cap_sq,
                            res.variations.first().and_then(|v| v.pv.first()),
                        ) {
                            if let Ok(u) = first_uci.parse::<Uci>() {
                                if let Ok(mv) = u.to_move(&chess_snapshot) {
                                    is_recap = mv.is_capture() && mv.to() == cap_sq;
                                }
                            }
                        }

                        let opts = BotSelectionOptions {
                            last_opp_capture_sq: last_cap_sq,
                            time_pressure_elo_penalty: time_penalty,
                            weakness_profile: (bot_mode == BotMode::SparWeaknesses)
                                .then_some(&weakness_profile),
                            endgame_specialty,
                            trap_affinity,
                        };

                        let chosen = select_human_move_with_options(
                            &chess_snapshot,
                            &res.variations,
                            elo,
                            bot_style,
                            &opts,
                            seed,
                        )
                        .or(if res.bestmove.is_empty() {
                            None
                        } else {
                            Some(res.bestmove)
                        });
                        match chosen {
                            Some(uci) => {
                                let chosen_stm_cp = res
                                    .variations
                                    .iter()
                                    .find(|v| v.pv.first().is_some_and(|m| m == &uci))
                                    .or_else(|| res.variations.first())
                                    .map(|v| v.score.to_cp_side_to_move());
                                let eval_cp_white = chosen_stm_cp.map(|cp| {
                                    if chess_snapshot.turn() == Color::White {
                                        cp
                                    } else {
                                        cp.saturating_neg()
                                    }
                                });
                                let tp_note = if time_penalty > 0 {
                                    format!(" [time pressure -{time_penalty}]")
                                } else {
                                    String::new()
                                };
                                let maia_fb = if engine_kind == "maia" {
                                    " (Maia fallback)"
                                } else {
                                    ""
                                };
                                let source_label = if let Some(p) = active_persona {
                                    let spec = specialty_ui_label(p.endgame_specialty);
                                    if spec.is_empty() {
                                        format!(
                                            "{} ({} · {}){tp_note}",
                                            p.name,
                                            p.elo,
                                            p.style.as_str()
                                        )
                                    } else {
                                        format!("{} ({} · {}){tp_note}", p.name, p.elo, spec)
                                    }
                                } else {
                                    match bot_mode {
                                        BotMode::FocusedPrep => format!(
                                            "Out of book — Human Elo {elo} ({}){maia_fb}{tp_note}",
                                            bot_style.as_str()
                                        ),
                                        BotMode::SparWeaknesses => format!(
                                            "Sparring Weaknesses — Elo {elo} ({}){maia_fb}{tp_note}",
                                            bot_style.as_str()
                                        ),
                                        BotMode::NaturalHuman => format!(
                                            "Human Elo {elo} ({}){maia_fb}{tp_note}",
                                            bot_style.as_str()
                                        ),
                                    }
                                };
                                BotTurnOutcome::Played {
                                    uci,
                                    in_book: false,
                                    source_label,
                                    eval_cp_white,
                                }
                            }
                            None => BotTurnOutcome::EngineError(
                                "Engine returned no legal move.".to_string(),
                            ),
                        }
                    }
                    Err(e) => {
                        *guard = None;
                        BotTurnOutcome::EngineError(format!("Engine error: {e}"))
                    }
                },
                None => BotTurnOutcome::EngineError("Engine session unavailable.".to_string()),
            }
        };

        if matches!(outcome, BotTurnOutcome::Played { .. }) {
            let target_ms =
                simulated_bot_think_ms(elo, false, is_recap, pv1_gap_cp, bot_remaining_ms, seed);
            let elapsed = started_think.elapsed().as_millis() as u64;
            if target_ms > elapsed {
                thread::sleep(std::time::Duration::from_millis(target_ms - elapsed));
            }
        }

        let _ = slint::invoke_from_event_loop(move || {
            apply_bot_turn_outcome(&state_bg, &app_weak_bg, &refresh_bg, gen, outcome);
        });
    });
}

/// End the bot game: build the summary, determine the outcome, show the Game
/// Review Brief, and return the PGN to auto-analyze — the caller must drop its
/// state lock before importing it.
pub(crate) fn finish_play_game(
    state: &mut AppState,
    app: &AppWindow,
    reason: &str,
    flagged_color: Option<Color>,
) -> Option<String> {
    app.set_play_active(false);
    state.play_clock.stop();
    state.play_clock_last_tick = None;
    reset_play_hints(state, app);
    app.set_play_can_takeback(false);
    // Release background engine processes off the UI thread so Drop's wait never stalls UI.
    if let Some(engine) = state
        .play_engine
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        thread::spawn(move || drop(engine));
    }
    if let Some((_, maia)) = state
        .play_maia_engine
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        thread::spawn(move || drop(maia));
    }

    let total = state.play_moves_uci.len();
    app.set_play_can_review(total > 0);
    let mut summary = format!(
        "{reason} after {total} plies. Book moves played: {}.",
        state.play_plies_in_book
    );
    if let Some(ply) = state.play_left_book_at {
        summary.push_str(&format!(" Left book at ply {}.", ply + 1));
    }
    if state.play_deviations.is_empty() {
        summary.push_str(" No deviations from your repertoire — clean prep!");
    } else {
        summary.push_str(&format!(
            " Deviations (now due for review): {}",
            state.play_deviations.join(" | ")
        ));
    }
    app.set_play_summary(slint::SharedString::from(summary));

    let active_persona = state.play_persona_id.as_deref().and_then(find_persona);
    let opp_name = active_persona.map(|p| p.name).unwrap_or("Forge Bot");
    let opp_elo = active_persona
        .map(|p| p.elo)
        .or_else(|| Some(app.get_play_elo().clamp(600, 2600) as u32));
    let opp_bot_id = active_persona.map(|p| p.id).or(Some("custom_engine"));

    let (result_tag, base_header) = match flagged_color {
        Some(Color::White) => {
            let user_won = state.play_side == "Black";
            (
                "0-1",
                if user_won {
                    "Forge Bot flagged — You won!"
                } else {
                    "You flagged on time"
                },
            )
        }
        Some(Color::Black) => {
            let user_won = state.play_side == "White";
            (
                "1-0",
                if user_won {
                    "Forge Bot flagged — You won!"
                } else {
                    "You flagged on time"
                },
            )
        }
        None => match (reason == "Resigned", play_draw_rule(state)) {
            (false, Some(rule)) if !state.play_chess.is_game_over() => ("1/2-1/2", rule.text()),
            _ => bot_game_outcome(&state.play_chess, &state.play_side, reason == "Resigned"),
        },
    };
    let header = base_header.replace("Forge Bot", opp_name);
    if !state.play_moves_uci.is_empty() {
        app.set_game_review_result_text(slint::SharedString::from(header));
        app.set_show_game_review_brief(true);
        app.set_game_review_game_id(slint::SharedString::from(""));
        app.set_game_review_stats(slint::ModelRc::from(Rc::new(slint::VecModel::from(Vec::<
            ReviewStatEntry,
        >::new(
        )))));
        app.set_game_review_accuracy_text(slint::SharedString::from(""));
        app.set_game_review_coach_summary(slint::SharedString::from(""));
        app.set_review_status(slint::SharedString::from("Running Quick Analysis..."));
    }

    build_bot_game_pgn_for_opponent(
        &state.play_moves_uci,
        &state.play_side,
        result_tag,
        opp_name,
        opp_elo,
        opp_bot_id,
        crate::line_extras_ctrl::play_start_fen().as_deref(),
    )
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let app_weak = app.as_weak();
    let refresh_data = ctx.refresh_data.clone();

    // Live 100ms clock ticker for timed Play-vs-Bot games.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data = refresh_data.clone();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(100),
            move || {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                if !app.get_play_active() {
                    return;
                }
                let flagged_pgn = {
                    let mut st = lock_state(&state);
                    if !st.play_clock.running || !st.play_clock.tc.is_timed() {
                        return;
                    }
                    let now = std::time::Instant::now();
                    let elapsed = st
                        .play_clock_last_tick
                        .map(|t| now.saturating_duration_since(t).as_millis() as u64)
                        .unwrap_or(0);
                    st.play_clock_last_tick = Some(now);
                    let flagged = st.play_clock.tick(elapsed);
                    sync_clock_ui(&st.play_clock, &app);
                    if let Some(color) = flagged {
                        st.play_generation = st.play_generation.wrapping_add(1);
                        let who = if color == Color::White {
                            "White"
                        } else {
                            "Black"
                        };
                        app.set_play_thinking(false);
                        app.set_play_status(slint::SharedString::from(format!(
                            "Time out — {who} flagged."
                        )));
                        finish_play_game(&mut st, &app, "Flagged on time", Some(color))
                    } else {
                        None
                    }
                };
                if let Some(pgn) = flagged_pgn {
                    if let Some(gid) =
                        import_and_analyze_pgn(&state, &app_weak, &refresh_data, &pgn, false)
                    {
                        lock_state(&state).last_play_game_id = Some(gid.clone());
                        app.set_game_review_game_id(slint::SharedString::from(gid));
                    }
                }
            },
        );
        PLAY_CLOCK_TIMER.with(|slot| {
            *slot.borrow_mut() = Some(timer);
        });
    }

    // Live course-scope filter on the Play page.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_play_filter_courses(move |query: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let today = tree::local_now_str();
            let (courses, progress_map) = {
                let st = lock_state(&state);
                let courses = st.db.get_courses().unwrap_or_default();
                let progress_map = st.db.all_courses_progress(&today).unwrap_or_default();
                (courses, progress_map)
            };
            let entries = build_play_course_entries(&courses, &progress_map, query.as_str());
            app.set_play_courses(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                entries,
            ))));
        });
    }

    // Select a character bot persona on the Play page.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_play_select_persona(move |id: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if let Some(p) = find_persona(id.as_str()) {
                apply_persona_to_ui(&app, p);
                let mut st = lock_state(&state);
                st.play_persona_id = Some(p.id.to_string());
                st.play_bot_style = p.style;
                st.play_endgame_specialty = p.endgame_specialty;
                st.play_trap_affinity = p.trap_affinity;
            }
        });
    }

    // Play-vs-bot: start a new game (never blocks UI thread on Stockfish).
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data = refresh_data.clone();
        app.on_play_new_game(move |color: slint::SharedString, raw_elo: i32| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let was_random = color.as_str().eq_ignore_ascii_case("Random");
            let actual_color: String = if was_random {
                let coin = runtime_seed(0x5A17_C01Au64) & 1;
                if coin == 0 {
                    "White".to_string()
                } else {
                    "Black".to_string()
                }
            } else if color.as_str().eq_ignore_ascii_case("Black") {
                "Black".to_string()
            } else {
                "White".to_string()
            };
            let is_character_tab = app.get_play_opponent_tab().as_str() == "characters";
            let selected_persona = if is_character_tab {
                find_persona(app.get_play_persona_id().as_str())
            } else {
                None
            };
            let elo = selected_persona
                .map(|p| p.elo as i32)
                .unwrap_or_else(|| raw_elo.clamp(600, 2600));
            let mode = if selected_persona.is_some() {
                BotMode::NaturalHuman
            } else {
                BotMode::from_str_lossy(app.get_play_mode().as_str())
            };
            let style = selected_persona
                .map(|p| p.style)
                .unwrap_or_else(|| BotStyle::from_str_lossy(app.get_play_style().as_str()));
            let endgame_specialty = selected_persona
                .map(|p| p.endgame_specialty)
                .unwrap_or(EndgameSpecialty::None);
            let trap_affinity = selected_persona.map(|p| p.trap_affinity).unwrap_or(0.0);
            let engine_kind = if selected_persona.is_some() {
                "stockfish".to_string()
            } else {
                app.get_play_engine_kind().to_string()
            };
            let tc = TimeControl::from_str_lossy(app.get_play_time_control().as_str());
            let selected_cid = app.get_play_course_id().to_string();
            let course_id = if selected_persona.is_none()
                && matches!(mode, BotMode::FocusedPrep | BotMode::SparWeaknesses)
                && !selected_cid.trim().is_empty()
            {
                Some(selected_cid)
            } else {
                None
            };
            let course_title = app.get_play_course_title().to_string();
            // "Play from here" games start from a repertoire position instead of the initial one.
            let start_fen = crate::line_extras_ctrl::begin_play_game();
            let start_chess = start_fen
                .as_deref()
                .and_then(forge_core::tablebase::chess_from_fen)
                .unwrap_or_default();

            let (old_engine, old_maia, clock_snapshot, motif_banner) = {
                let mut st = lock_state(&state);
                st.play_generation = st.play_generation.wrapping_add(1);
                st.play_chess = start_chess.clone();
                st.play_moves_uci.clear();
                st.play_eval_history = vec![Some(0)];
                st.play_side = actual_color.clone();
                st.play_bot_mode = mode;
                st.play_bot_style = style;
                st.play_persona_id = selected_persona.map(|p| p.id.to_string());
                st.play_endgame_specialty = endgame_specialty;
                st.play_trap_affinity = trap_affinity;
                st.play_engine_kind = engine_kind.clone();
                st.play_course_id = course_id.clone();
                st.play_course_title = course_title.clone();
                st.play_last_opp_capture_sq = None;
                st.play_pending_promo = None;
                st.play_deviations.clear();
                st.play_plies_in_book = 0;
                st.play_left_book_at = None;
                st.last_play_game_id = None;
                st.play_hint_level = 0;
                st.play_hint_uci = None;

                let mut clock = ChessClock::new(tc);
                if tc.is_timed() {
                    clock.start();
                }
                st.play_clock = clock.clone();
                st.play_clock_last_tick = tc.is_timed().then(std::time::Instant::now);

                let motif_banner = if mode == BotMode::SparWeaknesses {
                    let wp = build_weakness_spar_profile(&st.db, &st.db_path);
                    let banner = if wp.target_motifs.is_empty() {
                        "Sparring Weaknesses (targeting deviations & sharp positions)".to_string()
                    } else {
                        format!(
                            "Sparring Weaknesses: {}",
                            wp.target_motifs
                                .iter()
                                .take(3)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    st.play_weakness_profile = wp;
                    banner
                } else {
                    st.play_weakness_profile = WeaknessSparProfile::default();
                    String::new()
                };

                let prev_eng = st
                    .play_engine
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let prev_maia = st
                    .play_maia_engine
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                (prev_eng, prev_maia, clock, motif_banner)
            };
            if let Some(eng) = old_engine {
                thread::spawn(move || drop(eng));
            }
            if let Some((_, maia)) = old_maia {
                thread::spawn(move || drop(maia));
            }
            cancel_play_anim(&app);
            sync_clock_ui(&clock_snapshot, &app);
            app.set_play_promotion_open(false);
            app.set_play_thinking(false);
            app.set_play_selected_square(-1);
            app.set_play_legal_targets(empty_legal_targets());
            app.set_play_hint_level(0);
            app.set_play_hint_square(-1);
            app.set_play_hint_arrow(slint::SharedString::default());
            app.set_play_can_takeback(false);
            app.set_play_coach_note(slint::SharedString::default());
            app.set_play_elo(elo);
            app.set_play_eval_ratio(0.5);
            app.set_play_eval_label(slint::SharedString::from("0.0"));
            app.set_play_active_side(slint::SharedString::from(actual_color.as_str()));
            app.set_play_active(true);
            app.set_play_can_review(false);
            app.set_play_board_flipped(actual_color == "Black");
            app.set_play_summary(slint::SharedString::from(""));
            let initial_banner = if let Some(p) = selected_persona {
                format!("vs {} ({} Elo) — {}", p.name, p.elo, p.opening_tag)
            } else {
                match (mode, &course_id) {
                    (BotMode::SparWeaknesses, _) => motif_banner,
                    (BotMode::FocusedPrep, Some(_)) => format!("Focused Prep: {course_title}"),
                    (BotMode::FocusedPrep, None) => {
                        "Focused Prep: All Courses (Weighted)".to_string()
                    }
                    (BotMode::NaturalHuman, _) => {
                        format!("Human Elo {elo} ({})", style.as_str())
                    }
                }
            };
            app.set_play_book_state(slint::SharedString::from(initial_banner));
            app.set_play_last_move_from(-1);
            app.set_play_last_move_to(-1);
            let start_board =
                Fen::from_position(start_chess.clone(), EnPassantMode::Legal).to_string();
            app.set_play_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(&start_board),
            ))));
            sync_play_captured_pieces(&app, &start_board);
            if (start_chess.turn() == Color::White) != (actual_color == "White") {
                trigger_bot_turn(&state, &app_weak, &refresh_data);
            } else if was_random {
                app.set_play_status(slint::SharedString::from("Random chose White — your move."));
            } else {
                app.set_play_status(slint::SharedString::from("Your move."));
            }
        });
    }

    // 2-Tier Progressive Hint vs Bot:
    //   Hit 1x -> Highlight piece to move
    //   Hit 2x -> Piece-shaped move arrow (L-shaped knight, double-arrow castle, straight slider)
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_play_request_hint(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_play_active() || app.get_play_thinking() {
                return;
            }
            let (
                gen,
                next_level,
                cached_uci,
                moves_uci,
                sf_path,
                hint_busy,
                user_turn,
            ) = {
                let mut st = lock_state(&state);
                let user_turn =
                    (st.play_chess.turn() == Color::White) == (st.play_side == "White");
                if !user_turn {
                    return;
                }
                let next_level = (st.play_hint_level + 1).min(2);

                // First check cached UCI or instant repertoire book move.
                let instant_uci = st.play_hint_uci.clone().or_else(|| {
                    let key = tree::position_key(&st.play_chess);
                    let edges = match st.play_course_id.as_deref() {
                        Some(cid) => st
                            .db
                            .get_repertoire_moves_for_course(&key, &st.play_side, cid)
                            .unwrap_or_default(),
                        None => st
                            .db
                            .get_repertoire_moves_from(&key, &st.play_side)
                            .unwrap_or_default(),
                    };
                    edges.into_iter().find(|e| e.is_my_move).map(|e| e.uci)
                });

                if let Some(ref uci) = instant_uci {
                    st.play_hint_uci = Some(uci.clone());
                    st.play_hint_level = next_level;
                    app.set_play_hint_level(i32::from(next_level));
                    apply_play_hint_visual(&st, &app, uci, next_level);
                    return;
                }

                (
                    st.play_generation,
                    next_level,
                    None::<String>,
                    st.play_moves_uci.clone(),
                    st.stockfish_path.clone(),
                    st.play_hint_busy.clone(),
                    user_turn,
                )
            };

            let _ = (cached_uci, user_turn);
            if hint_busy.swap(true, Ordering::SeqCst) {
                return;
            }
            app.set_play_coach_note(slint::SharedString::from("Coach: Calculating hint…"));
            let state_bg = state.clone();
            let app_weak_bg = app_weak.clone();
            let ply_snapshot = moves_uci.len();
            thread::spawn(move || {
                let _guard = BusyGuard(hint_busy);
                let best_uci = engine_controller::StockfishEngine::new(&sf_path)
                    .ok()
                    .and_then(|mut eng| {
                        eng.analyze_moves_from(
                            crate::line_extras_ctrl::play_start_fen().as_deref(),
                            &moves_uci,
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
                    if st.play_generation != gen
                        || st.play_moves_uci.len() != ply_snapshot
                        || !app.get_play_active()
                    {
                        return;
                    }
                    if let Some(uci) = best_uci {
                        st.play_hint_uci = Some(uci.clone());
                        st.play_hint_level = next_level;
                        app.set_play_hint_level(i32::from(next_level));
                        apply_play_hint_visual(&st, &app, &uci, next_level);
                        let msg = if next_level == 1 {
                            "Coach: Piece highlighted on the board (click Hint again for move arrow)."
                        } else {
                            "Coach: Piece-shaped move arrow shown."
                        };
                        app.set_play_coach_note(slint::SharedString::from(msg));
                    } else {
                        app.set_play_coach_note(slint::SharedString::from(
                            "Coach: Could not compute hint right now.",
                        ));
                    }
                });
            });
        });
    }

    // Takeback & Retry: undo back to the user's previous move without aborting the game.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_play_takeback(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_play_active() || app.get_play_thinking() {
                return;
            }
            let mut st = lock_state(&state);
            if st.play_moves_uci.is_empty() {
                return;
            }
            let user_turn = (st.play_chess.turn() == Color::White) == (st.play_side == "White");
            // Pop 2 plies when it's currently the user's turn (undo bot reply + user move),
            // or 1 ply if user moved last. For Black on move 1, keep White's opening move.
            let start_is_white = crate::line_extras_ctrl::play_start_fen()
                .as_deref()
                .and_then(forge_core::tablebase::chess_from_fen)
                .is_none_or(|c| c.turn() == Color::White);
            let min_plies = if start_is_white != (st.play_side == "White") {
                1
            } else {
                0
            };
            let target_len = if user_turn {
                st.play_moves_uci.len().saturating_sub(2).max(min_plies)
            } else {
                st.play_moves_uci.len().saturating_sub(1).max(min_plies)
            };
            if target_len == st.play_moves_uci.len() {
                return;
            }
            st.play_moves_uci.truncate(target_len);
            st.play_eval_history.truncate(target_len + 1);
            st.play_generation = st.play_generation.wrapping_add(1);
            st.play_pending_promo = None;

            // Rebuild board position and last-move highlight from remaining history.
            let mut rebuilt = crate::line_extras_ctrl::play_start_fen()
                .as_deref()
                .and_then(forge_core::tablebase::chess_from_fen)
                .unwrap_or_default();
            let mut last_from = -1i32;
            let mut last_to = -1i32;
            let mut last_cap = None;
            for uci_str in &st.play_moves_uci {
                if let Ok(u) = uci_str.parse::<Uci>() {
                    if let Ok(mv) = u.to_move(&rebuilt) {
                        last_cap = last_move_capture_square(&rebuilt, uci_str);
                        if let Some((f, t)) = crate::board_ui::uci_to_indices(uci_str) {
                            last_from = f;
                            last_to = t;
                        }
                        rebuilt.play_unchecked(&mv);
                    }
                }
            }
            st.play_chess = rebuilt;
            st.play_last_opp_capture_sq = last_cap;
            if st.play_clock.tc.is_timed() {
                st.play_clock.active_is_white = st.play_chess.turn() == Color::White;
                st.play_clock_last_tick = Some(std::time::Instant::now());
            }
            let fen = Fen::from_position(st.play_chess.clone(), EnPassantMode::Legal).to_string();
            let can_tb = st.play_moves_uci.len() > min_plies;
            let cached_eval = st.play_eval_history.get(target_len).copied().flatten();
            let fallback_eval =
                cached_eval.or_else(|| st.play_eval_history.iter().rev().find_map(|ev| *ev));
            let bg_eval_args = if target_len > 0 && cached_eval.is_none() {
                Some((
                    st.play_generation,
                    st.play_moves_uci.clone(),
                    fen.clone(),
                    st.play_chess.turn() == Color::White,
                    st.stockfish_path.clone(),
                    st.play_engine.clone(),
                ))
            } else {
                None
            };
            reset_play_hints(&mut st, &app);
            drop(st);

            cancel_play_anim(&app);
            app.set_play_promotion_open(false);
            app.set_play_selected_square(-1);
            app.set_play_legal_targets(empty_legal_targets());
            app.set_play_last_move_from(last_from);
            app.set_play_last_move_to(last_to);
            app.set_play_can_takeback(can_tb);
            app.set_play_coach_note(slint::SharedString::from(
                "Takeback applied — try a different move!",
            ));
            app.set_play_status(slint::SharedString::from("Your move (retried)."));
            app.set_play_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(&fen),
            ))));
            sync_play_captured_pieces(&app, &fen);
            if target_len == 0 {
                app.set_play_eval_ratio(0.5);
                app.set_play_eval_label(slint::SharedString::from("0.0"));
            } else {
                app.set_play_eval_ratio(board_ui::eval_white_ratio_for_fen(
                    fallback_eval,
                    Some(&fen),
                ));
                app.set_play_eval_label(slint::SharedString::from(
                    board_ui::eval_bar_label_for_fen(fallback_eval, Some(&fen)),
                ));
            }
            if let Some((gen, moves_snap, fen_snap, side_white, sf_path, play_engine)) =
                bg_eval_args
            {
                spawn_play_eval_refresh(PlayEvalRefreshReq {
                    state: state.clone(),
                    app_weak: app_weak.clone(),
                    expected_gen: gen,
                    moves_uci: moves_snap,
                    fen: fen_snap,
                    side_is_white: side_white,
                    sf_path,
                    play_engine,
                });
            }
        });
    }

    // Play-vs-bot: two-click move + promotion picker; bot replies asynchronously off UI thread.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data = refresh_data.clone();
        app.on_play_click_square(move |idx: i32| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_play_active() || app.get_play_thinking() {
                return;
            }
            let mut st = lock_state(&state);
            if st.play_pending_promo.is_some() {
                return;
            }
            let user_turn = (st.play_chess.turn() == Color::White) == (st.play_side == "White");
            if !user_turn {
                return;
            }
            let sel = app.get_play_selected_square();
            if sel == -1 {
                if square_has_mover_piece(&st.play_chess, idx as usize) {
                    app.set_play_selected_square(idx);
                    app.set_play_legal_targets(legal_targets_model(&st.play_chess, idx));
                }
                return;
            }
            if sel == idx {
                app.set_play_selected_square(-1);
                app.set_play_legal_targets(empty_legal_targets());
                return;
            }
            if square_has_mover_piece(&st.play_chess, idx as usize) {
                app.set_play_selected_square(idx);
                app.set_play_legal_targets(legal_targets_model(&st.play_chess, idx));
                return;
            }
            app.set_play_selected_square(-1);
            app.set_play_legal_targets(empty_legal_targets());
            let from_sq = index_to_square(sel as usize);
            let to_sq = index_to_square(idx as usize);
            if needs_promotion_choice(&st.play_chess, &from_sq, &to_sq) {
                let is_white = st.play_chess.turn() == Color::White;
                st.play_pending_promo = Some((from_sq, to_sq));
                drop(st);
                app.set_promotion_is_white(is_white);
                app.set_play_promotion_open(true);
                return;
            }
            drop(st);
            let uci_try = format!("{from_sq}{to_sq}");
            handle_play_move(&state, &app_weak, &refresh_data, &uci_try);
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data = refresh_data.clone();
        app.on_play_choose_promotion(move |piece: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            app.set_play_promotion_open(false);
            let pending = lock_state(&state).play_pending_promo.take();
            let Some((from_sq, to_sq)) = pending else {
                return;
            };
            let promo = piece.as_str();
            if promo.is_empty() {
                return;
            }
            let uci_try = format!("{from_sq}{to_sq}{promo}");
            handle_play_move(&state, &app_weak, &refresh_data, &uci_try);
        });
    }

    // Play-vs-bot: resign.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data = refresh_data.clone();
        app.on_play_resign(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let pgn = {
                let mut st = lock_state(&state);
                st.play_generation = st.play_generation.wrapping_add(1);
                st.play_pending_promo = None;
                finish_play_game(&mut st, &app, "Resigned", None)
            };
            cancel_play_anim(&app);
            app.set_play_promotion_open(false);
            app.set_play_thinking(false);
            app.set_play_selected_square(-1);
            app.set_play_legal_targets(empty_legal_targets());
            if let Some(pgn) = pgn {
                if let Some(gid) =
                    import_and_analyze_pgn(&state, &app_weak, &refresh_data, &pgn, false)
                {
                    lock_state(&state).last_play_game_id = Some(gid.clone());
                    app.set_game_review_game_id(slint::SharedString::from(gid));
                }
            }
        });
    }

    // Open the already-imported finished bot game in Game Review (no duplicate import).
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_play_review_game(move || {
            let last_id = lock_state(&state).last_play_game_id.clone();
            if let (Some(game_id), Some(app)) = (last_id, app_weak.upgrade()) {
                app.set_active_screen(slint::SharedString::from("review"));
                app.invoke_select_game(slint::SharedString::from(game_id));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::fen::Fen;

    #[test]
    fn bot_game_outcome_reports_win_from_the_users_perspective() {
        // Fool's mate: 1. f3 e5 2. g4 Qh4# — White is checkmated.
        let chess: Chess = "rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 0 3"
            .parse::<Fen>()
            .unwrap()
            .into_position(CastlingMode::Standard)
            .unwrap();

        let (tag, header) = bot_game_outcome(&chess, "White", false);
        assert_eq!(tag, "0-1");
        assert_eq!(header, "Forge Bot won");

        let (tag, header) = bot_game_outcome(&chess, "Black", false);
        assert_eq!(tag, "0-1");
        assert_eq!(header, "You beat Forge Bot!");
    }

    #[test]
    fn bot_game_outcome_resignation_always_credits_the_other_side() {
        let chess = Chess::default();

        let (tag, header) = bot_game_outcome(&chess, "White", true);
        assert_eq!(tag, "0-1");
        assert_eq!(header, "Forge Bot won");

        let (tag, header) = bot_game_outcome(&chess, "Black", true);
        assert_eq!(tag, "1-0");
        assert_eq!(header, "Forge Bot won");
    }

    #[test]
    fn bot_game_outcome_unfinished_position_is_unresolved() {
        let chess = Chess::default();
        let (tag, header) = bot_game_outcome(&chess, "White", false);
        assert_eq!(tag, "*");
        assert_eq!(header, "Game over");
    }

    #[test]
    fn build_bot_game_pgn_embeds_the_real_result_tag() {
        let moves = vec!["e2e4".to_string(), "e7e5".to_string()];
        let pgn = build_bot_game_pgn(&moves, "White", "1-0").unwrap();
        assert!(pgn.contains("1. e4 e5 1-0"));
        assert!(!pgn.trim_end().ends_with('*'));
    }

    #[test]
    fn build_bot_game_pgn_returns_none_for_an_empty_game() {
        assert!(build_bot_game_pgn(&[], "White", "*").is_none());
    }
}
