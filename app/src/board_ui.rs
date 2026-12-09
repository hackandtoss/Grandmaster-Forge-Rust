//! Pure UI math and formatting helpers for the Slint `ChessBoard` and `Game Review` views.
//!
//! Square indices follow the board grid convention used by `main.rs` and `ChessBoard`:
//! `0 = a8`, `7 = h8`, `56 = a1`, `63 = h1` (`index = row * 8 + col`).

use shakmaty::uci::Uci;
use shakmaty::{Chess, File, Move, Position, Rank, Role, Square};

/// Board dimension in SVG viewbox units (`800 x 800`, i.e. `100 x 100` per square).
const BOARD_VIEWBOX_SQUARE: f32 = 100.0;
const HALF_SQUARE: f32 = 50.0;

/// Arrow geometry constants in `800 x 800` viewbox units.
const ARROW_HALF_SHAFT: f32 = 8.0;
const KNIGHT_ARROW_HALF_SHAFT: f32 = 10.0;
const ARROW_HALF_HEAD: f32 = 22.0;
const ARROW_HEAD_LENGTH: f32 = 36.0;
const ARROW_START_OFFSET: f32 = 18.0;
const ARROW_END_OFFSET: f32 = 14.0;

/// Sigmoid steepness matching the Lichess / chess.com centipawn win-probability curve.
const EVAL_SIGMOID_K: f64 = 0.003_682_08;
const EVAL_RATIO_MIN: f32 = 0.05;
const EVAL_RATIO_MAX: f32 = 0.95;
const EVAL_MATE_THRESHOLD_CP: i32 = 8_000;
const EVAL_CHECKMATE_CP: i32 = 10_000;
const EVAL_MATE_STEP_CP: i32 = 50;

/// Converts an algebraic square name (e.g. `"a8"`, `"e2"`, `"h1"`) to a `0..=63`
/// board index (`0 = a8`, `7 = h8`, `56 = a1`, `63 = h1`).
pub fn square_name_to_index(sq: &str) -> Option<i32> {
    let &[file_b, rank_b] = sq.as_bytes() else {
        return None;
    };
    if !matches!(file_b, b'a'..=b'h') || !matches!(rank_b, b'1'..=b'8') {
        return None;
    }
    let col = i32::from(file_b - b'a');
    let row = i32::from(b'8' - rank_b);
    Some(row * 8 + col)
}

/// Converts a 4- or 5-character UCI move string (e.g. `"e2e4"`, `"e7e8q"`) into
/// `(from_idx, to_idx)` board indices in `0..=63`.
pub fn uci_to_indices(uci: &str) -> Option<(i32, i32)> {
    let trimmed = uci.trim();
    let bytes = trimmed.as_bytes();
    match bytes.len() {
        4 => {}
        5 => {
            let promo = bytes.get(4).copied()?;
            if !matches!(promo, b'q' | b'r' | b'b' | b'n' | b'Q' | b'R' | b'B' | b'N') {
                return None;
            }
        }
        _ => return None,
    }
    let from_str = trimmed.get(0..2)?;
    let to_str = trimmed.get(2..4)?;
    let from_idx = square_name_to_index(from_str)?;
    let to_idx = square_name_to_index(to_str)?;
    Some((from_idx, to_idx))
}

/// Returns a 64-element `Vec<bool>` marking every legal destination square from
/// `from_idx` in `pos`.
///
/// For `Move::Castle`, the king's standard destination (`g1`, `c1`, `g8`, or `c8`)
/// is marked rather than `shakmaty`'s rook origin square.
pub fn legal_targets_from(pos: &Chess, from_idx: i32) -> Vec<bool> {
    let mut targets = vec![false; 64];
    let Some(from_sq) = index_to_shakmaty_square(from_idx) else {
        return targets;
    };

    for m in pos.legal_moves() {
        if m.from() != Some(from_sq) {
            continue;
        }
        let dest_sq = match m {
            Move::Castle { .. } => match m.castling_side() {
                Some(side) => side.king_to(pos.turn()),
                None => continue,
            },
            _ => m.to(),
        };
        let dest_idx = shakmaty_square_to_index(dest_sq);
        if let Some(slot) = targets.get_mut(dest_idx) {
            *slot = true;
        }
    }

    targets
}

/// Generates an SVG path command string (`M ... L ... Z`) for a filled board arrow
/// in an `800 x 800` coordinate system (suitable for Slint `Path`).
///
/// Returns an empty string if either square index is out of `0..64` or `from_idx == to_idx`.
pub fn arrow_svg_commands(from_idx: i32, to_idx: i32, flipped: bool) -> String {
    if !(0..64).contains(&from_idx) || !(0..64).contains(&to_idx) || from_idx == to_idx {
        return String::new();
    }

    let (x0, y0) = visual_square_center(from_idx, flipped);
    let (x1, y1) = visual_square_center(to_idx, flipped);

    let dx = x1 - x0;
    let dy = y1 - y0;
    let dist = dx.hypot(dy);
    if dist <= f32::EPSILON {
        return String::new();
    }

    let ux = dx / dist;
    let uy = dy / dist;
    let px = -uy;
    let py = ux;

    let start_x = x0 + ux * ARROW_START_OFFSET;
    let start_y = y0 + uy * ARROW_START_OFFSET;
    let tip_x = x1 - ux * ARROW_END_OFFSET;
    let tip_y = y1 - uy * ARROW_END_OFFSET;
    let neck_x = tip_x - ux * ARROW_HEAD_LENGTH;
    let neck_y = tip_y - uy * ARROW_HEAD_LENGTH;

    let tail_left = (
        start_x + px * ARROW_HALF_SHAFT,
        start_y + py * ARROW_HALF_SHAFT,
    );
    let neck_left = (
        neck_x + px * ARROW_HALF_SHAFT,
        neck_y + py * ARROW_HALF_SHAFT,
    );
    let barb_left = (neck_x + px * ARROW_HALF_HEAD, neck_y + py * ARROW_HALF_HEAD);
    let tip = (tip_x, tip_y);
    let barb_right = (neck_x - px * ARROW_HALF_HEAD, neck_y - py * ARROW_HALF_HEAD);
    let neck_right = (
        neck_x - px * ARROW_HALF_SHAFT,
        neck_y - py * ARROW_HALF_SHAFT,
    );
    let tail_right = (
        start_x - px * ARROW_HALF_SHAFT,
        start_y - py * ARROW_HALF_SHAFT,
    );

    format!(
        "M {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} Z",
        tail_left.0,
        tail_left.1,
        neck_left.0,
        neck_left.1,
        barb_left.0,
        barb_left.1,
        tip.0,
        tip.1,
        barb_right.0,
        barb_right.1,
        neck_right.0,
        neck_right.1,
        tail_right.0,
        tail_right.1,
    )
}

