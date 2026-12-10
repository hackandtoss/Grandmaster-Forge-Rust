//! Glue for three features: personal repertoire move notes, "Play from here" (bot game started
//! from a repertoire position) and the Lichess tablebase check in the Endgame Trainer.
//! Pure logic lives in `forge_core::{line_notes, tablebase}`.

use crate::state::*;
use crate::util::*;
use crate::*;
use db_manager::{RepertoireMoveRecord, SqliteStore};
use forge_core::line_notes::{move_number_label, prepend_note, sanitize_note};
use forge_core::tablebase::{
    best_legal_uci, chess_from_fen, is_tablebase_eligible, judge_move, parse_tablebase_json,
    wdl_to_cp, TbPosition,
};
use forge_core::tree;
use shakmaty::fen::Fen;
use shakmaty::{Chess, EnPassantMode, Position};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NO_PLY: usize = usize::MAX;

/// Ply of the line currently shown in the note panel.
static NOTE_SHOWN: AtomicUsize = AtomicUsize::new(NO_PLY);
/// FEN the next bot game should start from (set by "Play from here", consumed by new game).
static PLAY_PENDING: Mutex<Option<String>> = Mutex::new(None);
/// FEN the running bot game started from (None = standard start).
static PLAY_START: Mutex<Option<String>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start FEN of the current bot game, if it did not start from the initial position.
pub(crate) fn play_start_fen() -> Option<String> {
    lock(&PLAY_START).clone()
}

/// Called when a bot game begins: consumes the pending "Play from here" position.
pub(crate) fn begin_play_game() -> Option<String> {
    let pending = lock(&PLAY_PENDING).take();
    *lock(&PLAY_START) = pending.clone();
    pending
}

fn fen_of(chess: &Chess) -> String {
    Fen::from_position(chess.clone(), EnPassantMode::Legal).to_string()
}

// ---------------------------------------------------------------- Personal move notes

/// The user's note for `edge` (keyed by parent position, side and move).
pub(crate) fn edge_note(db: &SqliteStore, edge: &RepertoireMoveRecord) -> Option<String> {
    let (side, _) = db.get_node_side_and_fen(edge.parent_id).ok().flatten()?;
    db.get_move_note(&edge.parent_fen, &side, &edge.uci)
        .ok()
        .flatten()
        .filter(|n| !n.trim().is_empty())
}

/// Puts "Your note: ..." for `edge` at the top of the drill coach text, if the edge has one.
pub(crate) fn show_note_in_coach(st: &AppState, app: &AppWindow, edge: &RepertoireMoveRecord) {
    if let Some(note) = edge_note(&st.db, edge) {
        let current = app.get_drill_coach_guidance().to_string();
        app.set_drill_coach_guidance(slint::SharedString::from(prepend_note(&current, &note)));
    }
}

/// Highest ply the panel may show: while a drill is running, only moves already played.
fn visible_limit(st: &AppState, app: &AppWindow) -> usize {
    let len = st.drill_line_moves.len();
    if app.get_drill_active() {
        st.drill_line_cursor.min(len)
    } else {
        len
    }
}

fn show_note(st: &AppState, app: &AppWindow, ply: usize) {
    let bridge = app.global::<LineExtrasBridge>();
    let limit = visible_limit(st, app);
    let Some(edge) = st.drill_line_moves.get(ply).filter(|_| ply < limit) else {
        NOTE_SHOWN.store(NO_PLY, Ordering::Relaxed);
        bridge.set_note_available(false);
        return;
    };
    NOTE_SHOWN.store(ply, Ordering::Relaxed);
    bridge.set_note_available(true);
    bridge.set_note_move_label(slint::SharedString::from(move_number_label(
        &edge.parent_fen,
        &edge.san,
    )));
    bridge.set_note_text(slint::SharedString::from(
        edge_note(&st.db, edge).unwrap_or_default(),
    ));
    bridge.set_note_status(slint::SharedString::default());
    bridge.set_note_has_prev(ply > 0);
    bridge.set_note_has_next(ply + 1 < limit);
}

