use crate::*;
use db_manager::{GameRecord, SqliteStore};
use shakmaty::uci::Uci;
use shakmaty::{Chess, Position};
use std::rc::Rc;

// Convert FEN string to 64 side-aware piece codes so the UI can pick glyphs/colors.
pub(crate) fn fen_to_pieces(fen: &str) -> Vec<slint::SharedString> {
    let board_part = fen.split_whitespace().next().unwrap_or(fen);
    let mut pieces = vec![slint::SharedString::from(""); 64];
    let mut square_idx = 0usize;

    for ch in board_part.chars() {
        if ch == '/' {
            continue;
        }
        if let Some(digit) = ch.to_digit(10) {
            square_idx += digit as usize;
        } else {
            if let Some(slot) = pieces.get_mut(square_idx) {
                *slot = slint::SharedString::from(ch.to_string());
            }
            square_idx += 1;
        }
    }
    pieces
}

pub(crate) fn sync_play_captured_pieces(app: &AppWindow, fen: &str) {
    let cap = crate::board_ui::captured_material_from_fen(fen);
    app.set_play_captured_by_white(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        cap.by_white
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))));
    app.set_play_captured_by_black(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        cap.by_black
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))));
    app.set_play_white_material_adv(slint::SharedString::from(cap.white_adv_text));
    app.set_play_black_material_adv(slint::SharedString::from(cap.black_adv_text));
}

pub(crate) fn sync_drill_captured_pieces(app: &AppWindow, fen: &str) {
    let cap = crate::board_ui::captured_material_from_fen(fen);
    app.set_drill_captured_by_white(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        cap.by_white
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))));
    app.set_drill_captured_by_black(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        cap.by_black
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))));
    app.set_drill_white_material_adv(slint::SharedString::from(cap.white_adv_text));
    app.set_drill_black_material_adv(slint::SharedString::from(cap.black_adv_text));
}

/// Id of the next non-chapter entry after `current` in display order (`(id, is_chapter)`).
pub(crate) fn next_line_id_after<'a>(
    entries: impl IntoIterator<Item = (&'a str, bool)>,
    current: &str,
) -> Option<String> {
    let mut seen = false;
    for (id, is_chapter) in entries {
        if seen && !is_chapter {
            return Some(id.to_string());
        }
        if !is_chapter && id == current {
            seen = true;
        }
    }
    None
}

/// True when the configured engine is a real Stockfish (same rule as the engine notice).
pub(crate) fn is_real_engine_path(path: &str) -> bool {
    !path.trim().is_empty() && !path.to_ascii_lowercase().contains("mock")
}

pub(crate) fn sync_review_captured_pieces(app: &AppWindow, fen: &str) {
    let cap = crate::board_ui::captured_material_from_fen(fen);
    app.set_review_captured_by_white(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        cap.by_white
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))));
    app.set_review_captured_by_black(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        cap.by_black
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))));
    app.set_review_white_material_adv(slint::SharedString::from(cap.white_adv_text));
    app.set_review_black_material_adv(slint::SharedString::from(cap.black_adv_text));
}

/// Build a PGN-style move label (`"1. e4"` or `"1... e5"`, respecting custom FEN fullmove/turn).
pub(crate) fn move_label_from_fen(fen_before: &str, fallback_ply: u32, san: &str) -> String {
    let mut parts = fen_before.split_whitespace();
    let _board = parts.next();
    let turn = parts.next();
    let _castling = parts.next();
    let _ep = parts.next();
    let _halfmove = parts.next();
    let fullmove = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or_else(|| fallback_ply.div_ceil(2));
    if turn == Some("b") {
        format!("{fullmove}... {san}")
    } else {
        format!("{fullmove}. {san}")
    }
}

/// Returns `true` when moving from `from_sq` to `to_sq` in `pos` is a legal pawn promotion.
pub(crate) fn needs_promotion_choice(pos: &Chess, from_sq: &str, to_sq: &str) -> bool {
    let base = format!("{from_sq}{to_sq}");
    let normal_ok = base
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(pos).ok())
        .is_some();
    if normal_ok {
        return false;
    }
    format!("{base}q")
        .parse::<Uci>()
        .ok()
        .and_then(|u| u.to_move(pos).ok())
        .is_some()
}