/// Generates an SVG path command string (`M ... L ... Z`) for a filled L-shaped
/// knight arrow in an `800 x 800` coordinate system (suitable for Slint `Path`).
///
/// The path starts at `from_idx`'s visual center offset by `ARROW_START_OFFSET`
/// along the 2-square leg, travels 2 squares along the longer axis to the elbow
/// square center with a 90° mitered corner, then travels 1 square perpendicular
/// into `to_idx` ending with an arrowhead.
///
/// Falls back to [`arrow_svg_commands`] if `(from_idx, to_idx)` is not a knight
/// jump (`(|dc|, |dr|)` neither `(1, 2)` nor `(2, 1)`).
pub fn knight_l_arrow_svg(from_idx: i32, to_idx: i32, flipped: bool) -> String {
    if !(0..64).contains(&from_idx) || !(0..64).contains(&to_idx) || from_idx == to_idx {
        return String::new();
    }

    let dc = (to_idx % 8 - from_idx % 8).abs();
    let dr = (to_idx / 8 - from_idx / 8).abs();
    if !((dc == 1 && dr == 2) || (dc == 2 && dr == 1)) {
        return arrow_svg_commands(from_idx, to_idx, flipped);
    }

    let (x0, y0) = visual_square_center(from_idx, flipped);
    let (x1, y1) = visual_square_center(to_idx, flipped);
    let dx = x1 - x0;
    let dy = y1 - y0;

    // Leg 1 travels 2 squares along the longer axis to the elbow square center;
    // Leg 2 travels 1 square perpendicular from the elbow into the destination.
    let (ex, ey, u1x, u1y, u2x, u2y) = if dx.abs() > dy.abs() {
        (x1, y0, dx.signum(), 0.0, 0.0, dy.signum())
    } else {
        (x0, y1, 0.0, dy.signum(), dx.signum(), 0.0)
    };

    let start_x = x0 + u1x * ARROW_START_OFFSET;
    let start_y = y0 + u1y * ARROW_START_OFFSET;
    let tip_x = x1 - u2x * ARROW_END_OFFSET;
    let tip_y = y1 - u2y * ARROW_END_OFFSET;
    let neck_x = tip_x - u2x * ARROW_HEAD_LENGTH;
    let neck_y = tip_y - u2y * ARROW_HEAD_LENGTH;

    let w = KNIGHT_ARROW_HALF_SHAFT;
    let h = ARROW_HALF_HEAD;

    // 9-vertex simple polygon: outer side along Leg 1 -> mitered outer elbow ->
    // Leg 2 outer neck & barb -> tip -> inner barb & neck -> mitered inner elbow -> tail.
    let tail_outer = (start_x - u2x * w, start_y - u2y * w);
    let elbow_outer = (ex + u1x * w - u2x * w, ey + u1y * w - u2y * w);
    let neck_outer = (neck_x + u1x * w, neck_y + u1y * w);
    let barb_outer = (neck_x + u1x * h, neck_y + u1y * h);
    let tip = (tip_x, tip_y);
    let barb_inner = (neck_x - u1x * h, neck_y - u1y * h);
    let neck_inner = (neck_x - u1x * w, neck_y - u1y * w);
    let elbow_inner = (ex - u1x * w + u2x * w, ey - u1y * w + u2y * w);
    let tail_inner = (start_x + u2x * w, start_y + u2y * w);

    format!(
        "M {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1} Z",
        tail_outer.0,
        tail_outer.1,
        elbow_outer.0,
        elbow_outer.1,
        neck_outer.0,
        neck_outer.1,
        barb_outer.0,
        barb_outer.1,
        tip.0,
        tip.1,
        barb_inner.0,
        barb_inner.1,
        neck_inner.0,
        neck_inner.1,
        elbow_inner.0,
        elbow_inner.1,
        tail_inner.0,
        tail_inner.1,
    )
}

/// Generates an SVG path command string for an arrow from `from_idx` to `to_idx`
/// in an `800 x 800` viewbox, automatically choosing [`knight_l_arrow_svg`] for
/// any `2 x 1` knight jump offset and [`arrow_svg_commands`] for all other moves.
pub fn smart_arrow_svg(from_idx: i32, to_idx: i32, flipped: bool) -> String {
    if !(0..64).contains(&from_idx) || !(0..64).contains(&to_idx) || from_idx == to_idx {
        return String::new();
    }
    let dr = (from_idx / 8 - to_idx / 8).abs();
    let dc = (from_idx % 8 - to_idx % 8).abs();
    if (dr == 1 && dc == 2) || (dr == 2 && dc == 1) {
        knight_l_arrow_svg(from_idx, to_idx, flipped)
    } else {
        arrow_svg_commands(from_idx, to_idx, flipped)
    }
}

