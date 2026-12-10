use crate::review_analysis::{
    analyze_game_in_background, analyze_game_in_background_with_depth, coach_brief_summary,
    import_and_analyze_pgn,
};
use crate::state::*;
use crate::util::*;
use crate::*;
use forge_core::service::{side_to_move_label, uci_to_san, uci_to_san_and_post_fen};
use forge_core::tree;
use shakmaty::Position;
use slint::Model;
use std::rc::Rc;

fn resolve_user_side(app: &AppWindow, white: &str, black: &str) -> Option<String> {
    crate::dashboard_ctrl::resolve_game_user_side(
        white,
        black,
        app.get_lichess_username().as_str(),
        app.get_chesscom_username().as_str(),
    )
}

pub(crate) fn update_review_eval_bar(app: &AppWindow, idx: i32) {
    let (eval_opt, post_fen) = if idx < 0 {
        (None, None)
    } else {
        let eval_opt = app
            .get_selected_game_evals()
            .row_data(idx as usize)
            .and_then(eval_sentinel_to_opt);
        let fen = app
            .get_selected_game_fens()
            .row_data(idx as usize)
            .map(|s| s.to_string());
        (eval_opt, fen)
    };
    app.set_review_eval_ratio(board_ui::eval_white_ratio_for_fen(
        eval_opt,
        post_fen.as_deref(),
    ));
    app.set_review_eval_label(slint::SharedString::from(board_ui::eval_bar_label_for_fen(
        eval_opt,
        post_fen.as_deref(),
    )));
}

pub(crate) fn update_review_arrows(app: &AppWindow) {
    let idx = app.get_selected_move_index();
    if app.get_retry_mistake_active() || idx < 0 {
        app.set_review_best_arrow(slint::SharedString::default());
        app.set_review_played_arrow(slint::SharedString::default());
        app.set_review_arrow_caption(slint::SharedString::default());
        return;
    }
    let idx_u = idx as usize;
    let flipped = app.get_review_board_flipped();
    let best_uci = app
        .get_selected_game_best_ucis()
        .row_data(idx_u)
        .unwrap_or_default();
    let played_uci = app
        .get_selected_game_played_ucis()
        .row_data(idx_u)
        .unwrap_or_default();
    let class = app
        .get_selected_game_classes()
        .row_data(idx_u)
        .unwrap_or_default();

    let before_fen = app
        .get_selected_game_before_fens()
        .row_data(idx_u)
        .unwrap_or_default();
    let before_chess = before_fen.parse::<shakmaty::fen::Fen>().ok().and_then(|f| {
        f.into_position::<shakmaty::Chess>(shakmaty::CastlingMode::Standard)
            .ok()
    });

    // One green arrow, only when the engine preferred a different move. The board shows
    // the position after the move, and the last-move highlight already shows what was
    // played, so no arrow is drawn for the played move.
    let better_exists = !best_uci.is_empty()
        && best_uci.as_str() != played_uci.as_str()
        && !matches!(class.as_str(), "Book" | "Best" | "Brilliant" | "Great");
    let best_cmd = if better_exists {
        match &before_chess {
            Some(pos) => board_ui::piece_shaped_arrow_svg(pos, &best_uci, flipped),
            None => board_ui::uci_to_indices(&best_uci)
                .map(|(f, t)| board_ui::smart_arrow_svg(f, t, flipped))
                .unwrap_or_default(),
        }
    } else {
        String::new()
    };
    let caption = if better_exists {
        let best_san = app
            .get_selected_game_best_moves()
            .row_data(idx_u)
            .unwrap_or_default();
        let played_san = app
            .get_selected_game_moves()
            .row_data(idx_u)
            .unwrap_or_default();
        arrow_caption(best_san.as_str(), played_san.as_str(), class.as_str())
    } else {
        String::new()
    };
    let played_cmd = String::new();
    app.set_review_arrow_caption(slint::SharedString::from(caption));
    app.set_review_best_arrow(slint::SharedString::from(best_cmd));
    app.set_review_played_arrow(slint::SharedString::from(played_cmd));
}

fn jump_to_key_move(app: &AppWindow, forward: bool) {
    let classes: Vec<String> = app
        .get_selected_game_classes()
        .iter()
        .map(|c| c.to_string())
        .collect();
    if classes.is_empty() {
        return;
    }
    match key_move_target(&classes, app.get_selected_move_index(), forward, true) {
        Some(idx) => app.invoke_select_game_move(idx as i32),
        None => app.set_review_status(slint::SharedString::from(
            "No key moves (Brilliant, Great, Miss, Mistake or Blunder) in this game.",
        )),
    }
}

/// Text under the board for the better-move arrow.
pub(crate) fn arrow_caption(best_san: &str, played_san: &str, class: &str) -> String {
    let (best, played, class) = (best_san.trim(), played_san.trim(), class.trim());
    if best.is_empty() {
        return String::new();
    }
    let mut text = if played.is_empty() {
        format!("Green arrow: {best} was better")
    } else {
        format!("Green arrow: {best} was better than {played}")
    };
    if !class.is_empty() {
        text.push_str(&format!(" ({class})"));
    }
    text
}

/// Classes that count as key moves for navigation and play.
pub(crate) fn is_key_move(class: &str) -> bool {
    matches!(
        class,
        "Brilliant" | "Great" | "Miss" | "Mistake" | "Blunder"
    )
}

/// Index of the next (or previous) key move from `current` (-1 = start position).
/// With `wrap`, the search continues from the other end of the game.
pub(crate) fn key_move_target(
    classes: &[String],
    current: i32,
    forward: bool,
    wrap: bool,
) -> Option<usize> {
    let n = classes.len();
    let key = |i: &usize| is_key_move(classes[*i].as_str());
    if forward {
        let start = (current + 1).max(0) as usize;
        (start..n)
            .find(key)
            .or_else(|| wrap.then(|| (0..start.min(n)).find(key)).flatten())
    } else {
        let end = (current.max(0) as usize).min(n);
        (0..end)
            .rev()
            .find(key)
            .or_else(|| wrap.then(|| (end..n).rev().find(key)).flatten())
    }
}

/// One play step: the move to show next and whether play should continue after it.
/// Play stops on a key move or at the last move. `None` when already at the end.
pub(crate) fn autoplay_step(classes: &[String], current: i32) -> Option<(usize, bool)> {
    let next = (current + 1).max(0) as usize;
    if next >= classes.len() {
        return None;
    }
    let keep_going = !is_key_move(classes[next].as_str()) && next + 1 < classes.len();
    Some((next, keep_going))
}

/// Settings key/value marking that stored game accuracies use the current formula.
pub(crate) const ACCURACY_FORMULA_KEY: &str = "accuracy_formula";
// Bumped when the formula or the phase rule changes, so startup recomputes once.
pub(crate) const ACCURACY_FORMULA: &str = "lichess-v2-phase-material-v1";

/// Recompute every analysed game's stored accuracy (user's side, per phase) from its
/// stored positions with the current formula. Returns how many games were updated.
pub(crate) fn recompute_stored_accuracies(
    db: &mut SqliteStore,
    lichess_u: &str,
    chesscom_u: &str,
) -> usize {
    let games = db.get_games().unwrap_or_default();
    let mut updated = 0;
    for g in games {
        let rows = db.game_eval_rows(&g.id).unwrap_or_default();
        let moves = forge_core::accuracy::eval_moves_from_stored(rows.iter().map(
            |(ply, fen, eval, loss)| (*ply, side_to_move_label(fen) == "White", *eval, *loss),
        ));
        if moves.is_empty() {
            continue;
        }
        let side = crate::dashboard_ctrl::resolve_game_user_side(
            &g.white, &g.black, lichess_u, chesscom_u,
        );
        let phases: Vec<(u32, &str)> = rows
            .iter()
            .map(|(ply, fen, _, _)| (*ply, fen.as_str()))
            .collect();
        let acc = forge_core::accuracy::side_game_accuracy(
            &moves,
            &phases,
            side.as_deref() != Some("Black"),
        );
        if db
            .update_game_accuracy(&g.id, acc.overall, acc.opening, acc.middlegame, acc.endgame)
            .is_ok()
        {
            updated += 1;
        }
    }
    updated
}