/// Classify a legal move played from `before`: which sound it makes and its
/// `(from, to)` board indices for last-move highlighting. `None` if illegal.
pub(crate) fn classify_move_feedback(
    before: &Chess,
    uci: &str,
) -> Option<(crate::sound::MoveSound, i32, i32)> {
    let mv = uci.parse::<Uci>().ok()?.to_move(before).ok()?;
    let mut after = before.clone();
    after.play_unchecked(&mv);
    let sound = if after.is_check() {
        crate::sound::MoveSound::Check
    } else if mv.is_capture() {
        crate::sound::MoveSound::Capture
    } else {
        crate::sound::MoveSound::Move
    };
    let (from, to) = crate::board_ui::uci_to_indices(uci)?;
    Some((sound, from, to))
}

/// Play the move sound and return last-move indices, `(-1, -1)` for an illegal move.
/// Call with the position BEFORE the move was applied.
pub(crate) fn move_feedback(before: &Chess, uci: &str) -> (i32, i32) {
    match classify_move_feedback(before, uci) {
        Some((sound, from, to)) => {
            crate::sound::play(sound);
            (from, to)
        }
        None => (-1, -1),
    }
}

/// Short error blip for a rejected/incorrect move.
pub(crate) fn illegal_feedback() {
    crate::sound::play(crate::sound::MoveSound::Illegal);
}

/// Visual specification for a smooth sliding piece move animation (including optional castling rook).
#[derive(Debug, Clone)]
pub(crate) struct MoveAnimSpec {
    pub(crate) piece: String,
    pub(crate) from: i32,
    pub(crate) to: i32,
    pub(crate) rook_piece: String,
    pub(crate) rook_from: i32,
    pub(crate) rook_to: i32,
}

fn shakmaty_piece_code(piece: shakmaty::Piece) -> String {
    let ch = match (piece.color, piece.role) {
        (shakmaty::Color::White, shakmaty::Role::King) => 'K',
        (shakmaty::Color::White, shakmaty::Role::Queen) => 'Q',
        (shakmaty::Color::White, shakmaty::Role::Rook) => 'R',
        (shakmaty::Color::White, shakmaty::Role::Bishop) => 'B',
        (shakmaty::Color::White, shakmaty::Role::Knight) => 'N',
        (shakmaty::Color::White, shakmaty::Role::Pawn) => 'P',
        (shakmaty::Color::Black, shakmaty::Role::King) => 'k',
        (shakmaty::Color::Black, shakmaty::Role::Queen) => 'q',
        (shakmaty::Color::Black, shakmaty::Role::Rook) => 'r',
        (shakmaty::Color::Black, shakmaty::Role::Bishop) => 'b',
        (shakmaty::Color::Black, shakmaty::Role::Knight) => 'n',
        (shakmaty::Color::Black, shakmaty::Role::Pawn) => 'p',
    };
    ch.to_string()
}

fn sq_to_board_idx(sq: shakmaty::Square) -> i32 {
    let col = i32::from(u8::from(sq.file()));
    let row = 7 - i32::from(u8::from(sq.rank()));
    row * 8 + col
}

/// Extract the sliding piece (and castling rook, if any) BEFORE applying `uci` to `before`.
pub(crate) fn extract_move_anim(before: &Chess, uci: &str) -> Option<MoveAnimSpec> {
    let mv = uci.parse::<Uci>().ok()?.to_move(before).ok()?;
    let mover = before.turn();
    match mv {
        shakmaty::Move::Castle { king, rook } => {
            let side = mv.castling_side()?;
            let king_to = side.king_to(mover);
            let rook_to = side.rook_to(mover);
            Some(MoveAnimSpec {
                piece: shakmaty_piece_code(shakmaty::Piece {
                    color: mover,
                    role: shakmaty::Role::King,
                }),
                from: sq_to_board_idx(king),
                to: sq_to_board_idx(king_to),
                rook_piece: shakmaty_piece_code(shakmaty::Piece {
                    color: mover,
                    role: shakmaty::Role::Rook,
                }),
                rook_from: sq_to_board_idx(rook),
                rook_to: sq_to_board_idx(rook_to),
            })
        }
        _ => {
            let from_sq = mv.from()?;
            let piece_role = mv.promotion().unwrap_or_else(|| mv.role());
            Some(MoveAnimSpec {
                piece: shakmaty_piece_code(shakmaty::Piece {
                    color: mover,
                    role: piece_role,
                }),
                from: sq_to_board_idx(from_sq),
                to: sq_to_board_idx(mv.to()),
                rook_piece: String::new(),
                rook_from: -1,
                rook_to: -1,
            })
        }
    }
}