/// Generates an SVG path command string for `uci_str` on `pos` using a piece-aware
/// shape in the `800 x 800` viewbox:
/// - Castling: concatenated king arrow + rook arrow (`"{king_arrow} {rook_arrow}"`).
/// - Knight moves: 90° L-shaped arrow via [`knight_l_arrow_svg`].
/// - All other moves: straight arrow via [`arrow_svg_commands`].
///
/// Falls back to [`uci_to_indices`] + [`smart_arrow_svg`] if `uci_str` cannot be
/// parsed or is illegal on `pos` (so knight-jump offsets still render as L-arrows;
/// returns `""` if invalid).
pub fn piece_shaped_arrow_svg(pos: &Chess, uci_str: &str, flipped: bool) -> String {
    let trimmed = uci_str.trim();
    if let Ok(uci) = trimmed.parse::<Uci>() {
        if let Ok(m) = uci.to_move(pos) {
            return match m {
                Move::Castle { king, rook } => {
                    if let Some(side) = m.castling_side() {
                        let turn = pos.turn();
                        let king_from = shakmaty_square_to_index(king) as i32;
                        let king_to = shakmaty_square_to_index(side.king_to(turn)) as i32;
                        let rook_from = shakmaty_square_to_index(rook) as i32;
                        let rook_to = shakmaty_square_to_index(side.rook_to(turn)) as i32;
                        let king_arrow = arrow_svg_commands(king_from, king_to, flipped);
                        let rook_arrow = arrow_svg_commands(rook_from, rook_to, flipped);
                        match (king_arrow.is_empty(), rook_arrow.is_empty()) {
                            (false, false) => format!("{king_arrow} {rook_arrow}"),
                            (false, true) => king_arrow,
                            (true, false) => rook_arrow,
                            (true, true) => String::new(),
                        }
                    } else {
                        String::new()
                    }
                }
                _ => {
                    let Some(from_sq) = m.from() else {
                        return String::new();
                    };
                    let from_idx = shakmaty_square_to_index(from_sq) as i32;
                    let to_idx = shakmaty_square_to_index(m.to()) as i32;
                    if m.role() == Role::Knight {
                        knight_l_arrow_svg(from_idx, to_idx, flipped)
                    } else {
                        arrow_svg_commands(from_idx, to_idx, flipped)
                    }
                }
            };
        }
    }

    if let Some((from_idx, to_idx)) = uci_to_indices(trimmed) {
        smart_arrow_svg(from_idx, to_idx, flipped)
    } else {
        String::new()
    }
}

/// Decoded evaluation for a board position (from White's perspective).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionEval {
    CheckmateWhite,
    CheckmateBlack,
    Stalemate,
    MateWhite(i32),
    MateBlack(i32),
    Centipawns(i32),
    Unknown,
}

/// Classifies a position's evaluation using exact `shakmaty` terminal detection on
/// `post_fen` first (so checkmate/stalemate is always exact), falling back to the
/// engine's encoded `eval_cp` (which encodes `Score::Mate(m)` as `±(10_000 - 50*m)`).
pub fn classify_eval(eval_cp: Option<i32>, post_fen: Option<&str>) -> PositionEval {
    if let Some(fen_str) = post_fen {
        if let Ok(parsed) = fen_str.parse::<shakmaty::fen::Fen>() {
            if let Ok(pos) = parsed.into_position::<Chess>(shakmaty::CastlingMode::Standard) {
                if pos.is_checkmate() {
                    return if pos.turn() == shakmaty::Color::Black {
                        PositionEval::CheckmateWhite
                    } else {
                        PositionEval::CheckmateBlack
                    };
                }
                if pos.is_stalemate() {
                    return PositionEval::Stalemate;
                }
            }
        }
    }
    let Some(cp) = eval_cp else {
        return PositionEval::Unknown;
    };
    if cp >= EVAL_CHECKMATE_CP {
        return PositionEval::CheckmateWhite;
    }
    if cp <= -EVAL_CHECKMATE_CP {
        return PositionEval::CheckmateBlack;
    }
    if cp >= EVAL_MATE_THRESHOLD_CP {
        let moves = ((EVAL_CHECKMATE_CP - cp + (EVAL_MATE_STEP_CP / 2)) / EVAL_MATE_STEP_CP).max(1);
        return PositionEval::MateWhite(moves);
    }
    if cp <= -EVAL_MATE_THRESHOLD_CP {
        let moves =
            ((EVAL_CHECKMATE_CP - cp.abs() + (EVAL_MATE_STEP_CP / 2)) / EVAL_MATE_STEP_CP).max(1);
        return PositionEval::MateBlack(moves);
    }
    PositionEval::Centipawns(cp)
}

/// Maps a White-perspective centipawn evaluation (with optional post-move FEN for exact
/// checkmate/stalemate) to White's share of the evaluation bar (`0.0` / `1.0` on checkmate,
/// `[0.04, 0.96]` on forced mates, `[0.05, 0.95]` on centipawn scores).
pub fn eval_white_ratio_for_fen(eval_cp: Option<i32>, post_fen: Option<&str>) -> f32 {
    match classify_eval(eval_cp, post_fen) {
        PositionEval::CheckmateWhite => 1.0,
        PositionEval::CheckmateBlack => 0.0,
        PositionEval::Stalemate | PositionEval::Unknown => 0.5,
        PositionEval::MateWhite(_) => 0.96,
        PositionEval::MateBlack(_) => 0.04,
        PositionEval::Centipawns(0) => 0.5,
        PositionEval::Centipawns(cp) => {
            let clamped_cp = f64::from(cp).clamp(-10_000.0, 10_000.0);
            let raw = 1.0 / (1.0 + (-EVAL_SIGMOID_K * clamped_cp).exp());
            (raw as f32).clamp(EVAL_RATIO_MIN, EVAL_RATIO_MAX)
        }
    }
}

/// Maps a White-perspective centipawn evaluation to White's share of the evaluation bar.
pub fn eval_white_ratio(eval_cp: Option<i32>) -> f32 {
    eval_white_ratio_for_fen(eval_cp, None)
}

/// Compact label for the vertical evaluation bar (`"#"`, `"M1"`, `"M3"`, `"M8"`, `"+1.4"`,
/// `"-0.8"`, `"0.0"`). For Black mates, the label sits at the dark top end of the bar.
pub fn eval_bar_label_for_fen(eval_cp: Option<i32>, post_fen: Option<&str>) -> String {
    match classify_eval(eval_cp, post_fen) {
        PositionEval::CheckmateWhite | PositionEval::CheckmateBlack => "#".to_string(),
        PositionEval::Stalemate | PositionEval::Unknown => "0.0".to_string(),
        PositionEval::MateWhite(m) | PositionEval::MateBlack(m) => format!("M{m}"),
        PositionEval::Centipawns(cp) => {
            let tenths = (f64::from(cp) / 10.0).round() as i32;
            if tenths == 0 {
                "0.0".to_string()
            } else {
                format!("{:+.1}", f64::from(tenths) / 10.0)
            }
        }
    }
}

/// Formats a White-perspective evaluation for display on the evaluation bar.
pub fn eval_bar_label(eval_cp: Option<i32>) -> String {
    eval_bar_label_for_fen(eval_cp, None)
}