/// Follows the drill: shows the note of the move that was just played (or the first move of a
/// line that is only being browsed). Called from the drill's progress sync.
pub(crate) fn refresh_note(st: &AppState, app: &AppWindow) {
    let len = st.drill_line_moves.len();
    if len == 0 {
        NOTE_SHOWN.store(NO_PLY, Ordering::Relaxed);
        app.global::<LineExtrasBridge>().set_note_available(false);
        return;
    }
    let ply = st.drill_line_cursor.saturating_sub(1).min(len - 1);
    show_note(st, app, ply);
}

// ---------------------------------------------------------------- Play from here

/// Position and user side for "Play from here", from the loaded repertoire line.
fn play_from_here_target(st: &AppState, app: &AppWindow) -> Result<(String, String), String> {
    let Some(start_edge) = st
        .drill_start_edge
        .as_ref()
        .filter(|_| !st.drill_line_moves.is_empty())
    else {
        return Err("Pick a line first, then press Play from here.".to_string());
    };
    let side = st
        .db
        .get_node_side_and_fen(start_edge.parent_id)
        .ok()
        .flatten()
        .map(|(s, _)| s)
        .unwrap_or_else(|| "White".to_string());
    let running = app.get_drill_active()
        || app.get_drill_line_complete()
        || !app.get_drill_complete_kind().is_empty();
    let chess = if !running {
        chess_from_fen(&start_edge.parent_fen)
            .ok_or_else(|| "The line's start position could not be read.".to_string())?
    } else if let Some(restore) = st.drill_wrong_restore.as_ref() {
        restore.chess.clone()
    } else {
        st.drill_chess.clone()
    };
    if chess.is_game_over() {
        return Err("This position is already decided - nothing left to play out.".to_string());
    }
    Ok((fen_of(&chess), side))
}

fn play_from_here(state: &Arc<Mutex<AppState>>, app: &AppWindow) {
    if app.get_play_active() {
        app.set_course_action_status(slint::SharedString::from(
            "Finish or resign your current bot game first.",
        ));
        return;
    }
    let target = {
        let st = lock_state(state);
        play_from_here_target(&st, app)
    };
    match target {
        Err(msg) => {
            app.set_course_action_status(slint::SharedString::from(msg));
        }
        Ok((fen, side)) => {
            *lock(&PLAY_PENDING) = Some(fen);
            app.set_course_action_status(slint::SharedString::default());
            // Uses the Play page's current persona / engine settings.
            app.invoke_play_new_game(slint::SharedString::from(side), app.get_play_elo());
            *lock(&PLAY_PENDING) = None;
            app.invoke_select_screen(slint::SharedString::from("play"));
        }
    }
}

// ---------------------------------------------------------------- Tablebase

static TB_LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);
static TB_BLOCKED_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
/// The tablebase entry for the position the Endgame Trainer currently shows.
static TB_CURRENT: Mutex<Option<(String, TbPosition)>> = Mutex::new(None);

const TB_MIN_GAP: Duration = Duration::from_millis(1100);
const TB_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(60);
const TB_OFFLINE_BACKOFF: Duration = Duration::from_secs(30);

fn parse_cached(body: &str) -> Option<TbPosition> {
    parse_tablebase_json(body).ok().filter(|p| p.wdl.is_some())
}