thread_local! {
    static BOARD_ANIM_TIMERS: std::cell::RefCell<std::collections::HashMap<&'static str, slint::Timer>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

const ANIM_DURATION_MS: f32 = 165.0;

pub(crate) fn cancel_drill_anim(app: &AppWindow) {
    BOARD_ANIM_TIMERS.with(|map| {
        map.borrow_mut().remove("drill");
    });
    app.set_drill_anim_piece(slint::SharedString::default());
    app.set_drill_anim_from(-1);
    app.set_drill_anim_to(-1);
    app.set_drill_anim_progress(1.0);
    app.set_drill_anim_rook_piece(slint::SharedString::default());
    app.set_drill_anim_rook_from(-1);
    app.set_drill_anim_rook_to(-1);
}

pub(crate) fn start_drill_anim(app: &AppWindow, spec: MoveAnimSpec) {
    app.set_drill_anim_piece(slint::SharedString::from(spec.piece));
    app.set_drill_anim_from(spec.from);
    app.set_drill_anim_to(spec.to);
    app.set_drill_anim_rook_piece(slint::SharedString::from(spec.rook_piece));
    app.set_drill_anim_rook_from(spec.rook_from);
    app.set_drill_anim_rook_to(spec.rook_to);
    app.set_drill_anim_progress(0.0);

    let app_weak = app.as_weak();
    let started = std::time::Instant::now();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(16),
        move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let t = (started.elapsed().as_secs_f32() * 1000.0 / ANIM_DURATION_MS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            app.set_drill_anim_progress(eased);
            if t >= 1.0 {
                cancel_drill_anim(&app);
            }
        },
    );
    BOARD_ANIM_TIMERS.with(|map| {
        map.borrow_mut().insert("drill", timer);
    });
}

pub(crate) fn cancel_play_anim(app: &AppWindow) {
    BOARD_ANIM_TIMERS.with(|map| {
        map.borrow_mut().remove("play");
    });
    app.set_play_anim_piece(slint::SharedString::default());
    app.set_play_anim_from(-1);
    app.set_play_anim_to(-1);
    app.set_play_anim_progress(1.0);
    app.set_play_anim_rook_piece(slint::SharedString::default());
    app.set_play_anim_rook_from(-1);
    app.set_play_anim_rook_to(-1);
}

pub(crate) fn start_play_anim(app: &AppWindow, spec: MoveAnimSpec) {
    app.set_play_anim_piece(slint::SharedString::from(spec.piece));
    app.set_play_anim_from(spec.from);
    app.set_play_anim_to(spec.to);
    app.set_play_anim_rook_piece(slint::SharedString::from(spec.rook_piece));
    app.set_play_anim_rook_from(spec.rook_from);
    app.set_play_anim_rook_to(spec.rook_to);
    app.set_play_anim_progress(0.0);

    let app_weak = app.as_weak();
    let started = std::time::Instant::now();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(16),
        move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let t = (started.elapsed().as_secs_f32() * 1000.0 / ANIM_DURATION_MS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            app.set_play_anim_progress(eased);
            if t >= 1.0 {
                cancel_play_anim(&app);
            }
        },
    );
    BOARD_ANIM_TIMERS.with(|map| {
        map.borrow_mut().insert("play", timer);
    });
}

pub(crate) fn cancel_endgame_anim(app: &AppWindow) {
    BOARD_ANIM_TIMERS.with(|map| {
        map.borrow_mut().remove("endgame");
    });
    app.set_endgame_anim_piece(slint::SharedString::default());
    app.set_endgame_anim_from(-1);
    app.set_endgame_anim_to(-1);
    app.set_endgame_anim_progress(1.0);
    app.set_endgame_anim_rook_piece(slint::SharedString::default());
    app.set_endgame_anim_rook_from(-1);
    app.set_endgame_anim_rook_to(-1);
}

pub(crate) fn start_endgame_anim(app: &AppWindow, spec: MoveAnimSpec) {
    app.set_endgame_anim_piece(slint::SharedString::from(spec.piece));
    app.set_endgame_anim_from(spec.from);
    app.set_endgame_anim_to(spec.to);
    app.set_endgame_anim_rook_piece(slint::SharedString::from(spec.rook_piece));
    app.set_endgame_anim_rook_from(spec.rook_from);
    app.set_endgame_anim_rook_to(spec.rook_to);
    app.set_endgame_anim_progress(0.0);

    let app_weak = app.as_weak();
    let started = std::time::Instant::now();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(16),
        move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let t = (started.elapsed().as_secs_f32() * 1000.0 / ANIM_DURATION_MS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            app.set_endgame_anim_progress(eased);
            if t >= 1.0 {
                cancel_endgame_anim(&app);
            }
        },
    );
    BOARD_ANIM_TIMERS.with(|map| {
        map.borrow_mut().insert("endgame", timer);
    });
}

