//! Lichess tablebase (Syzygy) response parsing and move verdict text.
//!
//! Pure logic only: the HTTP request lives in `lichess_client::tablebase` and the cache in
//! `db_manager`. Responses come from `https://tablebase.lichess.ovh/standard?fen=...`.
//!
//! Perspective: the top-level `category`/`dtz`/`dtm` describe the position for the side to
//! move. Every entry in `moves` describes the position *after* that move, i.e. from the
//! opponent's point of view, so a move whose category is `loss` wins for the mover. Moves
//! arrive sorted best first.

use serde::Deserialize;
use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess};

/// Largest piece count the Lichess standard tablebase covers.
pub const MAX_TABLEBASE_PIECES: usize = 7;

/// Syzygy result class, always relative to whoever the owning value is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Wdl {
    Loss,
    BlessedLoss,
    Draw,
    CursedWin,
    Win,
}

impl Wdl {
    /// Parses the Lichess `category` string. `maybe-*` and `syzygy-*` collapse onto the
    /// plain win/loss classes; `unknown` yields `None`.
    pub fn from_category(category: &str) -> Option<Wdl> {
        match category {
            "win" | "maybe-win" | "syzygy-win" => Some(Wdl::Win),
            "cursed-win" => Some(Wdl::CursedWin),
            "draw" => Some(Wdl::Draw),
            "blessed-loss" => Some(Wdl::BlessedLoss),
            "loss" | "maybe-loss" | "syzygy-loss" => Some(Wdl::Loss),
            _ => None,
        }
    }

    /// The same result seen from the other side.
    pub fn flip(self) -> Wdl {
        match self {
            Wdl::Win => Wdl::Loss,
            Wdl::CursedWin => Wdl::BlessedLoss,
            Wdl::Draw => Wdl::Draw,
            Wdl::BlessedLoss => Wdl::CursedWin,
            Wdl::Loss => Wdl::Win,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Wdl::Win => "Win",
            Wdl::CursedWin => "Win (50-move draw)",
            Wdl::Draw => "Draw",
            Wdl::BlessedLoss => "Loss (50-move draw)",
            Wdl::Loss => "Loss",
        }
    }