/// "~1550", "~1550?" (few contested moves) or why there is no estimate.
fn performance_text(
    est: Option<forge_core::accuracy::PerformanceEstimate>,
    unanalysed: bool,
) -> String {
    match est {
        Some(e) if e.low_confidence() => format!("~{}?", e.elo),
        Some(e) => format!("~{}", e.elo),
        None if unanalysed => "—".to_string(),
        // Fewer than five moves were played while the game was still open.
        None => "n/a (decided early)".to_string(),
    }
}

/// The user's typical rating: median of their Elo tags in the 30 newest synced
/// Lichess / Chess.com games.
fn typical_user_rating(app: &AppWindow, games: &[db_manager::GameRecord]) -> Option<i32> {
    let mut synced: Vec<&db_manager::GameRecord> = games
        .iter()
        .filter(|g| matches!(g.source.as_str(), "lichess" | "chesscom"))
        .collect();
    synced.sort_by(|a, b| b.played_at.cmp(&a.played_at));
    let ratings = synced
        .into_iter()
        .take(30)
        .filter_map(|g| {
            let side = resolve_user_side(app, &g.white, &g.black)?;
            let tag = if side == "White" {
                "WhiteElo"
            } else {
                "BlackElo"
            };
            pgn_elo(&pgn_processor::parse_pgn(&g.pgn).headers, tag)
        })
        .collect();
    forge_core::accuracy::median_rating(ratings)
}

fn pgn_elo(headers: &std::collections::HashMap<String, String>, tag: &str) -> Option<i32> {
    headers
        .get(tag)
        .and_then(|v| v.trim().parse::<i32>().ok())
        .filter(|r| (100..=3500).contains(r))
}

/// Known ratings for (White, Black) used to steady the per-game estimate: the game's
/// own Elo tags (a bot's set rating, a synced opponent's rating), else the user's
/// typical rating for the user's side.
fn rating_priors(
    app: &AppWindow,
    game: &db_manager::GameRecord,
    user_rating: Option<i32>,
) -> (Option<i32>, Option<i32>) {
    let headers = pgn_processor::parse_pgn(&game.pgn).headers;
    let user_side = resolve_user_side(app, &game.white, &game.black);
    let side = |tag: &str, name: &str| {
        pgn_elo(&headers, tag).or(if user_side.as_deref() == Some(name) {
            user_rating
        } else {
            None
        })
    };
    (side("WhiteElo", "White"), side("BlackElo", "Black"))
}

/// Rewrites second-person coaching phrases ("You played...", "Your move...", "your advantage")
/// into third-person opponent phrasing when the inspected move was played by the opponent.
pub(crate) fn adapt_coach_note_perspective(
    note: &str,
    is_opponent_move: bool,
    opponent_label: &str,
) -> String {
    if !is_opponent_move || note.trim().is_empty() {
        return note.to_string();
    }
    let actor = opponent_label.trim();
    let actor = if actor.is_empty() {
        "Your opponent"
    } else {
        actor
    };
    let mut out = note.to_string();
    let replacements = [
        ("You played ", format!("{actor} played ")),
        ("You missed ", format!("{actor} missed ")),
        ("You blundered ", format!("{actor} blundered ")),
        ("Your move ", format!("{actor}'s move ")),
        ("your opening repertoire", "opening theory".to_string()),
        ("your advantage", "their advantage".to_string()),
        ("your king", "their king".to_string()),
        ("your queen", "their queen".to_string()),
        ("your rook", "their rook".to_string()),
        ("your bishop", "their bishop".to_string()),
        ("your knight", "their knight".to_string()),
        ("your pawn", "their pawn".to_string()),
        ("your piece", "their piece".to_string()),
        (" your ", " their ".to_string()),
        (" you ", " they ".to_string()),
    ];
    for (from, to) in replacements {
        out = out.replace(from, &to);
    }
    if out.starts_with("You ") {
        out = format!("{actor} {}", &out[4..]);
    }
    if !out.contains(actor) {
        out = format!("{actor} — {out}");
    }
    out
}

/// Returns `(is_opponent_move, actor_label)` for ply `idx` in the currently selected game.
fn move_actor_for_ply(app: &AppWindow, idx: usize) -> (bool, String) {
    let white_name = app.get_review_white_name().to_string();
    let black_name = app.get_review_black_name().to_string();
    let start_fen = app.get_selected_game_start_fen().to_string();
    let start_is_white = forge_core::service::side_to_move_label(&start_fen) == "White";
    let mover_is_white = if idx.is_multiple_of(2) {
        start_is_white
    } else {
        !start_is_white
    };
    let user_side = crate::dashboard_ctrl::resolve_game_user_side(
        &white_name,
        &black_name,
        app.get_lichess_username().as_str(),
        app.get_chesscom_username().as_str(),
    );
    let (mover_name, fallback_side) = if mover_is_white {
        (white_name.trim(), "White")
    } else {
        (black_name.trim(), "Black")
    };
    let clean_name = if mover_name.is_empty() || mover_name.eq_ignore_ascii_case("You") {
        fallback_side.to_string()
    } else {
        mover_name.to_string()
    };
    let is_opponent = match user_side.as_deref() {
        Some("White") => !mover_is_white,
        Some("Black") => mover_is_white,
        _ => true,
    };
    let label = if is_opponent && clean_name == fallback_side {
        format!("Opponent ({fallback_side})")
    } else {
        clean_name
    };
    (is_opponent, label)
}

pub(crate) fn accuracy_summary_text(accuracy: Option<f32>) -> String {
    match accuracy {
        Some(value) => format!("Accuracy {value:.0}%"),
        None => "Accuracy pending".to_string(),
    }
}

#[cfg(test)]
pub(crate) fn game_review_summary(accuracy: Option<f32>, classes: &[&str]) -> String {
    let count = |label: &str| classes.iter().filter(|&&class| class == label).count();
    format!(
        "{} | Book {} | Blunder {} | Mistake {} | Miss {} | Good {} | Excellent {} | Best {} | Great {} | Brilliant {}",
        accuracy_summary_text(accuracy),
        count("Book"),
        count("Blunder"),
        count("Mistake"),
        count("Miss"),
        count("Good"),
        count("Excellent"),
        count("Best"),
        count("Great"),
        count("Brilliant"),
    )
}

/// Non-zero move-classification counts, in a fixed display order, for the
/// Game Review Brief's stat grid. Mirrors the 9 engine_controller::MoveClass
/// variants exactly (there is no "Perfect" class).
pub(crate) fn review_stat_entries(classes: &[&str]) -> Vec<ReviewStatEntry> {
    const ORDER: [&str; 9] = [
        "Best",
        "Book",
        "Blunder",
        "Brilliant",
        "Excellent",
        "Good",
        "Great",
        "Miss",
        "Mistake",
    ];
    ORDER
        .iter()
        .filter_map(|&label| {
            let count = classes.iter().filter(|&&class| class == label).count();
            if count == 0 {
                None
            } else {
                Some(ReviewStatEntry {
                    label: slint::SharedString::from(label),
                    count: count as i32,
                })
            }
        })
        .collect()
}