const REVIEW_ANIM_DURATION_MS: f32 = 115.0;

pub(crate) fn cancel_review_anim(app: &AppWindow) {
    BOARD_ANIM_TIMERS.with(|map| {
        map.borrow_mut().remove("review");
    });
    app.set_review_anim_piece(slint::SharedString::default());
    app.set_review_anim_from(-1);
    app.set_review_anim_to(-1);
    app.set_review_anim_progress(1.0);
    app.set_review_anim_rook_piece(slint::SharedString::default());
    app.set_review_anim_rook_from(-1);
    app.set_review_anim_rook_to(-1);
}

pub(crate) fn start_review_anim(app: &AppWindow, spec: MoveAnimSpec) {
    app.set_review_anim_piece(slint::SharedString::from(spec.piece));
    app.set_review_anim_from(spec.from);
    app.set_review_anim_to(spec.to);
    app.set_review_anim_rook_piece(slint::SharedString::from(spec.rook_piece));
    app.set_review_anim_rook_from(spec.rook_from);
    app.set_review_anim_rook_to(spec.rook_to);
    app.set_review_anim_progress(0.0);

    let app_weak = app.as_weak();
    let started = std::time::Instant::now();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(16),
        move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let t = (started.elapsed().as_secs_f32() * 1000.0 / REVIEW_ANIM_DURATION_MS)
                .clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            app.set_review_anim_progress(eased);
            if t >= 1.0 {
                cancel_review_anim(&app);
            }
        },
    );
    BOARD_ANIM_TIMERS.with(|map| {
        map.borrow_mut().insert("review", timer);
    });
}

/// Current local timestamp as `"YYYY-MM-DD HH:MM:SS"`.
pub(crate) fn local_datetime_now_str() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Convert Unix epoch seconds into local `"YYYY-MM-DD HH:MM:SS"`.
pub(crate) fn format_unix_secs_local(secs: i64) -> Option<String> {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0).map(|dt| {
        dt.with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    })
}

fn parse_ymd_str(s: &str) -> Option<(u32, u32, u32)> {
    let cleaned = s.trim().replace('.', "-");
    let date_part = cleaned.split([' ', 'T']).next()?;
    let mut parts = date_part.split('-');
    let y: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if (1..=12).contains(&m) && (1..=31).contains(&d) {
        Some((y, m, d))
    } else {
        None
    }
}

fn parse_hm_str(s: &str) -> Option<(u32, u32)> {
    let trimmed = s.trim();
    let time_part = if let Some((_, rhs)) = trimmed.split_once([' ', 'T']) {
        rhs
    } else if trimmed.contains(':') {
        trimmed
    } else {
        return None;
    };
    let mut parts = time_part.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    if h < 24 && m < 60 {
        Some((h, m))
    } else {
        None
    }
}

/// Format a game's stored date/time (plus optional PGN time headers) according to
/// the user's `date_format` (`"DD/MM/YY"` default, `"MM/DD/YY"`, `"YYYY-MM-DD"`)
/// and `time_format` (`"12h"` default, `"24h"`).
pub(crate) fn format_game_datetime(
    played_at: Option<&str>,
    pgn_headers: &std::collections::HashMap<String, String>,
    date_format: &str,
    time_format: &str,
) -> String {
    let ymd = played_at.and_then(parse_ymd_str).or_else(|| {
        pgn_headers
            .get("EndDate")
            .or_else(|| pgn_headers.get("Date"))
            .or_else(|| pgn_headers.get("UTCDate"))
            .and_then(|v| parse_ymd_str(v))
    });
    let hm = played_at.and_then(parse_hm_str).or_else(|| {
        pgn_headers
            .get("EndTime")
            .or_else(|| pgn_headers.get("StartTime"))
            .or_else(|| pgn_headers.get("UTCTime"))
            .and_then(|v| parse_hm_str(v))
    });

    let Some((y, m, d)) = ymd else {
        return played_at
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown")
            .to_string();
    };

    let date_str = match date_format {
        "MM/DD/YY" => format!("{m:02}/{d:02}/{:02}", y % 100),
        "YYYY-MM-DD" => format!("{y:04}-{m:02}-{d:02}"),
        _ => format!("{d:02}/{m:02}/{:02}", y % 100),
    };

    if let Some((h, min)) = hm {
        let time_str = match time_format {
            "24h" => format!("{h:02}:{min:02}"),
            _ => {
                let h12 = match h % 12 {
                    0 => 12,
                    other => other,
                };
                let ampm = if h < 12 { "AM" } else { "PM" };
                format!("{h12:02}:{min:02} {ampm}")
            }
        };
        format!("{date_str} · {time_str}")
    } else {
        date_str
    }
}