/// Signed compact evaluation label for tooltips and Coach Analysis (`"#"`, `"M3"`, `"-M8"`,
/// `"+1.4"`, `"-0.8"`, `"0.0"`).
pub fn eval_signed_label_for_fen(eval_cp: Option<i32>, post_fen: Option<&str>) -> String {
    match classify_eval(eval_cp, post_fen) {
        PositionEval::CheckmateWhite => "1-0 (#)".to_string(),
        PositionEval::CheckmateBlack => "0-1 (#)".to_string(),
        PositionEval::Stalemate => "0.0 (Stalemate)".to_string(),
        PositionEval::Unknown => "0.0".to_string(),
        PositionEval::MateWhite(m) => format!("M{m}"),
        PositionEval::MateBlack(m) => format!("-M{m}"),
        PositionEval::Centipawns(cp) => {
            let tenths = (f64::from(cp) / 10.0).round() as i32;
            if tenths == 0 {
                "0.0".to_string()
            } else {
                format!("{:+.1}", f64::from(tenths) / 10.0)
            }
        }
    }
}

/// Rich human-readable evaluation summary for the Coach Analysis panel.
pub fn eval_analysis_text(eval_cp: Option<i32>, post_fen: Option<&str>) -> String {
    match classify_eval(eval_cp, post_fen) {
        PositionEval::CheckmateWhite => "Checkmate — White wins (1-0)".to_string(),
        PositionEval::CheckmateBlack => "Checkmate — Black wins (0-1)".to_string(),
        PositionEval::Stalemate => "Stalemate (0.0)".to_string(),
        PositionEval::MateWhite(m) => format!("M{m} (White mates in {m})"),
        PositionEval::MateBlack(m) => format!("-M{m} (Black mates in {m})"),
        PositionEval::Centipawns(cp) => eval_bar_label(Some(cp)),
        PositionEval::Unknown => String::new(),
    }
}

/// Converts a game's per-ply White-perspective `eval_cp` series into normalized heights.
#[allow(dead_code)]
pub fn eval_sparkline_heights(evals: &[Option<i32>]) -> Vec<f32> {
    evals.iter().copied().map(eval_white_ratio).collect()
}

/// Generates SVG `Path` commands (`1000 x 100` viewbox) for a continuous filled area
/// chart from precomputed `[0.0, 1.0]` White advantage ratios.
pub fn eval_graph_area_svg_from_ratios(ratios: &[f32]) -> String {
    if ratios.is_empty() {
        return String::new();
    }
    let pts = eval_graph_points_from_ratios(ratios);
    let mut out = String::with_capacity(pts.len() * 18 + 32);
    out.push_str("M 0.0 100.0");
    for (x, y) in &pts {
        out.push_str(&format!(" L {x:.1} {y:.1}"));
    }
    out.push_str(" L 1000.0 100.0 Z");
    out
}

/// Generates SVG `Path` commands (`1000 x 100` viewbox) for the continuous top stroke line
/// from precomputed `[0.0, 1.0]` White advantage ratios.
pub fn eval_graph_line_svg_from_ratios(ratios: &[f32]) -> String {
    if ratios.is_empty() {
        return String::new();
    }
    let pts = eval_graph_points_from_ratios(ratios);
    let mut out = String::with_capacity(pts.len() * 18);
    for (idx, (x, y)) in pts.iter().enumerate() {
        if idx == 0 {
            out.push_str(&format!("M {x:.1} {y:.1}"));
        } else {
            out.push_str(&format!(" L {x:.1} {y:.1}"));
        }
    }
    out
}

/// Generates SVG `Path` commands (`1000 x 100` viewbox) for a continuous filled area
/// chart representing White's win-probability advantage across the game (Chess.com style).
#[allow(dead_code)]
pub fn eval_graph_area_svg(evals: &[Option<i32>]) -> String {
    let ratios = eval_sparkline_heights(evals);
    eval_graph_area_svg_from_ratios(&ratios)
}

/// Generates SVG `Path` commands (`1000 x 100` viewbox) for the continuous top stroke line
/// tracing White's evaluation across the game.
#[allow(dead_code)]
pub fn eval_graph_line_svg(evals: &[Option<i32>]) -> String {
    let ratios = eval_sparkline_heights(evals);
    eval_graph_line_svg_from_ratios(&ratios)
}

fn eval_graph_points_from_ratios(ratios: &[f32]) -> Vec<(f32, f32)> {
    let n = ratios.len();
    if n == 1 {
        let y = ((1.0 - ratios[0]) * 100.0).clamp(1.0, 99.0);
        return vec![(0.0, y), (1000.0, y)];
    }
    let denom = (n - 1) as f32;
    ratios
        .iter()
        .enumerate()
        .map(|(i, &r)| {
            let x = (i as f32 / denom) * 1000.0;
            let y = ((1.0 - r) * 100.0).clamp(1.0, 99.0);
            (x, y)
        })
        .collect()
}

fn index_to_shakmaty_square(idx: i32) -> Option<Square> {
    if !(0..64).contains(&idx) {
        return None;
    }
    let col = idx % 8;
    let row = idx / 8;
    let file = File::try_from(col).ok()?;
    let rank = Rank::try_from(7 - row).ok()?;
    Some(Square::from_coords(file, rank))
}

fn shakmaty_square_to_index(sq: Square) -> usize {
    let col = usize::from(sq.file());
    let row = 7usize.saturating_sub(usize::from(sq.rank()));
    row * 8 + col
}

fn visual_square_center(idx: i32, flipped: bool) -> (f32, f32) {
    let vis = if flipped { 63 - idx } else { idx };
    let col = (vis % 8) as f32;
    let row = (vis / 8) as f32;
    (
        col * BOARD_VIEWBOX_SQUARE + HALF_SQUARE,
        row * BOARD_VIEWBOX_SQUARE + HALF_SQUARE,
    )
}

/// Compact game count: `812`, `34.5k`, `1.2M`.
pub fn games_count_text(n: i64) -> String {
    let n = n.max(0);
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// Captured pieces and net material advantage derived from a chess FEN position.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CapturedMaterial {
    /// Black pieces captured by White (`"q"`, `"r"`, `"b"`, `"n"`, `"p"`), sorted highest value first.
    pub by_white: Vec<String>,
    /// White pieces captured by Black (`"Q"`, `"R"`, `"B"`, `"N"`, `"P"`), sorted highest value first.
    pub by_black: Vec<String>,
    /// Net material advantage for White (`"+3"`, or empty when <= 0).
    pub white_adv_text: String,
    /// Net material advantage for Black (`"+3"`, or empty when <= 0).
    pub black_adv_text: String,
}