/// Cache first, then (throttled) the public tablebase. `None` when the position is not
/// eligible, the network is unreachable or the service is rate limiting.
fn tablebase_lookup(db_path: &str, fen: &str) -> Option<TbPosition> {
    if !is_tablebase_eligible(fen) {
        return None;
    }
    let mut db = open_thread_db(db_path).ok()?;
    if let Some(body) = db.get_tablebase_cache(fen).ok().flatten() {
        if let Some(pos) = parse_cached(&body) {
            return Some(pos);
        }
    }
    if lock(&TB_BLOCKED_UNTIL).is_some_and(|t| Instant::now() < t) {
        return None;
    }
    let normalized = db_manager::normalize_fen(fen);
    // One request at a time, at least a second apart.
    let mut last = lock(&TB_LAST_REQUEST);
    if let Some(t) = *last {
        let elapsed = t.elapsed();
        if elapsed < TB_MIN_GAP {
            std::thread::sleep(TB_MIN_GAP - elapsed);
        }
    }
    let result = build_http_runtime().and_then(|rt| {
        let client = lichess_client::LichessClient::new("");
        rt.block_on(client.tablebase_standard(&normalized))
    });
    *last = Some(Instant::now());
    drop(last);
    match result {
        Ok(body) => {
            let pos = parse_cached(&body)?;
            let _ = db.put_tablebase_cache(fen, &body, &tree::utc_timestamp_str());
            Some(pos)
        }
        Err(e) => {
            let wait = if e.contains("429") {
                TB_RATE_LIMIT_BACKOFF
            } else {
                TB_OFFLINE_BACKOFF
            };
            *lock(&TB_BLOCKED_UNTIL) = Some(Instant::now() + wait);
            None
        }
    }
}

/// Tablebase best reply for `chess` (the trainer's opponent) plus a centipawn-style score for
/// the side to move, for use in the engine-reply thread. `None` falls back to Stockfish.
pub(crate) fn tablebase_reply(db_path: &str, chess: &Chess) -> Option<(String, i32)> {
    let fen = fen_of(chess);
    let pos = tablebase_lookup(db_path, &fen)?;
    let uci = best_legal_uci(&pos, chess)?;
    Some((uci, pos.wdl.map(wdl_to_cp).unwrap_or(0)))
}

/// Clears the strip (new drill, drill finished or position about to change).
pub(crate) fn tablebase_clear(app: &AppWindow, keep_verdict: bool) {
    let bridge = app.global::<LineExtrasBridge>();
    bridge.set_tb_result(slint::SharedString::default());
    if !keep_verdict {
        bridge.set_tb_verdict(slint::SharedString::default());
    }
}

/// Looks the current trainer position up in the background and shows its exact result.
/// `user_to_move` marks that the result is from the user's point of view.
pub(crate) fn tablebase_show_position(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    chess: &Chess,
) {
    let fen = fen_of(chess);
    if !is_tablebase_eligible(&fen) {
        *lock(&TB_CURRENT) = None;
        if let Some(app) = app_weak.upgrade() {
            tablebase_clear(&app, true);
        }
        return;
    }
    let (db_path, generation) = {
        let st = lock_state(state);
        (st.db_path.clone(), st.endgame_generation)
    };
    let state = state.clone();
    let app_weak = app_weak.clone();
    std::thread::spawn(move || {
        let found = tablebase_lookup(&db_path, &fen);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            {
                let st = lock_state(&state);
                // Stale answer: the trainer moved on (or was reset) while we waited.
                if st.endgame_generation != generation || fen_of(&st.endgame_chess) != fen {
                    return;
                }
            }
            let bridge = app.global::<LineExtrasBridge>();
            match found {
                Some(pos) => {
                    bridge.set_tb_result(slint::SharedString::from(format!(
                        "Exact result for the side to move: {}",
                        pos.result_text()
                    )));
                    let white_to_move = fen.split_whitespace().nth(1) == Some("w");
                    crate::endgame_ctrl::show_tb_eval(&app, white_to_move, &pos);
                    *lock(&TB_CURRENT) = Some((fen, pos));
                }
                None => {
                    *lock(&TB_CURRENT) = None;
                    bridge.set_tb_result(slint::SharedString::from(
                        "Tablebase unavailable (offline or rate limited) - Stockfish is guiding the replies.",
                    ));
                }
            }
        });
    });
}