/// Open a short-lived WAL connection for a background thread (sets WAL + busy_timeout).
pub(crate) fn open_thread_db(db_path: &str) -> Result<SqliteStore, String> {
    SqliteStore::new(db_path).map_err(|e| format!("database open failed: {e}"))
}

pub(crate) fn build_http_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

// Helper to convert board index (0..63) to chess square name (e.g. e2)
pub(crate) fn index_to_square(idx: usize) -> String {
    let col = idx % 8;
    let row = idx / 8;
    let file = (b'a' + col as u8) as char;
    let rank = (b'8' - row as u8) as char;
    format!("{}{}", file, rank)
}

pub(crate) const EVAL_UNKNOWN_SENTINEL: i32 = 999_999;

pub(crate) fn eval_sentinel_to_opt(raw: i32) -> Option<i32> {
    if raw == EVAL_UNKNOWN_SENTINEL {
        None
    } else {
        Some(raw)
    }
}

pub(crate) fn empty_legal_targets() -> slint::ModelRc<bool> {
    slint::ModelRc::from(Rc::new(slint::VecModel::from(Vec::<bool>::new())))
}

pub(crate) fn legal_targets_model(pos: &Chess, from_idx: i32) -> slint::ModelRc<bool> {
    slint::ModelRc::from(Rc::new(slint::VecModel::from(
        board_ui::legal_targets_from(pos, from_idx),
    )))
}

pub(crate) fn is_retryable_mistake_class(class: &str) -> bool {
    matches!(class, "Miss" | "Mistake" | "Blunder")
}

/// Helper: check if board index `idx` holds a piece belonging to the side to move.
pub(crate) fn square_has_mover_piece(pos: &Chess, idx: usize) -> bool {
    let Ok(sq) = index_to_square(idx).parse::<shakmaty::Square>() else {
        return false;
    };
    pos.board().color_at(sq) == Some(pos.turn())
}