/// Computes each side's captured pieces (relative to standard starting material,
/// adjusting for promoted pawns so promotions do not appear as phantom captures)
/// and net material advantage (`Q=9, R=5, B=3, N=3, P=1`).
pub fn captured_material_from_fen(fen: &str) -> CapturedMaterial {
    let board_part = fen.split_whitespace().next().unwrap_or("").trim();
    let Ok(board) = shakmaty::Board::from_ascii_board_fen(board_part.as_bytes()) else {
        return CapturedMaterial::default();
    };
    let white = board.by_color(shakmaty::Color::White);
    let black = board.by_color(shakmaty::Color::Black);

    let w_q = (board.by_role(Role::Queen) & white).count();
    let w_r = (board.by_role(Role::Rook) & white).count();
    let w_b = (board.by_role(Role::Bishop) & white).count();
    let w_n = (board.by_role(Role::Knight) & white).count();
    let w_p = (board.by_role(Role::Pawn) & white).count();

    let b_q = (board.by_role(Role::Queen) & black).count();
    let b_r = (board.by_role(Role::Rook) & black).count();
    let b_b = (board.by_role(Role::Bishop) & black).count();
    let b_n = (board.by_role(Role::Knight) & black).count();
    let b_p = (board.by_role(Role::Pawn) & black).count();

    let extra_w = w_q.saturating_sub(1)
        + w_r.saturating_sub(2)
        + w_b.saturating_sub(2)
        + w_n.saturating_sub(2);
    let extra_b = b_q.saturating_sub(1)
        + b_r.saturating_sub(2)
        + b_b.saturating_sub(2)
        + b_n.saturating_sub(2);

    let mut by_white = Vec::new();
    for _ in 0..1usize.saturating_sub(b_q) {
        by_white.push("q".to_string());
    }
    for _ in 0..2usize.saturating_sub(b_r) {
        by_white.push("r".to_string());
    }
    for _ in 0..2usize.saturating_sub(b_b) {
        by_white.push("b".to_string());
    }
    for _ in 0..2usize.saturating_sub(b_n) {
        by_white.push("n".to_string());
    }
    for _ in 0..8usize.saturating_sub(b_p).saturating_sub(extra_b) {
        by_white.push("p".to_string());
    }

    let mut by_black = Vec::new();
    for _ in 0..1usize.saturating_sub(w_q) {
        by_black.push("Q".to_string());
    }
    for _ in 0..2usize.saturating_sub(w_r) {
        by_black.push("R".to_string());
    }
    for _ in 0..2usize.saturating_sub(w_b) {
        by_black.push("B".to_string());
    }
    for _ in 0..2usize.saturating_sub(w_n) {
        by_black.push("N".to_string());
    }
    for _ in 0..8usize.saturating_sub(w_p).saturating_sub(extra_w) {
        by_black.push("P".to_string());
    }

    let white_val = (w_q * 9 + w_r * 5 + w_b * 3 + w_n * 3 + w_p) as i32;
    let black_val = (b_q * 9 + b_r * 5 + b_b * 3 + b_n * 3 + b_p) as i32;
    let diff = white_val - black_val;

    CapturedMaterial {
        by_white,
        by_black,
        white_adv_text: if diff > 0 {
            format!("+{diff}")
        } else {
            String::new()
        },
        black_adv_text: if diff < 0 {
            format!("+{}", -diff)
        } else {
            String::new()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::fen::Fen;
    use shakmaty::CastlingMode;

    fn parse_fen(fen: &str) -> Chess {
        let Ok(parsed) = fen.parse::<Fen>() else {
            panic!("invalid test FEN: {fen}");
        };
        let Ok(pos) = parsed.into_position(CastlingMode::Standard) else {
            panic!("illegal test FEN position: {fen}");
        };
        pos
    }

    #[test]
    fn square_name_to_index_corners_and_invalid() {
        assert_eq!(square_name_to_index("a8"), Some(0));
        assert_eq!(square_name_to_index("h8"), Some(7));
        assert_eq!(square_name_to_index("e2"), Some(52));
        assert_eq!(square_name_to_index("e4"), Some(36));
        assert_eq!(square_name_to_index("a1"), Some(56));
        assert_eq!(square_name_to_index("h1"), Some(63));

        assert_eq!(square_name_to_index(""), None);
        assert_eq!(square_name_to_index("e"), None);
        assert_eq!(square_name_to_index("e9"), None);
        assert_eq!(square_name_to_index("e0"), None);
        assert_eq!(square_name_to_index("i1"), None);
        assert_eq!(square_name_to_index("A8"), None);
        assert_eq!(square_name_to_index("e2e4"), None);
        assert_eq!(square_name_to_index("é2"), None);
    }

    #[test]
    fn uci_to_indices_normal_promotion_and_invalid() {
        assert_eq!(uci_to_indices("e2e4"), Some((52, 36)));
        assert_eq!(uci_to_indices("e7e8q"), Some((12, 4)));
        assert_eq!(uci_to_indices("a2a1n"), Some((48, 56)));
        assert_eq!(uci_to_indices(" e2e4 "), Some((52, 36)));

        assert_eq!(uci_to_indices(""), None);
        assert_eq!(uci_to_indices("e2"), None);
        assert_eq!(uci_to_indices("e2e9"), None);
        assert_eq!(uci_to_indices("e7e8x"), None);
        assert_eq!(uci_to_indices("e2e4qq"), None);
        assert_eq!(uci_to_indices("0000"), None);
    }

    #[test]
    fn legal_targets_from_starting_position() {
        let pos = Chess::default();

        let e2_targets = legal_targets_from(&pos, 52);
        assert_eq!(e2_targets.len(), 64);
        assert_eq!(e2_targets.iter().filter(|&&v| v).count(), 2);
        assert_eq!(e2_targets.get(44), Some(&true)); // e3
        assert_eq!(e2_targets.get(36), Some(&true)); // e4

        let g1_targets = legal_targets_from(&pos, 62);
        assert_eq!(g1_targets.iter().filter(|&&v| v).count(), 2);
        assert_eq!(g1_targets.get(45), Some(&true)); // f3
        assert_eq!(g1_targets.get(47), Some(&true)); // h3

        // Empty square, opponent piece, and out-of-range indices produce all-false masks.
        assert!(legal_targets_from(&pos, 36).iter().all(|&v| !v));
        assert!(legal_targets_from(&pos, 12).iter().all(|&v| !v));
        assert!(legal_targets_from(&pos, -1).iter().all(|&v| !v));
        assert!(legal_targets_from(&pos, 64).iter().all(|&v| !v));
    }

    #[test]
    fn legal_targets_from_castling_maps_king_destinations() {
        let white_castle = parse_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
        let white_targets = legal_targets_from(&white_castle, 60); // e1
        assert_eq!(white_targets.get(62), Some(&true)); // g1
        assert_eq!(white_targets.get(58), Some(&true)); // c1
        assert_eq!(white_targets.get(63), Some(&false)); // h1 rook square must not be marked
        assert_eq!(white_targets.get(56), Some(&false)); // a1 rook square must not be marked

        let black_castle = parse_fen("r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1");
        let black_targets = legal_targets_from(&black_castle, 4); // e8
        assert_eq!(black_targets.get(6), Some(&true)); // g8
        assert_eq!(black_targets.get(2), Some(&true)); // c8
        assert_eq!(black_targets.get(7), Some(&false)); // h8 rook square must not be marked
        assert_eq!(black_targets.first(), Some(&false)); // a8 rook square must not be marked
    }

    #[test]
    fn legal_targets_from_en_passant_and_promotion() {
        let ep_pos = parse_fen("rnbqkbnr/ppp1pppp/8/3pP3/8/8/PPPP1PPP/RNBQKBNR w KQkq d6 0 3");
        let e5_targets = legal_targets_from(&ep_pos, 28); // e5
        assert_eq!(e5_targets.get(20), Some(&true)); // e6
        assert_eq!(e5_targets.get(19), Some(&true)); // d6 en passant

        let promo_pos = parse_fen("8/4P3/8/8/8/8/8/k6K w - - 0 1");
        let e7_targets = legal_targets_from(&promo_pos, 12); // e7
        assert_eq!(e7_targets.iter().filter(|&&v| v).count(), 1);
        assert_eq!(e7_targets.get(4), Some(&true)); // e8
    }

    #[test]
    fn arrow_svg_commands_valid_flipped_and_invalid() {
        assert_eq!(arrow_svg_commands(-1, 36, false), "");
        assert_eq!(arrow_svg_commands(52, 64, false), "");
        assert_eq!(arrow_svg_commands(52, 52, false), "");
        assert_eq!(arrow_svg_commands(52, 52, true), "");

        let unflipped = arrow_svg_commands(52, 36, false); // e2 -> e4
        assert!(unflipped.starts_with("M "));
        assert!(unflipped.ends_with(" Z"));
        assert_eq!(unflipped.matches(" L ").count(), 6);
        assert!(unflipped.contains("450.0 464.0")); // tip 14px before (450, 450)

        let flipped = arrow_svg_commands(52, 36, true); // rotated 180° around (400, 400)
        assert!(flipped.starts_with("M "));
        assert!(flipped.ends_with(" Z"));
        assert!(flipped.contains("350.0 336.0")); // tip 14px before (350, 350)

        // Shortest 1-square move and knight move stay strictly inside 800 x 800 viewbox.
        for path in [
            arrow_svg_commands(52, 44, false), // e2 -> e3
            arrow_svg_commands(62, 45, false), // g1 -> f3
            arrow_svg_commands(0, 63, true),   // a8 -> h1 flipped
        ] {
            assert!(path.starts_with("M "));
            assert!(path.ends_with(" Z"));
            for token in path.split_whitespace() {
                if matches!(token, "M" | "L" | "Z") {
                    continue;
                }
                let Ok(coord) = token.parse::<f32>() else {
                    panic!("non-numeric coordinate token in SVG path: {token}");
                };
                assert!(
                    (0.0..=800.0).contains(&coord),
                    "coordinate out of viewbox bounds: {coord}"
                );
            }
        }
    }

    #[test]
    fn eval_white_ratio_bounds_symmetry_and_monotonicity() {
        assert_eq!(eval_white_ratio(None), 0.5);
        assert_eq!(eval_white_ratio(Some(0)), 0.5);
        assert_eq!(eval_white_ratio(Some(1_000)), 0.95);
        assert_eq!(eval_white_ratio(Some(9_850)), 0.96);
        assert_eq!(eval_white_ratio(Some(10_000)), 1.0);
        assert_eq!(eval_white_ratio(Some(i32::MAX)), 1.0);
        assert_eq!(eval_white_ratio(Some(-1_000)), 0.05);
        assert_eq!(eval_white_ratio(Some(-9_850)), 0.04);
        assert_eq!(eval_white_ratio(Some(-10_000)), 0.0);
        assert_eq!(eval_white_ratio(Some(i32::MIN)), 0.0);

        let cps = [-500, -200, -100, 0, 100, 200, 500];
        let ratios: Vec<f32> = cps.iter().map(|&cp| eval_white_ratio(Some(cp))).collect();
        for pair in ratios.windows(2) {
            if let [a, b] = pair {
                assert!(a < b, "expected strictly increasing ratio: {a} < {b}");
            }
        }

        for cp in [50, 150, 350, 700] {
            let sum = eval_white_ratio(Some(cp)) + eval_white_ratio(Some(-cp));
            assert!((sum - 1.0).abs() < 1e-5, "asymmetric ratio for {cp}: {sum}");
        }
    }

    #[test]
    fn eval_bar_label_formatting() {
        assert_eq!(eval_bar_label(None), "0.0");
        assert_eq!(eval_bar_label(Some(0)), "0.0");
        assert_eq!(eval_bar_label(Some(4)), "0.0");
        assert_eq!(eval_bar_label(Some(-4)), "0.0");
        assert_eq!(eval_bar_label(Some(140)), "+1.4");
        assert_eq!(eval_bar_label(Some(-80)), "-0.8");
        // Exact mate distances decoded from Score::Mate(m) => ±(10_000 - 50*m)
        assert_eq!(eval_bar_label(Some(9_950)), "M1");
        assert_eq!(eval_bar_label(Some(9_850)), "M3");
        assert_eq!(eval_bar_label(Some(9_600)), "M8");
        assert_eq!(eval_bar_label(Some(10_000)), "#");
        assert_eq!(eval_bar_label(Some(-9_950)), "M1");
        assert_eq!(eval_bar_label(Some(-9_600)), "M8");
        assert_eq!(eval_bar_label(Some(-10_000)), "#");

        // Exact checkmate detection directly from a post-move FEN (Scholar's Mate)
        let scholars_mate_fen =
            "r1bqkb1r/pppp1Qpp/2n2n2/4p3/2B1P3/8/PPPP1PPP/RNB1K1NR b KQkq - 0 4";
        assert_eq!(
            eval_bar_label_for_fen(Some(9_950), Some(scholars_mate_fen)),
            "#"
        );
        assert_eq!(
            eval_white_ratio_for_fen(Some(9_950), Some(scholars_mate_fen)),
            1.0
        );
        assert_eq!(
            eval_analysis_text(Some(9_950), Some(scholars_mate_fen)),
            "Checkmate — White wins (1-0)"
        );
        assert_eq!(
            eval_analysis_text(Some(-9_850), None),
            "-M3 (Black mates in 3)"
        );
    }

    #[test]
    fn eval_sparkline_heights_series() {
        assert!(eval_sparkline_heights(&[]).is_empty());

        let series = [
            None,
            Some(0),
            Some(250),
            Some(-300),
            Some(10_000),
            Some(-10_000),
        ];
        let heights = eval_sparkline_heights(&series);
        assert_eq!(heights.len(), series.len());
        for (&cp, &h) in series.iter().zip(heights.iter()) {
            assert!((0.0..=1.0).contains(&h));
            assert_eq!(h, eval_white_ratio(cp));
        }
    }

    fn assert_path_coords_in_bounds(path: &str) {
        assert!(!path.is_empty(), "expected non-empty SVG path");
        for token in path.split_whitespace() {
            if matches!(token, "M" | "L" | "Z") {
                continue;
            }
            let Ok(coord) = token.parse::<f32>() else {
                panic!("non-numeric coordinate token in SVG path: {token}");
            };
            assert!(
                (0.0..=800.0).contains(&coord),
                "coordinate out of viewbox bounds: {coord} in path: {path}"
            );
        }
    }

    #[test]
    fn knight_l_arrow_svg_all_eight_offsets_and_corners() {
        let d4 = square_name_to_index("d4").unwrap_or(-1);
        let d4_targets = ["c6", "e6", "f5", "f3", "e2", "c2", "b3", "b5"];
        for target_name in d4_targets {
            let to = square_name_to_index(target_name).unwrap_or(-1);
            for flipped in [false, true] {
                let path = knight_l_arrow_svg(d4, to, flipped);
                assert!(path.starts_with("M "), "missing M for d4->{target_name}");
                assert!(path.ends_with(" Z"), "missing Z for d4->{target_name}");
                assert!(
                    path.matches(" L ").count() >= 8,
                    "expected >= 8 L segments for L-arrow d4->{target_name}, got: {path}"
                );
                assert_path_coords_in_bounds(&path);
            }
        }

        // Corner & edge knight jumps both flipped and unflipped.
        let corner_jumps = [
            ("b1", "a3"),
            ("g1", "h3"),
            ("a8", "c7"),
            ("a8", "b6"),
            ("h8", "f7"),
            ("h8", "g6"),
            ("a1", "b3"),
            ("a1", "c2"),
            ("h1", "g3"),
            ("h1", "f2"),
        ];
        for (from_name, to_name) in corner_jumps {
            let from = square_name_to_index(from_name).unwrap_or(-1);
            let to = square_name_to_index(to_name).unwrap_or(-1);
            for flipped in [false, true] {
                let path = knight_l_arrow_svg(from, to, flipped);
                assert!(path.starts_with("M "));
                assert!(path.ends_with(" Z"));
                assert!(path.matches(" L ").count() >= 8);
                assert_path_coords_in_bounds(&path);
            }
        }

        // Non-knight offsets fall back to straight arrow; invalid indices return empty.
        assert_eq!(
            knight_l_arrow_svg(52, 36, false),
            arrow_svg_commands(52, 36, false)
        );
        assert_eq!(knight_l_arrow_svg(-1, 36, false), "");
        assert_eq!(knight_l_arrow_svg(52, 52, true), "");
    }

    #[test]
    fn piece_shaped_arrow_svg_castling_double_arrow() {
        let white_castle = parse_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
        for uci in ["e1g1", "e1c1"] {
            for flipped in [false, true] {
                let path = piece_shaped_arrow_svg(&white_castle, uci, flipped);
                assert_eq!(
                    path.matches("M ").count(),
                    2,
                    "expected 2 subpaths for {uci}"
                );
                assert_eq!(
                    path.matches(" Z").count(),
                    2,
                    "expected 2 closed subpaths for {uci}"
                );
                assert!(path.starts_with("M "));
                assert!(path.ends_with(" Z"));
                assert_path_coords_in_bounds(&path);
            }
        }

        let black_castle = parse_fen("r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1");
        for uci in ["e8g8", "e8c8"] {
            for flipped in [false, true] {
                let path = piece_shaped_arrow_svg(&black_castle, uci, flipped);
                assert_eq!(
                    path.matches("M ").count(),
                    2,
                    "expected 2 subpaths for {uci}"
                );
                assert_eq!(
                    path.matches(" Z").count(),
                    2,
                    "expected 2 closed subpaths for {uci}"
                );
                assert!(path.starts_with("M "));
                assert!(path.ends_with(" Z"));
                assert_path_coords_in_bounds(&path);
            }
        }
    }

    #[test]
    fn piece_shaped_arrow_svg_knight_and_straight_and_fallback() {
        let start = Chess::default();
        // Knight move uses L-arrow.
        let nf3 = piece_shaped_arrow_svg(&start, "g1f3", false);
        assert_eq!(nf3, knight_l_arrow_svg(62, 45, false));
        assert!(nf3.matches(" L ").count() >= 8);

        // Pawn move uses standard straight arrow.
        let e4 = piece_shaped_arrow_svg(&start, "e2e4", false);
        assert_eq!(e4, arrow_svg_commands(52, 36, false));
        assert_eq!(e4.matches(" L ").count(), 6);

        // Bishop & Rook straight moves use standard straight arrow.
        let open_pos = parse_fen("4k3/8/8/8/8/8/8/R1B1K3 w - - 0 1");
        let rook_move = piece_shaped_arrow_svg(&open_pos, "a1a7", false);
        assert_eq!(rook_move, arrow_svg_commands(56, 8, false));
        let bishop_move = piece_shaped_arrow_svg(&open_pos, "c1g5", true);
        assert_eq!(bishop_move, arrow_svg_commands(58, 30, true));

        // Illegal move on position falls back to smart arrow via uci_to_indices:
        // non-knight offset draws straight arrow, while knight-jump offset still draws L-arrow.
        let illegal_fallback = piece_shaped_arrow_svg(&start, "a1h8", false);
        assert_eq!(illegal_fallback, arrow_svg_commands(56, 7, false));
        let illegal_knight_fallback = piece_shaped_arrow_svg(&start, "a1b3", false);
        assert_eq!(illegal_knight_fallback, knight_l_arrow_svg(56, 41, false));
        assert!(illegal_knight_fallback.matches(" L ").count() >= 8);

        // Unparseable garbage returns empty string.
        assert_eq!(piece_shaped_arrow_svg(&start, "invalid", false), "");
    }

    #[test]
    fn smart_arrow_svg_distinguishes_knight_jumps_and_straight_moves() {
        let d4 = square_name_to_index("d4").unwrap_or(-1);
        for knight_target in ["c6", "e6", "f5", "f3", "e2", "c2", "b3", "b5"] {
            let to = square_name_to_index(knight_target).unwrap_or(-1);
            for flipped in [false, true] {
                let path = smart_arrow_svg(d4, to, flipped);
                assert_eq!(path, knight_l_arrow_svg(d4, to, flipped));
                assert!(
                    path.matches(" L ").count() >= 8,
                    "expected L-arrow for knight offset d4->{knight_target}"
                );
                assert_path_coords_in_bounds(&path);
            }
        }

        for non_knight_target in ["d6", "f6", "h4", "a1", "e5"] {
            let to = square_name_to_index(non_knight_target).unwrap_or(-1);
            for flipped in [false, true] {
                let path = smart_arrow_svg(d4, to, flipped);
                assert_eq!(path, arrow_svg_commands(d4, to, flipped));
                assert_eq!(
                    path.matches(" L ").count(),
                    6,
                    "expected straight arrow for non-knight offset d4->{non_knight_target}"
                );
                assert_path_coords_in_bounds(&path);
            }
        }

        assert_eq!(smart_arrow_svg(-1, 36, false), "");
        assert_eq!(smart_arrow_svg(36, 64, false), "");
        assert_eq!(smart_arrow_svg(36, 36, true), "");
    }

    #[test]
    fn games_count_text_abbreviates() {
        assert_eq!(games_count_text(0), "0");
        assert_eq!(games_count_text(812), "812");
        assert_eq!(games_count_text(34_500), "34.5k");
        assert_eq!(games_count_text(1_200_000), "1.2M");
        assert_eq!(games_count_text(-3), "0");
    }

    #[test]
    fn eval_graph_area_and_line_svg_stay_in_bounds() {
        assert_eq!(eval_graph_area_svg(&[]), "");
        assert_eq!(eval_graph_line_svg(&[]), "");

        let single_area = eval_graph_area_svg(&[Some(0)]);
        assert!(single_area.starts_with("M 0.0 100.0"));
        assert!(single_area.ends_with("L 1000.0 100.0 Z"));

        let series = [Some(0), Some(180), Some(-250), Some(10_000), Some(-10_000)];
        let area = eval_graph_area_svg(&series);
        let line = eval_graph_line_svg(&series);
        assert!(area.starts_with("M 0.0 100.0"));
        assert!(area.ends_with("L 1000.0 100.0 Z"));
        assert!(line.starts_with("M 0.0 "));
        assert!(line.contains(" L 1000.0 "));
        for path in [area, line] {
            let mut expect_x = true;
            for tok in path.split_whitespace() {
                if matches!(tok, "M" | "L" | "Z") {
                    continue;
                }
                let Ok(val) = tok.parse::<f32>() else {
                    panic!("invalid number token: {tok}");
                };
                if expect_x {
                    assert!((0.0..=1000.0).contains(&val), "x out of bounds: {val}");
                } else {
                    assert!((0.0..=100.0).contains(&val), "y out of bounds: {val}");
                }
                expect_x = !expect_x;
            }
        }
    }

    #[test]
    fn captured_material_tracks_captures_order_advantage_and_promotions() {
        // Starting position (both full FEN and placement-only FEN): no captures, equal material
        let start =
            captured_material_from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1");
        assert!(start.by_white.is_empty());
        assert!(start.by_black.is_empty());
        assert_eq!(start.white_adv_text, "");
        assert_eq!(start.black_adv_text, "");

        let start_short = captured_material_from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR");
        assert_eq!(start_short, start);

        // White captured Black's queen and two pawns; Black captured White's knight -> net +8 White
        let cap =
            captured_material_from_fen("rnb1kbnr/pp1ppp1p/8/8/8/8/PPPPPPPP/R1BQKBNR w KQkq - 0 1");
        assert_eq!(cap.by_white, vec!["q", "p", "p"]);
        assert_eq!(cap.by_black, vec!["N"]);
        assert_eq!(cap.white_adv_text, "+8");
        assert_eq!(cap.black_adv_text, "");

        // White promotes a pawn to a 2nd Queen (7 pawns, 2 queens) vs intact Black:
        // Black must NOT show a phantom captured White pawn, and White has +8 material advantage.
        let promo = captured_material_from_fen(
            "rnbqkbnr/pppppppp/8/8/4Q3/8/PPPPPPP1/RNBQKBNR b KQkq - 0 1",
        );
        assert!(promo.by_white.is_empty());
        assert!(promo.by_black.is_empty());
        assert_eq!(promo.white_adv_text, "+8");
        assert_eq!(promo.black_adv_text, "");

        // Invalid FEN fails gracefully without panicking
        let bad = captured_material_from_fen("not-a-valid-fen");
        assert_eq!(bad, CapturedMaterial::default());
    }
}