/// Judges the user's move against the tablebase data for the position it was played from
/// (memory first, then the local cache) and shows the verdict.
pub(crate) fn tablebase_judge_user_move(
    st: &AppState,
    app: &AppWindow,
    fen_before: &str,
    played_uci: &str,
) -> Option<TbPosition> {
    let bridge = app.global::<LineExtrasBridge>();
    bridge.set_tb_result(slint::SharedString::default());
    let current = lock(&TB_CURRENT)
        .as_ref()
        .filter(|(f, _)| f == fen_before)
        .map(|(_, p)| p.clone());
    let pos = current.or_else(|| {
        if !is_tablebase_eligible(fen_before) {
            return None;
        }
        st.db
            .get_tablebase_cache(fen_before)
            .ok()
            .flatten()
            .and_then(|b| parse_cached(&b))
    });
    match pos.as_ref().and_then(|p| judge_move(p, played_uci)) {
        Some(v) => {
            bridge.set_tb_verdict_good(v.kept);
            bridge.set_tb_verdict(slint::SharedString::from(v.text));
        }
        None => bridge.set_tb_verdict(slint::SharedString::default()),
    }
    *lock(&TB_CURRENT) = None;
    pos
}

// ---------------------------------------------------------------- Wiring

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let bridge = app.global::<LineExtrasBridge>();

    // Step the note panel through the line's moves.
    {
        let state = ctx.state.clone();
        let app_weak = app.as_weak();
        bridge.on_note_step(move |delta| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let shown = NOTE_SHOWN.load(Ordering::Relaxed);
            if shown == NO_PLY {
                return;
            }
            let target = (shown as i64 + i64::from(delta)).max(0) as usize;
            let st = lock_state(&state);
            show_note(&st, &app, target);
        });
    }

    // Save the note of the move on screen.
    {
        let state = ctx.state.clone();
        let app_weak = app.as_weak();
        bridge.on_note_save(move |text| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let shown = NOTE_SHOWN.load(Ordering::Relaxed);
            let mut st = lock_state(&state);
            let Some(edge) = st.drill_line_moves.get(shown).cloned() else {
                return;
            };
            let Some((side, _)) = st.db.get_node_side_and_fen(edge.parent_id).ok().flatten() else {
                return;
            };
            let clean = sanitize_note(text.as_str());
            let bridge = app.global::<LineExtrasBridge>();
            match st.db.set_move_note(
                &edge.parent_fen,
                &side,
                &edge.uci,
                &clean,
                &tree::utc_timestamp_str(),
            ) {
                Ok(()) => {
                    bridge.set_note_text(slint::SharedString::from(clean.as_str()));
                    bridge.set_note_status(slint::SharedString::from(if clean.is_empty() {
                        "Note removed."
                    } else {
                        "Saved."
                    }));
                }
                Err(e) => bridge.set_note_status(slint::SharedString::from(format!(
                    "Could not save note: {e}"
                ))),
            }
        });
    }

    // Play from here / Play it out.
    {
        let state = ctx.state.clone();
        let app_weak = app.as_weak();
        bridge.on_play_from_here(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            play_from_here(&state, &app);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::Color;

    #[test]
    fn begin_play_game_consumes_the_pending_start() {
        *lock(&PLAY_PENDING) = Some("8/8/8/4k3/8/3K4/8/R7 w - - 0 1".to_string());
        assert_eq!(
            begin_play_game().as_deref(),
            Some("8/8/8/4k3/8/3K4/8/R7 w - - 0 1")
        );
        assert_eq!(
            play_start_fen().as_deref(),
            Some("8/8/8/4k3/8/3K4/8/R7 w - - 0 1")
        );
        // A normal game afterwards starts from the initial position again.
        assert_eq!(begin_play_game(), None);
        assert_eq!(play_start_fen(), None);
    }

    #[test]
    fn bridge_helpers_agree_on_colors() {
        let c = chess_from_fen("8/8/8/4k3/8/3K4/8/R7 w - - 0 1").unwrap();
        assert_eq!(c.turn(), Color::White);
    }
}