/// Insert a game + its per-ply positions atomically. Validates PGN moves before
/// writing anything so parse errors never leave empty-position game rows.
pub(crate) fn ingest_pgn_game(
    db: &mut SqliteStore,
    game_id: &str,
    source: &str,
    pgn: &str,
    fallback_date: Option<String>,
) -> Result<(), String> {
    let parsed = pgn_processor::parse_pgn(pgn);
    if parsed.moves.is_empty() {
        return Err("PGN contains no legal moves".to_string());
    }
    let fens_and_moves = pgn_processor::game_to_fen_and_uci_from_fen(
        &parsed.moves,
        parsed.headers.get("FEN").map(String::as_str),
    )?;
    let header_date = parsed
        .headers
        .get("Date")
        .filter(|d| !d.is_empty() && !d.contains('?'))
        .map(|d| d.replace('.', "-"));
    let header_time = parsed
        .headers
        .get("EndTime")
        .or_else(|| parsed.headers.get("StartTime"))
        .or_else(|| parsed.headers.get("UTCTime"))
        .filter(|t| !t.is_empty() && !t.contains('?'))
        .cloned();
    let played_at = match (fallback_date.as_deref(), header_date, header_time) {
        (Some(fb), _, _) if fb.contains(':') => Some(fb.to_string()),
        (_, Some(d), Some(t)) => Some(format!("{d} {t}")),
        (_, Some(d), None) => Some(d),
        (Some(fb), None, _) => Some(fb.to_string()),
        (None, None, _) => Some(local_datetime_now_str()),
    };
    let game = GameRecord {
        id: game_id.to_string(),
        source: source.to_string(),
        white: parsed
            .headers
            .get("White")
            .cloned()
            .unwrap_or_else(|| "White".into()),
        black: parsed
            .headers
            .get("Black")
            .cloned()
            .unwrap_or_else(|| "Black".into()),
        result: parsed.result.clone(),
        eco: parsed.headers.get("ECO").cloned(),
        pgn: pgn.to_string(),
        played_at,
    };
    let tx = db.conn.savepoint().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO games (id, source, white, black, result, eco, pgn, played_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO NOTHING",
        rusqlite::params![
            game.id,
            game.source,
            game.white,
            game.black,
            game.result,
            game.eco,
            game.pgn,
            game.played_at
        ],
    )
    .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO positions
                 (id, game_id, ply, fen, played_move, centipawn_loss, mistake_class,
                  best_move, tactical_theme, tactical_note, eval_cp)
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, NULL, NULL, NULL)
                 ON CONFLICT(id) DO NOTHING",
            )
            .map_err(|e| e.to_string())?;
        for (ply, (fen, uci_move)) in fens_and_moves.into_iter().enumerate() {
            stmt.execute(rusqlite::params![
                format!("{}_{}", game_id, ply + 1),
                game_id,
                (ply + 1) as u32,
                fen,
                uci_move
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

/// Per-ply marks for the progress bar: 0 pending, 1 correct first time, 2 missed,
/// 3 opponent played, 4 current ply (only while the run is active).
pub(crate) fn ply_marks_view(done: &[u8], cursor: usize, active: bool) -> Vec<i32> {
    done.iter()
        .enumerate()
        .map(|(i, m)| {
            if active && i == cursor {
                4
            } else {
                i32::from(*m)
            }
        })
        .collect()
}

fn plural(n: u32, word: &str) -> String {
    if n == 1 {
        format!("{n} {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Progress-bar caption, e.g. "Learn · Move 3 of 7 · 1 mistake". `queue` is `(line, of)` for Drill.
pub(crate) fn progress_label(
    mode: &str,
    cursor: usize,
    total: usize,
    mistakes: u32,
    hints: u32,
    queue: Option<(usize, usize)>,
) -> String {
    let name = match mode {
        "practice" => "Practice",
        "drill" => "Drill",
        _ => "Learn",
    };
    if total == 0 {
        return name.to_string();
    }
    let move_no = (cursor + 1).min(total);
    if mode == "drill" {
        return match queue {
            Some((i, n)) => format!("{name} · Line {i} of {n} · Move {move_no} of {total}"),
            None => format!("{name} · Move {move_no} of {total}"),
        };
    }
    let status = if mistakes == 0 && hints == 0 {
        "clean".to_string()
    } else {
        let mut parts = Vec::new();
        if mistakes > 0 {
            parts.push(plural(mistakes, "mistake"));
        }
        if hints > 0 && mode == "practice" {
            parts.push(plural(hints, "hint"));
        }
        if parts.is_empty() {
            "clean".to_string()
        } else {
            parts.join(", ")
        }
    };
    if mode == "learn" && mistakes == 0 {
        return format!("{name} · Move {move_no} of {total}");
    }
    format!("{name} · Move {move_no} of {total} · {status}")
}

/// Small xorshift64 PRNG (no external crate) used to shuffle the Drill pool.
pub(crate) struct XorShift64(u64);

impl XorShift64 {
    pub(crate) fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }
    pub(crate) fn from_clock() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        Self::new(nanos)
    }
    pub(crate) fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// Fisher-Yates shuffle.
pub(crate) fn shuffle_with<T>(items: &mut [T], rng: &mut XorShift64) {
    for i in (1..items.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

/// "Next review tomorrow" / "Next review in N days" (empty when nothing is scheduled).
pub(crate) fn next_review_text(days: Option<i64>) -> String {
    match days {
        None => String::new(),
        Some(d) if d <= 1 => "Next review tomorrow".to_string(),
        Some(d) => format!("Next review in {d} days"),
    }
}

/// Completion message after a Practice run of a line whose review was due.
pub(crate) fn review_result_message(clean: bool, days: Option<i64>) -> String {
    if !clean {
        return "Review missed \u{2014} it comes back tomorrow.".to_string();
    }
    match days {
        Some(d) if d > 1 => format!("Review passed \u{2014} next review in {d} days."),
        _ => "Review passed \u{2014} next review tomorrow.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::service::{engine_notice, side_to_move_label};

    #[test]
    fn next_review_text_formats() {
        assert_eq!(next_review_text(None), "");
        assert_eq!(next_review_text(Some(1)), "Next review tomorrow");
        assert_eq!(next_review_text(Some(7)), "Next review in 7 days");
    }

    #[test]
    fn review_result_messages() {
        assert_eq!(
            review_result_message(false, Some(1)),
            "Review missed \u{2014} it comes back tomorrow."
        );
        assert_eq!(
            review_result_message(true, Some(3)),
            "Review passed \u{2014} next review in 3 days."
        );
        assert!(review_result_message(true, Some(1)).contains("tomorrow"));
    }

    #[test]
    fn marks_view_flags_current_ply_only_when_active() {
        let done = [3u8, 1, 0, 0];
        assert_eq!(ply_marks_view(&done, 1, true), vec![3, 4, 0, 0]);
        assert_eq!(ply_marks_view(&done, 1, false), vec![3, 1, 0, 0]);
    }

    #[test]
    fn progress_labels_match_spec() {
        assert_eq!(
            progress_label("learn", 2, 7, 1, 0, None),
            "Learn · Move 3 of 7 · 1 mistake"
        );
        assert_eq!(
            progress_label("practice", 4, 7, 0, 0, None),
            "Practice · Move 5 of 7 · clean"
        );
        assert_eq!(
            progress_label("practice", 4, 7, 2, 1, None),
            "Practice · Move 5 of 7 · 2 mistakes, 1 hint"
        );
        assert_eq!(
            progress_label("drill", 3, 6, 0, 0, Some((2, 9))),
            "Drill · Line 2 of 9 · Move 4 of 6"
        );
        assert_eq!(
            progress_label("learn", 9, 7, 0, 0, None),
            "Learn · Move 7 of 7"
        );
    }

    #[test]
    fn shuffle_is_a_permutation_and_seed_dependent() {
        let mut a: Vec<u32> = (0..20).collect();
        let mut b = a.clone();
        shuffle_with(&mut a, &mut XorShift64::new(1));
        shuffle_with(&mut b, &mut XorShift64::new(2));
        assert_ne!(a, b);
        let mut sorted = a.clone();
        sorted.sort();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
        let mut c: Vec<u32> = (0..20).collect();
        shuffle_with(&mut c, &mut XorShift64::new(1));
        assert_eq!(a, c);
        let mut empty: Vec<u32> = vec![];
        shuffle_with(&mut empty, &mut XorShift64::new(0));
    }
    use shakmaty::fen::Fen;
    use shakmaty::CastlingMode;

    #[test]
    fn next_line_skips_chapters_and_handles_end() {
        let rows = [
            ("c1", true),
            ("a", false),
            ("b", false),
            ("c2", true),
            ("c", false),
        ];
        assert_eq!(next_line_id_after(rows, "a").as_deref(), Some("b"));
        assert_eq!(next_line_id_after(rows, "b").as_deref(), Some("c"));
        assert_eq!(next_line_id_after(rows, "c"), None);
        assert_eq!(next_line_id_after(rows, "missing"), None);
    }

    #[test]
    fn captured_material_for_fen_reports_missing_pieces() {
        // White is missing a pawn and Black is missing a queen.
        let cap = crate::board_ui::captured_material_from_fen(
            "rnb1kbnr/pppppppp/8/8/8/8/PPPPPPP1/RNBQKBNR w KQkq - 0 1",
        );
        assert!(!cap.by_white.is_empty());
        assert!(!cap.by_black.is_empty());
    }

    #[test]
    fn mock_or_missing_engine_is_not_real() {
        assert!(!is_real_engine_path("mock-stockfish.exe"));
        assert!(!is_real_engine_path(""));
        assert!(is_real_engine_path("C:/engines/stockfish.exe"));
    }

    #[test]
    fn fen_to_pieces_preserves_piece_side_codes() {
        let pieces = fen_to_pieces("r7/8/8/8/8/8/P7/K7 w - - 0 1");
        let as_strings: Vec<String> = pieces.iter().map(|piece| piece.to_string()).collect();

        assert_eq!(as_strings[0], "r");
        assert_eq!(as_strings[48], "P");
        assert_eq!(as_strings[56], "K");
        assert_eq!(as_strings[63], "");
    }

    #[test]
    fn custom_fen_move_labels_and_promotion_detection_work() {
        assert_eq!(
            super::move_label_from_fen("6k1/5ppp/8/8/8/8/5PPP/3R2K1 b - - 0 25", 1, "Kh8"),
            "25... Kh8"
        );
        assert_eq!(
            super::move_label_from_fen("6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 25", 1, "Rd8#"),
            "25. Rd8#"
        );
        let promo_pos: Chess = "4k3/P7/8/8/8/8/8/4K3 w - - 0 1"
            .parse::<Fen>()
            .unwrap()
            .into_position(CastlingMode::Standard)
            .unwrap();
        assert!(super::needs_promotion_choice(&promo_pos, "a7", "a8"));
        assert!(!super::needs_promotion_choice(&promo_pos, "e1", "e2"));
    }

    #[test]
    fn ingest_pgn_game_rejects_empty_and_accepts_spaced_zero_castling() {
        use db_manager::{SqliteStore, TrainingStore};
        let mut db = SqliteStore::new_in_memory().unwrap();
        db.bootstrap().unwrap();
        db.run_migrations().unwrap();

        let empty_err =
            super::ingest_pgn_game(&mut db, "g_empty", "test", "[Event \"Empty\"]\n\n*", None);
        assert!(empty_err.is_err());

        let pgn = "[Event \"QA\"]\n[White \"You\"]\n[Black \"Forge Bot\"]\n[Result \"1-0\"]\n\n\
                   1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 4. 0-0 Nf6 1-0";
        super::ingest_pgn_game(&mut db, "g_castle", "test", pgn, None).unwrap();
        let positions = db.get_positions_for_game("g_castle").unwrap();
        assert_eq!(positions.len(), 8);
        assert_eq!(positions[6].played_move, "e1g1");
    }

    #[test]
    fn eval_sentinel_and_retryable_mistake_helpers() {
        assert_eq!(
            super::eval_sentinel_to_opt(super::EVAL_UNKNOWN_SENTINEL),
            None
        );
        assert_eq!(super::eval_sentinel_to_opt(0), Some(0));
        assert_eq!(super::eval_sentinel_to_opt(-150), Some(-150));

        assert!(super::is_retryable_mistake_class("Miss"));
        assert!(super::is_retryable_mistake_class("Mistake"));
        assert!(super::is_retryable_mistake_class("Blunder"));
        assert!(!super::is_retryable_mistake_class("Best"));
        assert!(!super::is_retryable_mistake_class("Book"));
        assert!(!super::is_retryable_mistake_class(""));
    }

    #[test]
    fn side_to_move_label_reads_fen_and_defaults_to_white() {
        assert_eq!(
            side_to_move_label("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"),
            "White"
        );
        assert_eq!(
            side_to_move_label("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR b KQkq - 0 1"),
            "Black"
        );
        // Malformed FEN must fail toward White-at-bottom (spec: never block loading).
        assert_eq!(side_to_move_label(""), "White");
        assert_eq!(side_to_move_label("not a fen"), "White");
    }

    #[test]
    fn engine_notice_flags_only_the_mock_engine() {
        let mock = engine_notice("C:/repo/target/debug/mock-stockfish.exe");
        assert!(mock.is_some());
        assert!(mock.unwrap().contains("placeholder"));
        assert_eq!(engine_notice("C:/tools/stockfish.exe"), None);
        assert_eq!(engine_notice("/usr/bin/stockfish"), None);
    }

    #[test]
    fn format_game_datetime_respects_date_and_time_formats() {
        let empty = std::collections::HashMap::new();
        assert_eq!(
            format_game_datetime(Some("2026-12-07 14:35:10"), &empty, "DD/MM/YY", "12h"),
            "07/12/26 · 02:35 PM"
        );
        assert_eq!(
            format_game_datetime(Some("2026-12-07 00:05:00"), &empty, "DD/MM/YY", "12h"),
            "07/12/26 · 12:05 AM"
        );
        assert_eq!(
            format_game_datetime(Some("2026-12-07 12:30:00"), &empty, "MM/DD/YY", "24h"),
            "12/07/26 · 12:30"
        );
        assert_eq!(
            format_game_datetime(Some("2026-12-07"), &empty, "YYYY-MM-DD", "12h"),
            "2026-12-07"
        );
        let mut hdrs = std::collections::HashMap::new();
        hdrs.insert("EndTime".to_string(), "19:08:44".to_string());
        assert_eq!(
            format_game_datetime(Some("2026-11-03"), &hdrs, "DD/MM/YY", "12h"),
            "03/11/26 · 07:08 PM"
        );
    }
}

#[cfg(test)]
mod feedback_tests {
    use super::*;
    use crate::sound::MoveSound;

    fn pos(fen: &str) -> Chess {
        let f: shakmaty::fen::Fen = fen.parse().expect("fen");
        f.into_position(shakmaty::CastlingMode::Standard)
            .expect("pos")
    }

    #[test]
    fn classifies_quiet_capture_check_and_illegal() {
        let start = Chess::default();
        assert_eq!(
            classify_move_feedback(&start, "e2e4"),
            Some((MoveSound::Move, 52, 36))
        );
        assert_eq!(classify_move_feedback(&start, "e2e5"), None);
        let capture = pos("rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2");
        assert_eq!(
            classify_move_feedback(&capture, "e4d5").map(|f| f.0),
            Some(MoveSound::Capture)
        );
        let check = pos("rnbqkbnr/ppppp1pp/8/5p2/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2");
        assert_eq!(
            classify_move_feedback(&check, "d1h5").map(|f| f.0),
            Some(MoveSound::Check)
        );
    }
}