    /// Lowercase noun used inside sentences ("throws away the win").
    fn noun(self) -> &'static str {
        match self {
            Wdl::Win => "win",
            Wdl::CursedWin => "cursed win",
            Wdl::Draw => "draw",
            Wdl::BlessedLoss => "blessed loss",
            Wdl::Loss => "loss",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TbMove {
    pub uci: String,
    pub san: String,
    /// Result of the position after this move, for the opponent (side to move then).
    pub wdl_after: Option<Wdl>,
    pub dtz: Option<i32>,
    pub dtm: Option<i32>,
}

impl TbMove {
    /// Result of this move from the mover's own point of view.
    pub fn wdl_for_mover(&self) -> Option<Wdl> {
        self.wdl_after.map(Wdl::flip)
    }

    /// Plies to mate for the mover (their move included), when the DTM is known.
    pub fn mate_plies(&self) -> Option<u32> {
        self.dtm.filter(|d| *d != 0).map(|d| d.unsigned_abs() + 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TbPosition {
    pub wdl: Option<Wdl>,
    pub dtz: Option<i32>,
    pub dtm: Option<i32>,
    pub checkmate: bool,
    pub stalemate: bool,
    pub insufficient_material: bool,
    pub moves: Vec<TbMove>,
}

#[derive(Deserialize)]
struct RawMove {
    uci: String,
    #[serde(default)]
    san: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    dtz: Option<i32>,
    #[serde(default)]
    dtm: Option<i32>,
}

#[derive(Deserialize)]
struct RawPosition {
    #[serde(default)]
    checkmate: bool,
    #[serde(default)]
    stalemate: bool,
    #[serde(default)]
    insufficient_material: bool,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    dtz: Option<i32>,
    #[serde(default)]
    dtm: Option<i32>,
    #[serde(default)]
    moves: Vec<RawMove>,
}

/// Parses a `/standard` response body.
pub fn parse_tablebase_json(body: &str) -> Result<TbPosition, String> {
    let raw: RawPosition =
        serde_json::from_str(body).map_err(|e| format!("tablebase parse error: {e}"))?;
    let moves = raw
        .moves
        .into_iter()
        .map(|m| TbMove {
            wdl_after: m.category.as_deref().and_then(Wdl::from_category),
            uci: m.uci,
            san: m.san,
            dtz: m.dtz,
            dtm: m.dtm,
        })
        .collect();
    Ok(TbPosition {
        wdl: raw.category.as_deref().and_then(Wdl::from_category),
        dtz: raw.dtz,
        dtm: raw.dtm,
        checkmate: raw.checkmate,
        stalemate: raw.stalemate,
        insufficient_material: raw.insufficient_material,
        moves,
    })
}

/// Number of pieces (both kings included) in the board field of a FEN.
pub fn fen_piece_count(fen: &str) -> usize {
    fen.split_whitespace()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .count()
}

/// True when the position is small enough for the Lichess tablebase and is not castling-
/// bearing (tablebases never have castling rights).
pub fn is_tablebase_eligible(fen: &str) -> bool {
    let count = fen_piece_count(fen);
    if !(2..=MAX_TABLEBASE_PIECES).contains(&count) {
        return false;
    }
    let castling = fen.split_whitespace().nth(2).unwrap_or("-");
    castling == "-"
}

/// Position-only helper for callers holding a `Chess`.
pub fn chess_is_tablebase_eligible(chess: &Chess) -> bool {
    let fen = Fen::from_position(chess.clone(), shakmaty::EnPassantMode::Legal).to_string();
    is_tablebase_eligible(&fen)
}

/// Request URL for a FEN (spaces become underscores, which the endpoint accepts).
pub fn tablebase_url(fen: &str) -> String {
    format!(
        "https://tablebase.lichess.ovh/standard?fen={}",
        fen.trim().replace(' ', "_")
    )
}

impl TbPosition {
    pub fn is_terminal(&self) -> bool {
        self.checkmate || self.stalemate || self.insufficient_material
    }

    /// Best move for the side to move (the API sorts best first).
    pub fn best_move(&self) -> Option<&TbMove> {
        self.moves.first()
    }

    pub fn find_move(&self, uci: &str) -> Option<&TbMove> {
        self.moves.iter().find(|m| m.uci == uci)
    }

    /// Result for the side to move plus its distance, e.g. "Win — mate in 12 (DTZ 23)".
    pub fn result_text(&self) -> String {
        let Some(wdl) = self.wdl else {
            return "Tablebase: result unknown".to_string();
        };
        let mut text = wdl.label().to_string();
        let mut extras = Vec::new();
        if let Some(dtm) = self.dtm.filter(|d| *d != 0) {
            let moves = dtm.unsigned_abs().div_ceil(2);
            extras.push(if dtm > 0 {
                format!("mate in {moves}")
            } else {
                format!("mated in {moves}")
            });
        }
        if let Some(dtz) = self.dtz.filter(|d| *d != 0) {
            extras.push(format!("DTZ {}", dtz.abs()));
        }
        if !extras.is_empty() {
            text.push_str(" \u{2014} ");
            text.push_str(&extras.join(", "));
        }
        text
    }
}

/// Whether the user's move kept the theoretical result or gave something away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveVerdict {
    pub kept: bool,
    pub before: Wdl,
    pub after: Wdl,
    pub text: String,
}

/// How the mover wins/draws with `m`, e.g. "wins in 23" or "draws".
fn plan_text(m: &TbMove) -> String {
    match m.wdl_for_mover() {
        Some(Wdl::Win) => match m.mate_plies() {
            Some(p) => format!("wins in {}", p.div_ceil(2)),
            None => match m.dtz.filter(|d| *d != 0) {
                Some(d) => format!("wins (DTZ {})", d.abs() + 1),
                None => "wins".to_string(),
            },
        },
        Some(Wdl::CursedWin) => "keeps the win on paper (50-move draw)".to_string(),
        Some(Wdl::Draw) => "draws".to_string(),
        Some(Wdl::BlessedLoss) => "loses only to the 50-move rule".to_string(),
        Some(Wdl::Loss) => "loses the least".to_string(),
        None => "is best".to_string(),
    }
}

/// Judges `played_uci` against the tablebase data for the position it was played from.
/// Returns `None` if either the position result or the played move is not in the data.
pub fn judge_move(before: &TbPosition, played_uci: &str) -> Option<MoveVerdict> {
    let before_wdl = before.wdl?;
    let played = before.find_move(played_uci)?;
    let after_wdl = played.wdl_for_mover()?;
    let best = before.best_move();
    let kept = after_wdl >= before_wdl;
    let text = if kept {
        let mut text = format!(
            "{} kept \u{2014} {} {}",
            before_wdl.label(),
            played.san,
            plan_text(played)
        );
        if let Some(b) = best.filter(|b| b.uci != played.uci) {
            let b_text = plan_text(b);
            if b_text != plan_text(played) {
                text.push_str(&format!("; {} {}", b.san, b_text));
            }
        }
        text.push('.');
        text
    } else {
        let mut text = format!(
            "{} \u{2014} this throws away the {}",
            after_wdl.label(),
            before_wdl.noun()
        );
        if let Some(b) = best {
            text.push_str(&format!("; {} {}", b.san, plan_text(b)));
        }
        text.push('.');
        text
    };
    Some(MoveVerdict {
        kept,
        before: before_wdl,
        after: after_wdl,
        text,
    })
}

/// How good `played_uci` was, from 0.0 to 1.0, for move accuracy in the trainer.
///
/// Throwing the result away scores 0. Keeping it scores by how direct the move was:
/// the best move's distance to mate (or DTZ) divided by the played move's, so a move
/// that wins but takes twice as long scores 0.5. Holding a draw (or losing the least
/// in a lost position) scores 1. Returns `None` when the data does not cover the move.
pub fn move_quality(before: &TbPosition, played_uci: &str) -> Option<f32> {
    let before_wdl = before.wdl?;
    let played = before.find_move(played_uci)?;
    let after_wdl = played.wdl_for_mover()?;
    if after_wdl < before_wdl {
        return Some(0.0);
    }
    if before_wdl != Wdl::Win {
        return Some(1.0);
    }
    let best = before.best_move()?;
    let distance = |m: &TbMove| {
        m.mate_plies()
            .or_else(|| m.dtz.filter(|d| *d != 0).map(|d| d.unsigned_abs() + 1))
    };
    match (distance(best), distance(played)) {
        (Some(b), Some(p)) if p > 0 => Some((b as f32 / p as f32).clamp(0.0, 1.0)),
        _ => Some(1.0),
    }
}

/// Full moves to mate for the side to move in `pos`, when it is winning and the DTM is known.
pub fn mate_in_moves(pos: &TbPosition) -> Option<u32> {
    pos.dtm.filter(|d| *d > 0).map(|d| (d as u32).div_ceil(2))
}

/// A rough engine-style score (centipawns for the side to move) so callers that gate on
/// Stockfish evaluations, like the hold-the-draw check, can use tablebase truth instead.
pub fn wdl_to_cp(wdl: Wdl) -> i32 {
    match wdl {
        Wdl::Win => 10_000,
        Wdl::Loss => -10_000,
        _ => 0,
    }
}

/// UCI of the tablebase best move, only if it is legal in `chess`.
pub fn best_legal_uci(tb: &TbPosition, chess: &Chess) -> Option<String> {
    let best = tb.best_move()?;
    let uci: Uci = best.uci.parse().ok()?;
    uci.to_move(chess).ok()?;
    Some(best.uci.clone())
}

/// Parses a FEN into a `Chess` (convenience for callers).
pub fn chess_from_fen(fen: &str) -> Option<Chess> {
    fen.parse::<Fen>()
        .ok()?
        .into_position(CastlingMode::Standard)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real response for 8/8/8/4k3/8/3K4/8/R7 w (trimmed to a few moves).
    const KRK_WIN: &str = r#"{"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":23,"precise_dtz":23,"dtm":23,"dtw":null,"dtc":null,"category":"win","moves":[{"uci":"a1e1","san":"Re1+","zeroing":false,"conversion":false,"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":-22,"precise_dtz":-22,"dtm":-22,"dtw":null,"dtc":null,"category":"loss"},{"uci":"a1a5","san":"Ra5+","zeroing":false,"conversion":false,"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":-22,"precise_dtz":-22,"dtm":-22,"dtw":null,"dtc":null,"category":"loss"},{"uci":"a1b1","san":"Rb1","zeroing":false,"conversion":false,"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":-24,"precise_dtz":-24,"dtm":-24,"dtw":null,"dtc":null,"category":"loss"},{"uci":"d3c4","san":"Kc4","zeroing":false,"conversion":false,"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":0,"precise_dtz":0,"dtm":0,"dtw":null,"dtc":null,"category":"draw"}]}"#;

    // Real response for 8/8/8/4k3/8/3K4/8/R7 b (trimmed).
    const KRK_LOSS: &str = r#"{"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":-22,"precise_dtz":-22,"dtm":-22,"dtw":null,"dtc":null,"category":"loss","moves":[{"uci":"e5f4","san":"Kf4","zeroing":false,"conversion":false,"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":21,"precise_dtz":21,"dtm":21,"dtw":null,"dtc":null,"category":"win"},{"uci":"e5d5","san":"Kd5","zeroing":false,"conversion":false,"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":21,"precise_dtz":21,"dtm":21,"dtw":null,"dtc":null,"category":"win"}]}"#;

    // Real response for 8/8/4k3/8/4K3/4P3/8/8 w (draw), trimmed.
    const KPK_DRAW: &str = r#"{"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":0,"precise_dtz":0,"dtm":0,"dtw":null,"dtc":null,"category":"draw","moves":[{"uci":"e4d3","san":"Kd3","zeroing":false,"conversion":false,"checkmate":false,"stalemate":false,"variant_win":false,"variant_loss":false,"insufficient_material":false,"dtz":0,"precise_dtz":0,"dtm":0,"dtw":null,"dtc":null,"category":"draw"}]}"#;

    #[test]
    fn move_quality_scores_by_directness() {
        let mv = |uci: &str, wdl: Wdl, dtm: i32| TbMove {
            uci: uci.into(),
            san: uci.into(),
            wdl_after: Some(wdl.flip()),
            dtz: Some(dtm),
            dtm: Some(dtm),
        };
        let pos = TbPosition {
            wdl: Some(Wdl::Win),
            dtz: Some(9),
            dtm: Some(9),
            checkmate: false,
            stalemate: false,
            insufficient_material: false,
            moves: vec![
                mv("h1h5", Wdl::Win, -8),
                mv("h1h4", Wdl::Win, -17),
                mv("h1e4", Wdl::Draw, 0),
            ],
        };
        assert_eq!(move_quality(&pos, "h1h5"), Some(1.0));
        assert_eq!(move_quality(&pos, "h1h4"), Some(0.5));
        assert_eq!(move_quality(&pos, "h1e4"), Some(0.0));
        assert_eq!(move_quality(&pos, "a1a2"), None);
        assert_eq!(mate_in_moves(&pos), Some(5));
    }

    #[test]
    fn parses_a_winning_position() {
        let tb = parse_tablebase_json(KRK_WIN).unwrap();
        assert_eq!(tb.wdl, Some(Wdl::Win));
        assert_eq!(tb.dtz, Some(23));
        assert_eq!(tb.dtm, Some(23));
        assert_eq!(tb.moves.len(), 4);
        assert_eq!(tb.best_move().unwrap().uci, "a1e1");
        assert_eq!(tb.moves[0].wdl_after, Some(Wdl::Loss));
        assert_eq!(tb.moves[0].wdl_for_mover(), Some(Wdl::Win));
        assert_eq!(tb.moves[0].mate_plies(), Some(23));
        assert!(!tb.is_terminal());
    }

    #[test]
    fn parses_losing_and_drawn_positions() {
        let loss = parse_tablebase_json(KRK_LOSS).unwrap();
        assert_eq!(loss.wdl, Some(Wdl::Loss));
        assert_eq!(loss.moves[0].wdl_for_mover(), Some(Wdl::Loss));
        let draw = parse_tablebase_json(KPK_DRAW).unwrap();
        assert_eq!(draw.wdl, Some(Wdl::Draw));
        assert_eq!(draw.moves[0].wdl_for_mover(), Some(Wdl::Draw));
    }

    #[test]
    fn parses_terminal_and_unknown_categories() {
        let mate = r#"{"checkmate":true,"stalemate":false,"insufficient_material":false,"dtz":0,"dtm":0,"category":"loss","moves":[]}"#;
        let tb = parse_tablebase_json(mate).unwrap();
        assert!(tb.checkmate && tb.is_terminal());
        assert_eq!(tb.wdl, Some(Wdl::Loss));
        assert!(tb.moves.is_empty());
        let unk = r#"{"category":"unknown","dtz":null,"dtm":null,"moves":[]}"#;
        assert_eq!(parse_tablebase_json(unk).unwrap().wdl, None);
        assert_eq!(Wdl::from_category("maybe-win"), Some(Wdl::Win));
        assert_eq!(Wdl::from_category("cursed-win"), Some(Wdl::CursedWin));
        assert_eq!(Wdl::from_category("blessed-loss"), Some(Wdl::BlessedLoss));
        assert!(parse_tablebase_json("illegal position: opposite check").is_err());
    }

    #[test]
    fn result_text_includes_distances() {
        let win = parse_tablebase_json(KRK_WIN).unwrap();
        assert_eq!(win.result_text(), "Win \u{2014} mate in 12, DTZ 23");
        let loss = parse_tablebase_json(KRK_LOSS).unwrap();
        assert_eq!(loss.result_text(), "Loss \u{2014} mated in 11, DTZ 22");
        let draw = parse_tablebase_json(KPK_DRAW).unwrap();
        assert_eq!(draw.result_text(), "Draw");
    }

    #[test]
    fn spoiling_move_is_flagged_with_the_winning_alternative() {
        let tb = parse_tablebase_json(KRK_WIN).unwrap();
        let v = judge_move(&tb, "d3c4").unwrap();
        assert!(!v.kept);
        assert_eq!(v.before, Wdl::Win);
        assert_eq!(v.after, Wdl::Draw);
        assert_eq!(
            v.text,
            "Draw \u{2014} this throws away the win; Re1+ wins in 12."
        );
    }

    #[test]
    fn keeping_move_reports_the_faster_alternative() {
        let tb = parse_tablebase_json(KRK_WIN).unwrap();
        let v = judge_move(&tb, "a1b1").unwrap();
        assert!(v.kept);
        assert_eq!(v.text, "Win kept \u{2014} Rb1 wins in 13; Re1+ wins in 12.");
        let best = judge_move(&tb, "a1e1").unwrap();
        assert!(best.kept);
        assert_eq!(best.text, "Win kept \u{2014} Re1+ wins in 12.");
    }

    #[test]
    fn defender_losing_less_is_still_keeping_the_result() {
        let tb = parse_tablebase_json(KRK_LOSS).unwrap();
        let v = judge_move(&tb, "e5d5").unwrap();
        assert!(v.kept);
        assert_eq!(v.after, Wdl::Loss);
        assert!(judge_move(&tb, "e5e6").is_none());
    }

    #[test]
    fn drawn_position_move_keeps_the_draw() {
        let tb = parse_tablebase_json(KPK_DRAW).unwrap();
        let v = judge_move(&tb, "e4d3").unwrap();
        assert!(v.kept);
        assert_eq!(v.text, "Draw kept \u{2014} Kd3 draws.");
    }

    #[test]
    fn eligibility_counts_pieces_and_rejects_castling() {
        assert_eq!(fen_piece_count("8/8/8/4k3/8/3K4/8/R7 w - - 0 1"), 3);
        assert!(is_tablebase_eligible("8/8/8/4k3/8/3K4/8/R7 w - - 0 1"));
        assert!(is_tablebase_eligible("4k3/8/8/8/8/8/PPPP4/4K3 w - - 0 1"));
        // 8 pieces: start of a rook ending with six pawns is out of range.
        assert!(!is_tablebase_eligible(
            "4k3/pppp4/8/8/8/8/PPPP4/4K3 w - - 0 1"
        ));
        assert!(!is_tablebase_eligible("r3k3/8/8/8/8/8/8/R3K3 w Qq - 0 1"));
    }

    #[test]
    fn url_uses_underscores_for_spaces() {
        assert_eq!(
            tablebase_url("8/8/8/4k3/8/3K4/8/R7 w - - 0 1"),
            "https://tablebase.lichess.ovh/standard?fen=8/8/8/4k3/8/3K4/8/R7_w_-_-_0_1"
        );
    }

    #[test]
    fn best_legal_uci_requires_a_legal_move() {
        let tb = parse_tablebase_json(KRK_WIN).unwrap();
        let chess = chess_from_fen("8/8/8/4k3/8/3K4/8/R7 w - - 0 1").unwrap();
        assert_eq!(best_legal_uci(&tb, &chess).as_deref(), Some("a1e1"));
        let other = chess_from_fen("8/8/8/4k3/8/3K4/8/7R w - - 0 1").unwrap();
        assert_eq!(best_legal_uci(&tb, &other), None);
        assert!(chess_is_tablebase_eligible(&chess));
        assert_eq!(wdl_to_cp(Wdl::Win), 10_000);
        assert_eq!(wdl_to_cp(Wdl::CursedWin), 0);
    }
}