/// "Running Deep Game Review (depth 24, up to 10 s a move)..."
fn deep_review_status(depth: u32) -> String {
    match forge_core::service::review_time_cap_ms(depth) {
        Some(ms) => format!(
            "Running Deep Game Review (depth {depth}, up to {} s a move)...",
            ms / 1000
        ),
        None => format!("Running Deep Game Review (depth {depth})..."),
    }
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let app_weak = app.as_weak();
    let refresh_data = ctx.refresh_data.clone();

    // On-demand Quick Analysis (depth 8) and Deep Analysis (depth 16) for the selected game.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_analyze_selected_game(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let game_id = app.get_selected_game_id().to_string();
            if game_id.is_empty() {
                return;
            }
            let (white, black) = {
                let st = lock_state(&state);
                st.db
                    .conn
                    .query_row(
                        "SELECT white, black FROM games WHERE id = ?1",
                        [game_id.as_str()],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                    )
                    .unwrap_or_default()
            };
            app.set_review_status(slint::SharedString::from(
                "Running Quick Analysis (depth 8)...",
            ));
            analyze_game_in_background(
                &state,
                &app_weak,
                &refresh_data_cp,
                &game_id,
                &white,
                &black,
            );
        });
    }
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_deep_analyze_selected_game(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let game_id = app.get_selected_game_id().to_string();
            if game_id.is_empty() {
                return;
            }
            let (white, black) = {
                let st = lock_state(&state);
                st.db
                    .conn
                    .query_row(
                        "SELECT white, black FROM games WHERE id = ?1",
                        [game_id.as_str()],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                    )
                    .unwrap_or_default()
            };
            let depth = app.get_deep_review_depth().clamp(14, 26) as u32;
            app.set_review_status(slint::SharedString::from(deep_review_status(depth)));
            analyze_game_in_background_with_depth(
                &state,
                &app_weak,
                &refresh_data_cp,
                &game_id,
                &white,
                &black,
                depth,
            );
        });
    }

    // Wiring game selection for Game Review timeline
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_select_game(move |game_id: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            crate::review_session::begin_load();
            let motif_lists;
            let (game, positions, (white_prior, black_prior), provenance) = {
                let mut st = lock_state(&state);
                st.review_retry_pending_promo = None;
                st.review_retry_best_uci.clear();
                st.review_retry_played_uci.clear();
                st.review_retry_solved = false;
                let game = st.db.get_game_by_id(&game_id).ok().flatten();
                let positions = st.db.get_positions_for_game(&game_id).unwrap_or_default();
                motif_lists = st.db.position_motifs_for_game(&game_id).unwrap_or_default();
                let provenance = st.db.latest_analysis_run(&game_id).ok().flatten();
                let priors = game
                    .as_ref()
                    .map(|g| {
                        let all = st.db.get_games().unwrap_or_default();
                        rating_priors(&app, g, typical_user_rating(&app, &all))
                    })
                    .unwrap_or((None, None));
                (game, positions, priors, provenance)
            };
            let mut moves = Vec::new();
            let mut move_labels = Vec::new();
            let mut losses = Vec::new();
            let mut classes = Vec::new();
            let mut fens = Vec::new();
            let mut before_fens = Vec::new();
            let mut best_moves = Vec::new();
            let mut motifs = Vec::new();
            let mut notes = Vec::new();
            let mut evals_raw = Vec::new();
            let mut evals_opt = Vec::new();
            let mut played_ucis = Vec::new();
            let mut best_ucis = Vec::new();

            for pos in &positions {
                let (san, post_fen) = uci_to_san_and_post_fen(&pos.fen, &pos.played_move)
                    .unwrap_or_else(|| (pos.played_move.clone(), pos.fen.clone()));
                let best_san = pos
                    .best_move
                    .as_deref()
                    .and_then(|bm| uci_to_san(&pos.fen, bm).or_else(|| Some(bm.to_string())))
                    .unwrap_or_default();
                move_labels.push(slint::SharedString::from(move_label_from_fen(
                    &pos.fen, pos.ply, &san,
                )));
                moves.push(slint::SharedString::from(san));
                losses.push(slint::SharedString::from(
                    pos.centipawn_loss
                        .map(|l| l.to_string())
                        .unwrap_or_default(),
                ));
                classes.push(slint::SharedString::from(
                    pos.mistake_class.clone().unwrap_or_default(),
                ));
                // Store post-move FEN so selecting move `i` displays the position AFTER move `i`.
                fens.push(slint::SharedString::from(post_fen));
                before_fens.push(slint::SharedString::from(pos.fen.clone()));
                best_moves.push(slint::SharedString::from(best_san));
                motifs.push(slint::SharedString::from(motif_label(
                    pos.tactical_theme.as_deref(),
                    motif_lists.get(&pos.ply).map(String::as_str),
                )));
                notes.push(slint::SharedString::from(
                    pos.tactical_note.clone().unwrap_or_default(),
                ));
                evals_opt.push(pos.eval_cp);
                evals_raw.push(pos.eval_cp.unwrap_or(EVAL_UNKNOWN_SENTINEL));
                played_ucis.push(slint::SharedString::from(pos.played_move.clone()));
                best_ucis.push(slint::SharedString::from(
                    pos.best_move.clone().unwrap_or_default(),
                ));
            }

            let eval_moves =
                forge_core::accuracy::eval_moves_from_stored(positions.iter().map(|pos| {
                    (
                        pos.ply,
                        side_to_move_label(&pos.fen) == "White",
                        pos.eval_cp,
                        pos.centipawn_loss,
                    )
                }));
            let mut move_pairs: Vec<MovePairEntry> = Vec::new();

            for (i, pos) in positions.iter().enumerate() {
                let is_white_move = side_to_move_label(&pos.fen) == "White";

                let move_num = pos
                    .fen
                    .split_whitespace()
                    .nth(5)
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or((pos.ply.div_ceil(2)) as i32);

                if is_white_move {
                    move_pairs.push(MovePairEntry {
                        move_num,
                        white_ply: i as i32,
                        white_san: moves[i].clone(),
                        white_class: classes[i].clone(),
                        black_ply: -1,
                        black_san: slint::SharedString::default(),
                        black_class: slint::SharedString::default(),
                    });
                } else if let Some(last) = move_pairs.last_mut().filter(|row| row.black_ply < 0) {
                    last.black_ply = i as i32;
                    last.black_san = moves[i].clone();
                    last.black_class = classes[i].clone();
                } else {
                    move_pairs.push(MovePairEntry {
                        move_num,
                        white_ply: -1,
                        white_san: slint::SharedString::from("…"),
                        white_class: slint::SharedString::default(),
                        black_ply: i as i32,
                        black_san: moves[i].clone(),
                        black_class: classes[i].clone(),
                    });
                }
            }

            let phases: Vec<(u32, &str)> = positions
                .iter()
                .map(|pos| (pos.ply, pos.fen.as_str()))
                .collect();
            let w_acc =
                forge_core::accuracy::side_game_accuracy(&eval_moves, &phases, true).overall;
            let b_acc =
                forge_core::accuracy::side_game_accuracy(&eval_moves, &phases, false).overall;
            let w_elo = forge_core::accuracy::estimate_performance(&eval_moves, true, white_prior);
            let b_elo = forge_core::accuracy::estimate_performance(&eval_moves, false, black_prior);
            let white_name = game
                .as_ref()
                .map(|g| g.white.clone())
                .unwrap_or_else(|| "White".to_string());
            let black_name = game
                .as_ref()
                .map(|g| g.black.clone())
                .unwrap_or_else(|| "Black".to_string());
            app.set_review_white_name(slint::SharedString::from(white_name));
            app.set_review_white_accuracy(slint::SharedString::from(
                w_acc
                    .map(|a| format!("{a:.1}%"))
                    .unwrap_or_else(|| "—".to_string()),
            ));
            app.set_review_white_elo(slint::SharedString::from(performance_text(
                w_elo,
                eval_moves.is_empty(),
            )));
            app.set_review_black_name(slint::SharedString::from(black_name));
            app.set_review_black_accuracy(slint::SharedString::from(
                b_acc
                    .map(|a| format!("{a:.1}%"))
                    .unwrap_or_else(|| "—".to_string()),
            ));
            app.set_review_black_elo(slint::SharedString::from(performance_text(
                b_elo,
                eval_moves.is_empty(),
            )));
            app.set_selected_game_move_pairs(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                move_pairs,
            ))));
            app.set_review_followup_active(false);
            app.set_review_followup_available(false);
            app.set_review_followup_title(slint::SharedString::default());
            app.set_review_followup_line(slint::SharedString::default());
            app.set_review_followup_step_label(slint::SharedString::default());
            {
                let mut st = lock_state(&state);
                crate::review_retry::clear_review_hints(&mut st, &app);
                st.review_followup_fens.clear();
                st.review_followup_ucis.clear();
                st.review_followup_evals.clear();
                st.review_followup_cursor = 0;
            }

            let eval_heights: Vec<f32> = evals_opt
                .iter()
                .zip(fens.iter())
                .map(|(&ev, post_fen)| {
                    board_ui::eval_white_ratio_for_fen(ev, Some(post_fen.as_str()))
                })
                .collect();
            let eval_area = board_ui::eval_graph_area_svg_from_ratios(&eval_heights);
            let eval_line = board_ui::eval_graph_line_svg_from_ratios(&eval_heights);

            let user_side = game
                .as_ref()
                .and_then(|g| resolve_user_side(&app, &g.white, &g.black));

            let total_plies = positions.len();
            let mut graph_markers = Vec::new();
            for i in 0..total_plies {
                let mover_side = side_to_move_label(&positions[i].fen);
                if let Some(ref my_side) = user_side {
                    if mover_side != my_side.as_str() {
                        continue;
                    }
                }
                let cls = classes[i].as_str();
                if matches!(cls, "Brilliant" | "Great" | "Miss" | "Mistake" | "Blunder") {
                    let x_ratio = if total_plies <= 1 {
                        0.5
                    } else {
                        i as f32 / (total_plies - 1) as f32
                    };
                    let y_ratio = (1.0 - eval_heights[i]).clamp(0.14, 0.86);
                    let eval_text =
                        board_ui::eval_signed_label_for_fen(evals_opt[i], Some(fens[i].as_str()));
                    graph_markers.push(EvalGraphMarker {
                        ply_index: i as i32,
                        x_ratio,
                        y_ratio,
                        rating: classes[i].clone(),
                        move_label: move_labels[i].clone(),
                        eval_text: slint::SharedString::from(eval_text),
                    });
                }
            }
            let title = game
                .as_ref()
                .map(|g| match user_side.as_deref() {
                    Some("White") => g.black.clone(),
                    Some("Black") => g.white.clone(),
                    _ => format!("{} vs {}", g.white, g.black),
                })
                .unwrap_or_else(|| "Timeline".to_string());
            let auto_flip = user_side.as_deref() == Some("Black");
            let start_fen = positions
                .first()
                .map(|p| p.fen.as_str())
                .unwrap_or("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1");

            if app.get_selected_game_id().as_str() != game_id.as_str() {
                app.set_review_analysis_done_banner(slint::SharedString::default());
            }
            cancel_review_anim(&app);

            app.set_selected_game_id(game_id.clone());
            app.set_selected_game_title(slint::SharedString::from(title));
            let provenance_text = provenance.map_or_else(String::new, |run| {
                let engine = run.engine_id.unwrap_or(run.engine_name);
                let date = run.started_at.get(..10).unwrap_or(&run.started_at);
                format!("{engine} · depth {} · {date}", run.depth)
            });
            app.set_selected_game_provenance(slint::SharedString::from(provenance_text));
            app.set_selected_game_start_fen(slint::SharedString::from(start_fen));
            app.set_selected_game_moves(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                moves,
            ))));
            app.set_selected_game_move_labels(slint::ModelRc::from(Rc::new(
                slint::VecModel::from(move_labels),
            )));
            app.set_selected_game_losses(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                losses,
            ))));
            app.set_selected_game_classes(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                classes,
            ))));
            app.set_selected_game_fens(slint::ModelRc::from(Rc::new(slint::VecModel::from(fens))));
            app.set_selected_game_before_fens(slint::ModelRc::from(Rc::new(
                slint::VecModel::from(before_fens),
            )));
            app.set_selected_game_best_moves(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                best_moves,
            ))));
            app.set_selected_game_motifs(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                motifs,
            ))));
            app.set_selected_game_notes(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                notes,
            ))));
            app.set_selected_game_evals(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                evals_raw,
            ))));
            app.set_selected_game_eval_heights(slint::ModelRc::from(Rc::new(
                slint::VecModel::from(eval_heights),
            )));
            app.set_selected_game_eval_area(slint::SharedString::from(eval_area));
            app.set_selected_game_eval_line(slint::SharedString::from(eval_line));
            app.set_selected_game_graph_markers(slint::ModelRc::from(Rc::new(
                slint::VecModel::from(graph_markers),
            )));
            app.set_selected_game_played_ucis(slint::ModelRc::from(Rc::new(
                slint::VecModel::from(played_ucis),
            )));
            app.set_selected_game_best_ucis(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                best_ucis,
            ))));
            app.set_selected_move_index(-1);
            app.set_selected_move_class(slint::SharedString::from(""));
            app.set_selected_move_eval(slint::SharedString::from("Starting position"));
            app.set_selected_move_best(slint::SharedString::from("—"));
            app.set_selected_move_motif(slint::SharedString::from(""));
            app.set_selected_move_note(slint::SharedString::from(""));
            app.set_review_board_flipped(auto_flip);
            app.set_review_eval_ratio(0.5);
            app.set_review_eval_label(slint::SharedString::from("0.0"));
            app.set_review_last_move_from(-1);
            app.set_review_last_move_to(-1);
            app.set_review_selected_square(-1);
            app.set_review_legal_targets(empty_legal_targets());
            app.set_review_best_arrow(slint::SharedString::default());
            app.set_review_played_arrow(slint::SharedString::default());
            app.set_review_promotion_open(false);
            app.set_retry_mistake_active(false);
            app.set_retry_mistake_status(slint::SharedString::default());
            app.set_retry_mistake_ply_index(-1);

            // Reset review board (without touching drill board) to starting pos
            app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(start_fen),
            ))));
            sync_review_captured_pieces(&app, start_fen);
            crate::live_ctrl::review_cursor_changed(start_fen.to_string());
            crate::review_session::game_opened(&app, &state);
        });
    }

    // Wiring on-demand Game Review Brief from the Reviewed Games list
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_show_game_review_brief_for(move |game_id: slint::SharedString| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let (game, positions, accuracy) = {
                let st = lock_state(&state);
                let Some(game) = st.db.get_game_by_id(&game_id).ok().flatten() else {
                    return;
                };
                let positions = st.db.get_positions_for_game(&game_id).unwrap_or_default();
                let accuracy = st
                    .db
                    .conn
                    .query_row(
                        "SELECT accuracy_overall FROM games WHERE id = ?1",
                        [game_id.as_str()],
                        |row| row.get::<_, Option<f64>>(0),
                    )
                    .ok()
                    .flatten()
                    .map(|value| value as f32);
                (game, positions, accuracy)
            };

            let is_bot_game = game.white.eq_ignore_ascii_case("Forge Bot")
                || game.black.eq_ignore_ascii_case("Forge Bot");
            let user_side = tree::user_side_for_game(&game.white, &game.black);
            let class_names: Vec<&str> = positions
                .iter()
                .filter(|pos| match &user_side {
                    Some(side) => side_to_move_label(&pos.fen) == side,
                    None => true,
                })
                .filter_map(|pos| pos.mistake_class.as_deref())
                .collect();
            let won = match (&user_side, game.result.as_deref()) {
                (Some(side), Some("1-0")) => side == "White",
                (Some(side), Some("0-1")) => side == "Black",
                _ => false,
            };
            let lost = match (&user_side, game.result.as_deref()) {
                (Some(side), Some("1-0")) => side == "Black",
                (Some(side), Some("0-1")) => side == "White",
                _ => false,
            };
            let drawn = matches!(game.result.as_deref(), Some("1/2-1/2"));
            let header = if drawn {
                "Draw".to_string()
            } else if is_bot_game {
                if won {
                    "You beat Forge Bot!".to_string()
                } else if lost {
                    "Forge Bot won".to_string()
                } else {
                    "Game Over".to_string()
                }
            } else if user_side.is_none() {
                match game.result.as_deref() {
                    Some("1-0") => "White won (1-0)".to_string(),
                    Some("0-1") => "Black won (0-1)".to_string(),
                    _ => "Game Summary".to_string(),
                }
            } else if won {
                "You won".to_string()
            } else if lost {
                "You lost".to_string()
            } else {
                "Game Summary".to_string()
            };

            app.set_game_review_game_id(game_id.clone());
            app.set_game_review_result_text(slint::SharedString::from(header));
            if class_names.is_empty() {
                // Unanalyzed game: pop up Quick Analysis Brief and immediately run depth-8 quick pass!
                app.set_game_review_stats(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                    Vec::<ReviewStatEntry>::new(),
                ))));
                app.set_game_review_accuracy_text(slint::SharedString::default());
                app.set_game_review_coach_summary(slint::SharedString::default());
                app.set_review_status(slint::SharedString::from(
                    "Running Quick Analysis (depth 8)...",
                ));
                app.set_show_game_review_brief(true);
                analyze_game_in_background(
                    &state,
                    &app_weak,
                    &refresh_data_cp,
                    &game_id,
                    &game.white,
                    &game.black,
                );
            } else {
                let coach_summary = coach_brief_summary(accuracy, &positions, user_side.as_deref());
                app.set_game_review_stats(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                    review_stat_entries(&class_names),
                ))));
                app.set_game_review_accuracy_text(slint::SharedString::from(
                    accuracy_summary_text(accuracy),
                ));
                app.set_game_review_coach_summary(slint::SharedString::from(coach_summary));
                app.set_show_game_review_brief(true);
            }
        });
    }

    // Wiring move selection inside a game timeline
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_select_game_move(move |idx: i32| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            {
                let mut st = lock_state(&state);
                st.review_retry_pending_promo = None;
                st.review_retry_solved = false;
            }
            app.set_retry_mistake_active(false);
            app.set_retry_mistake_status(slint::SharedString::default());
            app.set_review_selected_square(-1);
            app.set_review_legal_targets(empty_legal_targets());
            app.set_review_promotion_open(false);
            app.set_review_followup_active(false);
            app.set_review_followup_title(slint::SharedString::default());
            app.set_review_followup_line(slint::SharedString::default());
            app.set_review_followup_step_label(slint::SharedString::default());
            {
                let mut st = lock_state(&state);
                crate::review_retry::clear_review_hints(&mut st, &app);
            }
            app.set_selected_move_index(idx);
            crate::live_ctrl::review_cursor_changed(crate::live_ctrl::game_fen_at(&app, idx));

            if idx < 0 {
                let start_fen = app.get_selected_game_start_fen().to_string();
                app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                    fen_to_pieces(&start_fen),
                ))));
                sync_review_captured_pieces(&app, &start_fen);
                app.set_review_followup_available(false);
                app.set_selected_move_class(slint::SharedString::from(""));
                app.set_selected_move_eval(slint::SharedString::from("Starting position"));
                app.set_selected_move_best(slint::SharedString::from("—"));
                app.set_selected_move_motif(slint::SharedString::from(""));
                app.set_selected_move_note(slint::SharedString::from(""));
                app.set_review_last_move_from(-1);
                app.set_review_last_move_to(-1);
                update_review_eval_bar(&app, -1);
                update_review_arrows(&app);
                return;
            }

            let fens = app.get_selected_game_fens();
            if let Some(fen) = fens.row_data(idx as usize) {
                app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                    fen_to_pieces(&fen),
                ))));
                sync_review_captured_pieces(&app, &fen);

                let class = app
                    .get_selected_game_classes()
                    .row_data(idx as usize)
                    .unwrap_or_default();
                let loss = app
                    .get_selected_game_losses()
                    .row_data(idx as usize)
                    .unwrap_or_default();
                let best = app
                    .get_selected_game_best_moves()
                    .row_data(idx as usize)
                    .unwrap_or_default();
                let motif = app
                    .get_selected_game_motifs()
                    .row_data(idx as usize)
                    .unwrap_or_default();
                let note = app
                    .get_selected_game_notes()
                    .row_data(idx as usize)
                    .unwrap_or_default();
                let played_uci = app
                    .get_selected_game_played_ucis()
                    .row_data(idx as usize)
                    .unwrap_or_default();

                if let Some((from_idx, to_idx)) = board_ui::uci_to_indices(&played_uci) {
                    app.set_review_last_move_from(from_idx);
                    app.set_review_last_move_to(to_idx);
                } else {
                    app.set_review_last_move_from(-1);
                    app.set_review_last_move_to(-1);
                }

                let eval_opt = app
                    .get_selected_game_evals()
                    .row_data(idx as usize)
                    .and_then(eval_sentinel_to_opt);
                let eval_kind = board_ui::classify_eval(eval_opt, Some(fen.as_str()));
                let eval_summary = board_ui::eval_analysis_text(eval_opt, Some(fen.as_str()));

                app.set_selected_move_class(class.clone());
                app.set_review_followup_available(
                    !best.is_empty()
                        || matches!(
                            class.as_str(),
                            "Brilliant" | "Great" | "Miss" | "Mistake" | "Blunder"
                        ),
                );
                if matches!(
                    eval_kind,
                    board_ui::PositionEval::CheckmateWhite
                        | board_ui::PositionEval::CheckmateBlack
                        | board_ui::PositionEval::Stalemate
                ) {
                    app.set_selected_move_eval(slint::SharedString::from(eval_summary));
                } else if !class.is_empty() {
                    let has_loss =
                        class.as_str() != "Book" && !loss.is_empty() && loss.as_str() != "0";
                    let eval_text = match (eval_summary.is_empty(), has_loss) {
                        (false, true) => format!("{eval_summary} · {loss} centipawn loss"),
                        (false, false) => eval_summary,
                        (true, true) => format!("{class} ({loss} centipawn loss)"),
                        (true, false) => class.to_string(),
                    };
                    app.set_selected_move_eval(slint::SharedString::from(eval_text));
                } else if !eval_summary.is_empty() {
                    app.set_selected_move_eval(slint::SharedString::from(eval_summary));
                } else {
                    app.set_selected_move_eval(slint::SharedString::from("Not analyzed yet"));
                }
                app.set_selected_move_best(slint::SharedString::from(if !best.is_empty() {
                    best.to_string()
                } else if !class.is_empty() {
                    "—".to_string()
                } else {
                    "Run Analyze Game to compute".to_string()
                }));
                app.set_selected_move_motif(motif);
                let (is_opp_move, actor_label) = move_actor_for_ply(&app, idx as usize);
                let adapted_note =
                    adapt_coach_note_perspective(note.as_str(), is_opp_move, &actor_label);
                let final_note = match eval_kind {
                    board_ui::PositionEval::CheckmateWhite
                        if !adapted_note.to_ascii_lowercase().contains("checkmate") =>
                    {
                        slint::SharedString::from("Checkmate! White wins the game.")
                    }
                    board_ui::PositionEval::CheckmateBlack
                        if !adapted_note.to_ascii_lowercase().contains("checkmate") =>
                    {
                        slint::SharedString::from("Checkmate! Black wins the game.")
                    }
                    board_ui::PositionEval::Stalemate
                        if !adapted_note.to_ascii_lowercase().contains("stalemate") =>
                    {
                        slint::SharedString::from("Stalemate — the game ends in a draw.")
                    }
                    _ => slint::SharedString::from(adapted_note),
                };
                app.set_selected_move_note(final_note);
                update_review_eval_bar(&app, idx);
                update_review_arrows(&app);
            }
            crate::review_session::move_viewed(&app, &state, idx);
        });
    }

    // Flip Game Review board & immediately recompute arrow overlays for new orientation
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_toggle_flip(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let new_flipped = !app.get_review_board_flipped();
            app.set_review_board_flipped(new_flipped);
            update_review_arrows(&app);
            // If a coaching hint arrow is currently visible, re-project it for the new board orientation.
            let hint_lvl = app.get_review_hint_level();
            if hint_lvl >= 3 {
                let (pos_opt, best_uci) = {
                    let st = lock_state(&state);
                    if app.get_retry_mistake_active() {
                        (
                            Some(st.review_retry_chess.clone()),
                            st.review_retry_best_uci.clone(),
                        )
                    } else {
                        let idx = app.get_selected_move_index();
                        if idx >= 0 {
                            let i = idx as usize;
                            let fen = app
                                .get_selected_game_before_fens()
                                .row_data(i)
                                .unwrap_or_default();
                            let best = app
                                .get_selected_game_best_ucis()
                                .row_data(i)
                                .unwrap_or_default()
                                .to_string();
                            let pos =
                                fen.as_str()
                                    .parse::<shakmaty::fen::Fen>()
                                    .ok()
                                    .and_then(|f| {
                                        f.into_position::<shakmaty::Chess>(
                                            shakmaty::CastlingMode::Standard,
                                        )
                                        .ok()
                                    });
                            (pos, best)
                        } else {
                            (None, String::new())
                        }
                    }
                };
                if let Some(pos) = pos_opt {
                    if !best_uci.is_empty() {
                        app.set_review_hint_arrow(slint::SharedString::from(
                            board_ui::piece_shaped_arrow_svg(&pos, &best_uci, new_flipped),
                        ));
                    }
                }
            }
        });
    }

    // Fast-forward to next major / key move (Brilliant, Great, Miss, Mistake, Blunder),
    // wrapping cleanly to the first key move if already past the last one.
    {
        let app_weak = app_weak.clone();
        app.on_review_next_key_move(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            jump_to_key_move(&app, true);
        });
    }
    {
        let app_weak = app_weak.clone();
        app.on_review_prev_key_move(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            jump_to_key_move(&app, false);
        });
    }
    {
        let app_weak = app_weak.clone();
        app.on_review_autoplay_step(move || {
            let Some(app) = app_weak.upgrade() else {
                return false;
            };
            let classes: Vec<String> = app
                .get_selected_game_classes()
                .iter()
                .map(|c| c.to_string())
                .collect();
            match autoplay_step(&classes, app.get_selected_move_index()) {
                Some((idx, keep_going)) => {
                    app.invoke_select_game_move(idx as i32);
                    keep_going
                }
                None => false,
            }
        });
    }

    // 3-Tier Progressive Coaching Hint on Game Review (both during Retry mode & normal review):
    //   1/3 -> Coach verbal tactical idea
    //   2/3 -> Highlight origin piece square
    //   3/3 -> Piece-shaped SVG arrow (L-shape for Knights, double-arrow for Castling)
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_request_hint(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            if !app.get_hints_enabled() {
                return;
            }
            let (pos_opt, best_uci, next_level) = {
                let mut st = lock_state(&state);
                let (pos_opt, best_uci) = if app.get_retry_mistake_active() {
                    (
                        Some(st.review_retry_chess.clone()),
                        st.review_retry_best_uci.clone(),
                    )
                } else {
                    let idx = app.get_selected_move_index();
                    if idx < 0 {
                        (None, String::new())
                    } else {
                        let i = idx as usize;
                        let fen = app
                            .get_selected_game_before_fens()
                            .row_data(i)
                            .unwrap_or_default();
                        let best = app
                            .get_selected_game_best_ucis()
                            .row_data(i)
                            .unwrap_or_default()
                            .to_string();
                        let pos = fen
                            .as_str()
                            .parse::<shakmaty::fen::Fen>()
                            .ok()
                            .and_then(|f| {
                                f.into_position::<shakmaty::Chess>(shakmaty::CastlingMode::Standard)
                                    .ok()
                            });
                        (pos, best)
                    }
                };
                if pos_opt.is_none() || best_uci.is_empty() {
                    app.set_review_hint_text(slint::SharedString::from(
                        "Coach: Run Quick or Deep Analysis first to enable move hints.",
                    ));
                    return;
                }
                let next = (st.review_hint_level + 1).min(3);
                st.review_hint_level = next;
                (pos_opt, best_uci, next)
            };

            let Some(pos) = pos_opt else {
                return;
            };
            let flipped = app.get_review_board_flipped();
            app.set_review_hint_level(next_level as i32);

            let piece_hint = best_uci
                .parse::<shakmaty::uci::Uci>()
                .ok()
                .and_then(|u| u.to_move(&pos).ok())
                .map(|m| {
                    let role = match m.role() {
                        shakmaty::Role::King => "King",
                        shakmaty::Role::Queen => "Queen",
                        shakmaty::Role::Rook => "Rook",
                        shakmaty::Role::Bishop => "Bishop",
                        shakmaty::Role::Knight => "Knight",
                        shakmaty::Role::Pawn => "Pawn",
                    };
                    (role, m.is_capture())
                });

            let coach_idea = forge_core::coach::coach_move(&pos, &best_uci, None)
                .map(|g| g.explanation)
                .unwrap_or_else(|| "Look for the most forcing tactical continuation.".to_string());

            if next_level >= 2 {
                if let Some((from_idx, _)) = board_ui::uci_to_indices(&best_uci) {
                    app.set_review_hint_square(from_idx);
                }
            }
            if next_level >= 3 {
                let arrow = board_ui::piece_shaped_arrow_svg(&pos, &best_uci, flipped);
                app.set_review_hint_arrow(slint::SharedString::from(arrow));
                let best_san = uci_to_san(
                    &shakmaty::fen::Fen::from_position(pos.clone(), shakmaty::EnPassantMode::Legal)
                        .to_string(),
                    &best_uci,
                )
                .unwrap_or_else(|| best_uci.clone());
                app.set_review_hint_text(slint::SharedString::from(format!(
                    "Coach (3/3): Play {best_san}. {coach_idea}"
                )));
            } else if next_level == 2 {
                let role_msg = piece_hint
                    .map(|(r, cap)| {
                        if cap {
                            format!(
                                "Move the highlighted {r} — look for a strong capture or threat."
                            )
                        } else {
                            format!("Move the highlighted {r} to seize the initiative.")
                        }
                    })
                    .unwrap_or_else(|| "Move the highlighted piece.".to_string());
                app.set_review_hint_text(slint::SharedString::from(format!(
                    "Coach (2/3): {role_msg} (Click Hint again for the move arrow.)"
                )));
            } else {
                let side_lbl = if pos.turn() == shakmaty::Color::White {
                    "White"
                } else {
                    "Black"
                };
                let cur_idx = app.get_selected_move_index();
                let is_opp = cur_idx >= 0 && move_actor_for_ply(&app, cur_idx as usize).0;
                let role_clue = piece_hint
                    .map(|(r, _)| {
                        if is_opp {
                            format!("Focus on {side_lbl}'s {r}: ")
                        } else {
                            format!("Focus on your {r}: ")
                        }
                    })
                    .unwrap_or_default();
                app.set_review_hint_text(slint::SharedString::from(format!(
                    "Coach (1/3): {role_clue}{coach_idea}"
                )));
            }
        });
    }

    // "Show Follow-Up" interactive tactical continuation explorer for key moves
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_show_followup(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let idx = app.get_selected_move_index();
            if idx < 0 {
                return;
            }
            let i = idx as usize;
            let before_fen = app
                .get_selected_game_before_fens()
                .row_data(i)
                .unwrap_or_default()
                .to_string();
            let post_fen = app
                .get_selected_game_fens()
                .row_data(i)
                .unwrap_or_default()
                .to_string();
            let class = app
                .get_selected_game_classes()
                .row_data(i)
                .unwrap_or_default()
                .to_string();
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

            let (sf_path, busy) = {
                let st = lock_state(&state);
                (st.stockfish_path.clone(), st.review_followup_busy.clone())
            };
            if busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let guard = BusyGuard(busy);
            app.set_review_followup_active(true);
            app.set_review_followup_title(slint::SharedString::from("Calculating follow-up…"));
            app.set_review_followup_line(slint::SharedString::default());
            app.set_review_followup_step_label(slint::SharedString::from("…"));

            let is_mistake = matches!(class.as_str(), "Miss" | "Mistake" | "Blunder");
            let show_best_branch = is_mistake && !best_uci.is_empty() && best_uci != played_uci;

            let state_bg = state.clone();
            let app_weak_bg = app_weak.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                let start_fen = if show_best_branch {
                    before_fen.clone()
                } else {
                    post_fen.clone()
                };
                let Ok(parsed_start) = start_fen.parse::<shakmaty::fen::Fen>() else {
                    return;
                };
                let Ok(mut sim_pos) =
                    parsed_start.into_position::<shakmaty::Chess>(shakmaty::CastlingMode::Standard)
                else {
                    return;
                };

                let mut seq_ucis: Vec<String> = Vec::new();
                let mut seq_sans: Vec<String> = Vec::new();
                let mut seq_fens: Vec<String> = Vec::new();
                let mut seq_evals: Vec<Option<i32>> = Vec::new();

                // If showing the missed best move, apply `best_uci` as step 1 first, then ask Stockfish for the PV!
                let mut query_fen = start_fen.clone();
                if show_best_branch {
                    if let Ok(uci) = best_uci.parse::<shakmaty::uci::Uci>() {
                        if let Ok(mv) = uci.to_move(&sim_pos) {
                            let san =
                                shakmaty::san::SanPlus::from_move(sim_pos.clone(), &mv).to_string();
                            sim_pos.play_unchecked(&mv);
                            query_fen = shakmaty::fen::Fen::from_position(
                                sim_pos.clone(),
                                shakmaty::EnPassantMode::Legal,
                            )
                            .to_string();
                            seq_ucis.push(best_uci.clone());
                            seq_sans.push(san);
                            seq_fens.push(query_fen.clone());
                            seq_evals.push(None);
                        }
                    }
                }

                if !sim_pos.is_game_over() {
                    if let Ok(mut sf) = engine_controller::StockfishEngine::new(&sf_path) {
                        if let Ok(res) = sf.analyze_fen(
                            &query_fen,
                            engine_controller::AnalysisConfig {
                                depth: 14,
                                multipv: 1,
                            },
                        ) {
                            if let Some(top) = res.variations.first() {
                                let stm_cp = top.score.to_cp_side_to_move();
                                let pv_eval_white =
                                    Some(if sim_pos.turn() == shakmaty::Color::White {
                                        stm_cp
                                    } else {
                                        stm_cp.saturating_neg()
                                    });
                                if let Some(first_slot) = seq_evals.first_mut() {
                                    *first_slot = pv_eval_white;
                                }
                                for uci_s in top.pv.iter().take(6) {
                                    if seq_ucis.len() >= 6 {
                                        break;
                                    }
                                    let Ok(u) = uci_s.parse::<shakmaty::uci::Uci>() else {
                                        break;
                                    };
                                    let Ok(mv) = u.to_move(&sim_pos) else {
                                        break;
                                    };
                                    let san =
                                        shakmaty::san::SanPlus::from_move(sim_pos.clone(), &mv)
                                            .to_string();
                                    sim_pos.play_unchecked(&mv);
                                    let next_fen = shakmaty::fen::Fen::from_position(
                                        sim_pos.clone(),
                                        shakmaty::EnPassantMode::Legal,
                                    )
                                    .to_string();
                                    seq_ucis.push(uci_s.clone());
                                    seq_sans.push(san);
                                    seq_fens.push(next_fen);
                                    seq_evals.push(pv_eval_white);
                                }
                            }
                        }
                    }
                }

                let title = if show_best_branch {
                    let best_san = seq_sans
                        .first()
                        .cloned()
                        .unwrap_or_else(|| best_uci.clone());
                    format!("Why {best_san} was stronger than {played_san}:")
                } else if is_mistake {
                    format!("How opponent punishes {played_san}:")
                } else {
                    format!("Winning follow-up after {played_san}:")
                };
                let line_str = if seq_sans.is_empty() {
                    "No further forcing continuation (terminal position).".to_string()
                } else {
                    seq_sans.join(" → ")
                };

                let _ = slint::invoke_from_event_loop(move || {
                    let Some(app) = app_weak_bg.upgrade() else {
                        return;
                    };
                    if seq_fens.is_empty() {
                        app.set_review_followup_title(slint::SharedString::from(title));
                        app.set_review_followup_line(slint::SharedString::from(line_str));
                        app.set_review_followup_step_label(slint::SharedString::from("0 / 0"));
                        return;
                    }
                    let total = seq_fens.len();
                    let first_fen = seq_fens[0].clone();
                    let first_uci = seq_ucis[0].clone();
                    let first_eval = seq_evals[0];
                    let anim_spec = start_fen
                        .parse::<shakmaty::fen::Fen>()
                        .ok()
                        .and_then(|f| {
                            f.into_position::<shakmaty::Chess>(shakmaty::CastlingMode::Standard)
                                .ok()
                        })
                        .and_then(|p| extract_move_anim(&p, &first_uci));
                    {
                        let mut st = lock_state(&state_bg);
                        st.review_followup_fens = seq_fens;
                        st.review_followup_ucis = seq_ucis;
                        st.review_followup_evals = seq_evals;
                        st.review_followup_cursor = 0;
                    }
                    app.set_review_followup_title(slint::SharedString::from(title));
                    app.set_review_followup_line(slint::SharedString::from(line_str));
                    app.set_review_followup_step_label(slint::SharedString::from(format!(
                        "1 / {total}"
                    )));
                    app.set_review_board_pieces(slint::ModelRc::from(Rc::new(
                        slint::VecModel::from(fen_to_pieces(&first_fen)),
                    )));
                    sync_review_captured_pieces(&app, &first_fen);
                    if let Some((f_idx, t_idx)) = board_ui::uci_to_indices(&first_uci) {
                        app.set_review_last_move_from(f_idx);
                        app.set_review_last_move_to(t_idx);
                    }
                    app.set_review_eval_ratio(board_ui::eval_white_ratio_for_fen(
                        first_eval,
                        Some(&first_fen),
                    ));
                    app.set_review_eval_label(slint::SharedString::from(
                        board_ui::eval_bar_label_for_fen(first_eval, Some(&first_fen)),
                    ));
                    if let Some(spec) = anim_spec {
                        start_review_anim(&app, spec);
                    }
                });
            });
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_followup_prev(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let (fen, uci, ev, step_label) = {
                let mut st = lock_state(&state);
                let total = st.review_followup_fens.len();
                if total == 0 || st.review_followup_cursor == 0 {
                    return;
                }
                st.review_followup_cursor -= 1;
                let c = st.review_followup_cursor;
                (
                    st.review_followup_fens[c].clone(),
                    st.review_followup_ucis[c].clone(),
                    st.review_followup_evals.get(c).copied().flatten(),
                    format!("{} / {total}", c + 1),
                )
            };
            cancel_review_anim(&app);
            app.set_review_followup_step_label(slint::SharedString::from(step_label));
            app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(&fen),
            ))));
            sync_review_captured_pieces(&app, &fen);
            if let Some((f_idx, t_idx)) = board_ui::uci_to_indices(&uci) {
                app.set_review_last_move_from(f_idx);
                app.set_review_last_move_to(t_idx);
            }
            app.set_review_eval_ratio(board_ui::eval_white_ratio_for_fen(ev, Some(&fen)));
            app.set_review_eval_label(slint::SharedString::from(board_ui::eval_bar_label_for_fen(
                ev,
                Some(&fen),
            )));
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_followup_next(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let (prev_fen, fen, uci, ev, step_label) = {
                let mut st = lock_state(&state);
                let total = st.review_followup_fens.len();
                if total == 0 || st.review_followup_cursor + 1 >= total {
                    return;
                }
                let prev = st.review_followup_fens[st.review_followup_cursor].clone();
                st.review_followup_cursor += 1;
                let c = st.review_followup_cursor;
                (
                    prev,
                    st.review_followup_fens[c].clone(),
                    st.review_followup_ucis[c].clone(),
                    st.review_followup_evals.get(c).copied().flatten(),
                    format!("{} / {total}", c + 1),
                )
            };
            let anim_spec = prev_fen
                .parse::<shakmaty::fen::Fen>()
                .ok()
                .and_then(|f| {
                    f.into_position::<shakmaty::Chess>(shakmaty::CastlingMode::Standard)
                        .ok()
                })
                .and_then(|p| extract_move_anim(&p, &uci));
            app.set_review_followup_step_label(slint::SharedString::from(step_label));
            app.set_review_board_pieces(slint::ModelRc::from(Rc::new(slint::VecModel::from(
                fen_to_pieces(&fen),
            ))));
            sync_review_captured_pieces(&app, &fen);
            if let Some((f_idx, t_idx)) = board_ui::uci_to_indices(&uci) {
                app.set_review_last_move_from(f_idx);
                app.set_review_last_move_to(t_idx);
            }
            app.set_review_eval_ratio(board_ui::eval_white_ratio_for_fen(ev, Some(&fen)));
            app.set_review_eval_label(slint::SharedString::from(board_ui::eval_bar_label_for_fen(
                ev,
                Some(&fen),
            )));
            if let Some(spec) = anim_spec {
                start_review_anim(&app, spec);
            }
        });
    }

    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_review_followup_exit(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            {
                let mut st = lock_state(&state);
                st.review_followup_fens.clear();
                st.review_followup_ucis.clear();
                st.review_followup_evals.clear();
                st.review_followup_cursor = 0;
            }
            let idx = app.get_selected_move_index();
            app.set_review_followup_active(false);
            app.invoke_select_game_move(idx);
        });
    }

    // Wiring PGN Ingestion & Background analysis
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_import_pgn(move |pgn_text: slint::SharedString| {
            import_and_analyze_pgn(&state, &app_weak, &refresh_data_cp, &pgn_text, true);
        });
    }

    {
        let app_weak = app_weak.clone();
        app.on_game_review_close(move || {
            if let Some(app) = app_weak.upgrade() {
                app.set_show_game_review_brief(false);
            }
        });
    }

    {
        let app_weak = app_weak.clone();
        app.on_game_review_open(move || {
            if let Some(app) = app_weak.upgrade() {
                let game_id = app.get_game_review_game_id();
                app.set_active_screen(slint::SharedString::from("review"));
                app.invoke_select_game(game_id);
                app.set_show_game_review_brief(false);
            }
        });
    }

    // "Deep Game Review (D16)" CTA from the Quick Analysis Brief popup
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        let refresh_data_cp = refresh_data.clone();
        app.on_game_review_deep(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let game_id = app.get_game_review_game_id().to_string();
            app.set_show_game_review_brief(false);
            if game_id.is_empty() {
                return;
            }
            app.set_active_screen(slint::SharedString::from("review"));
            app.invoke_select_game(slint::SharedString::from(game_id.clone()));
            let (white, black) = {
                let st = lock_state(&state);
                st.db
                    .conn
                    .query_row(
                        "SELECT white, black FROM games WHERE id = ?1",
                        [game_id.as_str()],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                    )
                    .unwrap_or_default()
            };
            let depth = app.get_deep_review_depth().clamp(14, 26) as u32;
            app.set_review_status(slint::SharedString::from(deep_review_status(depth)));
            analyze_game_in_background_with_depth(
                &state,
                &app_weak,
                &refresh_data_cp,
                &game_id,
                &white,
                &black,
                depth,
            );
        });
    }
}

/// Theme text for a reviewed move: the primary motif, then any others found,
/// e.g. "Fork · also: hanging piece". Empty when no real motif was found.
fn motif_label(theme: Option<&str>, all_motifs: Option<&str>) -> String {
    let pretty = |m: &str| m.trim().replace('_', " ");
    let primary = theme.filter(|t| *t != "unclear").map(pretty);
    let Some(primary) = primary.filter(|p| !p.is_empty()) else {
        return String::new();
    };
    let also: Vec<String> = all_motifs
        .unwrap_or("")
        .split(',')
        .map(pretty)
        .filter(|m| !m.is_empty() && *m != primary && m != "unclear")
        .collect();
    let mut head = primary.chars();
    let head = head
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + head.as_str())
        .unwrap_or_default();
    if also.is_empty() {
        head
    } else {
        format!("{head} · also: {}", also.join(", "))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn motif_label_shows_secondary_motifs_after_primary() {
        assert_eq!(
            super::motif_label(Some("fork"), Some("fork,hanging_piece")),
            "Fork · also: hanging piece"
        );
        assert_eq!(super::motif_label(Some("fork"), None), "Fork");
        assert_eq!(super::motif_label(Some("unclear"), None), "");
        assert_eq!(super::motif_label(None, Some("fork")), "");
    }

    use super::*;

    #[test]
    fn game_review_summary_lists_accuracy_elo_and_move_counts() {
        let summary = game_review_summary(
            Some(87.4),
            &[
                "Book",
                "Blunder",
                "Mistake",
                "Miss",
                "Good",
                "Excellent",
                "Best",
                "Great",
                "Brilliant",
            ],
        );

        assert!(summary.contains("Accuracy 87%"));
        // One accuracy number says little about strength; no Elo in the summary.
        assert!(!summary.contains("Elo"));
        assert!(summary.contains("Book 1"));
        assert!(summary.contains("Blunder 1"));
        assert!(summary.contains("Mistake 1"));
        assert!(summary.contains("Miss 1"));
        assert!(summary.contains("Good 1"));
        assert!(summary.contains("Excellent 1"));
        assert!(summary.contains("Best 1"));
        assert!(summary.contains("Great 1"));
        assert!(summary.contains("Brilliant 1"));
    }

    #[test]
    fn review_stat_entries_lists_only_nonzero_categories_in_display_order() {
        let entries = review_stat_entries(&["Book", "Book", "Blunder", "Best"]);
        let as_pairs: Vec<(String, i32)> = entries
            .into_iter()
            .map(|e| (e.label.to_string(), e.count))
            .collect();
        assert_eq!(
            as_pairs,
            vec![
                ("Best".to_string(), 1),
                ("Book".to_string(), 2),
                ("Blunder".to_string(), 1),
            ]
        );
    }

    #[test]
    fn review_stat_entries_empty_for_no_classified_moves() {
        assert!(review_stat_entries(&[]).is_empty());
    }

    #[test]
    fn key_move_navigation_and_play_steps() {
        let c = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let classes = c(&["Book", "Best", "Mistake", "Good", "Blunder", "Best"]);
        // forward from the start, from a key move, and wrapping past the last one
        assert_eq!(key_move_target(&classes, -1, true, true), Some(2));
        assert_eq!(key_move_target(&classes, 2, true, true), Some(4));
        assert_eq!(key_move_target(&classes, 4, true, true), Some(2));
        assert_eq!(key_move_target(&classes, 4, true, false), None);
        // backward
        assert_eq!(key_move_target(&classes, 4, false, true), Some(2));
        assert_eq!(key_move_target(&classes, 2, false, false), None);
        assert_eq!(key_move_target(&classes, 2, false, true), Some(4));
        assert_eq!(key_move_target(&c(&["Best", "Good"]), -1, true, true), None);
        // play: steps one move, stops on a key move or at the end
        assert_eq!(autoplay_step(&classes, -1), Some((0, true)));
        assert_eq!(autoplay_step(&classes, 1), Some((2, false)));
        assert_eq!(autoplay_step(&classes, 2), Some((3, true)));
        assert_eq!(autoplay_step(&classes, 4), Some((5, false)));
        assert_eq!(autoplay_step(&classes, 5), None);
    }

    #[test]
    fn arrow_caption_names_both_moves() {
        assert_eq!(
            arrow_caption("Nf3", "Nxe5", "Mistake"),
            "Green arrow: Nf3 was better than Nxe5 (Mistake)"
        );
        assert_eq!(arrow_caption("Nf3", "", ""), "Green arrow: Nf3 was better");
        assert_eq!(arrow_caption("", "Nxe5", "Blunder"), "");
    }

    #[test]
    fn accuracy_summary_text_matches_existing_format() {
        assert_eq!(accuracy_summary_text(Some(87.4)), "Accuracy 87%");
        assert_eq!(accuracy_summary_text(None), "Accuracy pending");
    }

    #[test]
    fn adapt_coach_note_perspective_rewrites_opponent_moves_only() {
        let raw = "Blunder (-4.2): Your move placed the queen on h5 en prise. You played Qh5. Stronger was Nf3.";
        // User's own move stays unchanged
        assert_eq!(
            adapt_coach_note_perspective(raw, false, "Baron von Vienna"),
            raw
        );
        // Opponent's move refers to opponent, never "You" / "Your"
        let adapted = adapt_coach_note_perspective(raw, true, "Baron von Vienna");
        assert!(adapted.contains("Baron von Vienna's move placed the queen"));
        assert!(adapted.contains("Baron von Vienna played Qh5."));
        assert!(!adapted.contains("You played"));
        assert!(!adapted.contains("Your move"));

        let book = "Book move — part of your opening repertoire. Develops a knight.";
        let opp_book = adapt_coach_note_perspective(book, true, "Opponent (Black)");
        assert!(opp_book.contains("opening theory"));
        assert!(opp_book.starts_with("Opponent (Black)"));
        assert!(!opp_book.contains("your opening repertoire"));
    }
}
