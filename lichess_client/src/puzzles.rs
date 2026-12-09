use crate::LichessClient;
use serde::Deserialize;
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::{Chess, EnPassantMode, Position};

/// One puzzle from `GET /api/puzzle/next`. The live response carries no FEN:
/// the position to solve is reached by replaying `game.pgn` through
/// `puzzle.initialPly` — see [`puzzle_fen_from_pgn`].
#[derive(Debug, Deserialize, Clone)]
pub struct LichessPuzzle {
    pub puzzle: PuzzleData,
    pub game: PuzzleGame,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PuzzleData {
    pub id: String,
    /// UCI moves starting with the solver's move (the side to move in the
    /// derived puzzle position), alternating with scripted opponent replies.
    pub solution: Vec<String>,
    pub themes: Vec<String>,
    pub rating: i32,
    /// 0-based index of the last pre-puzzle move in `game.pgn`.
    pub initial_ply: u32,
}

#[derive(Debug, Deserialize, Clone)]
pub struct PuzzleGame {
    /// Bare space-separated SAN tokens (no move numbers, headers, or result),
    /// ending on the move that creates the puzzle position.
    pub pgn: String,
}

/// Derive the FEN of the position to solve by replaying `initial_ply + 1` SAN
/// tokens of `pgn` from the standard start. The side to move in the returned
/// FEN is the solver, matching the stored puzzle convention (FEN = position
/// to solve, `solution_uci` from the solver's side).
pub fn puzzle_fen_from_pgn(pgn: &str, initial_ply: u32) -> Result<String, String> {
    let need = initial_ply as usize + 1;
    let mut pos = Chess::default();
    let mut played = 0usize;
    for token in pgn.split_whitespace().take(need) {
        let san: San = token
            .parse()
            .map_err(|e| format!("ply {played}: bad SAN {token}: {e}"))?;
        let m = san
            .to_move(&pos)
            .map_err(|e| format!("ply {played}: illegal move {token}: {e}"))?;
        pos.play_unchecked(&m);
        played += 1;
    }
    if played < need {
        return Err(format!("PGN ends after {played} plies, need {need}"));
    }
    Ok(Fen::from_position(pos, EnPassantMode::Legal).to_string())
}

/// Response of `GET /api/puzzle/batch/{angle}`.
#[derive(Debug, Deserialize, Clone)]
pub struct PuzzleBatch {
    #[serde(default)]
    pub puzzles: Vec<LichessPuzzle>,
}

/// `https://lichess.org/api/puzzle/batch/{angle}?nb=..&difficulty=..`.
/// `angle` is a theme key or opening (`mix` when empty); `nb` is clamped to 1..=50.
pub fn puzzle_batch_url(angle: &str, difficulty: Option<&str>, nb: u32) -> String {
    let angle: String = angle
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let angle = if angle.is_empty() {
        "mix".to_string()
    } else {
        angle
    };
    let mut url = format!(
        "https://lichess.org/api/puzzle/batch/{angle}?nb={}",
        nb.clamp(1, 50)
    );
    if let Some(d) =
        difficulty.filter(|d| matches!(*d, "easiest" | "easier" | "normal" | "harder" | "hardest"))
    {
        url.push_str("&difficulty=");
        url.push_str(d);
    }
    url
}

impl LichessClient {
    /// Up to 50 puzzles for a theme and difficulty in one request. With a token,
    /// Lichess only returns puzzles the account has not seen.
    pub async fn fetch_puzzle_batch(
        &self,
        angle: &str,
        difficulty: Option<&str>,
        nb: u32,
    ) -> Result<Vec<LichessPuzzle>, String> {
        let url = puzzle_batch_url(angle, difficulty, nb);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error("Lichess API error", &resp));
        }
        let batch: PuzzleBatch = resp.json().await.map_err(|e| format!("parse error: {e}"))?;
        Ok(batch.puzzles)
    }

    pub async fn fetch_puzzle(&self) -> Result<LichessPuzzle, String> {
        let url = "https://lichess.org/api/puzzle/next";

        let resp = self
            .get(url)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(Self::format_http_error("Lichess API error", &resp));
        }

        let puzzle: LichessPuzzle = resp.json().await.map_err(|e| format!("parse error: {e}"))?;
        Ok(puzzle)
    }
}

/// One line of `GET /api/puzzle/activity` (ndjson, newest first).
#[derive(Debug, Deserialize, Clone)]
pub struct PuzzleActivityEntry {
    /// Epoch milliseconds of the attempt.
    pub date: i64,
    pub win: bool,
    pub puzzle: ActivityPuzzle,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPuzzle {
    pub id: String,
    /// Position to solve (solver to move), after Lichess's `lastMove`.
    pub fen: String,
    pub rating: i32,
    pub solution: Vec<String>,
    #[serde(default)]
    pub themes: Vec<String>,
}

/// Why a puzzle-activity request failed (the token scope is the common case).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityError {
    /// 401: no token or an invalid one.
    Unauthorized,
    /// 403: the token lacks the `puzzle:read` scope.
    MissingScope,
    /// 429: wait before retrying.
    RateLimited,
    Other(String),
}

impl std::fmt::Display for ActivityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => write!(
                f,
                "Lichess rejected the token (401). Set a valid LICHESS_API_KEY in .env."
            ),
            Self::MissingScope => write!(
                f,
                "The Lichess token lacks the puzzle:read scope. Create a new personal token with 'Read your puzzle activity' (puzzle:read) ticked and put it in LICHESS_API_KEY."
            ),
            Self::RateLimited => write!(f, "Lichess rate limit hit (429)."),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

/// `https://lichess.org/api/puzzle/activity?max=..[&before=..][&since=..]`.
pub fn puzzle_activity_url(max: u32, before: Option<i64>, since: Option<i64>) -> String {
    let mut url = format!(
        "https://lichess.org/api/puzzle/activity?max={}",
        max.clamp(1, 1000)
    );
    if let Some(b) = before {
        url.push_str(&format!("&before={b}"));
    }
    if let Some(s) = since {
        url.push_str(&format!("&since={s}"));
    }
    url
}

/// Parse an ndjson body, skipping blank or unreadable lines.
pub fn parse_activity_ndjson(body: &str) -> Vec<PuzzleActivityEntry> {
    body.lines()
        .filter_map(|l| serde_json::from_str::<PuzzleActivityEntry>(l.trim()).ok())
        .collect()
}

impl LichessClient {
    /// One page of the user's puzzle history, newest first. Needs the
    /// `puzzle:read` scope. Page with `before` = the oldest `date` received.
    pub async fn fetch_puzzle_activity(
        &self,
        max: u32,
        before: Option<i64>,
        since: Option<i64>,
    ) -> Result<Vec<PuzzleActivityEntry>, ActivityError> {
        let url = puzzle_activity_url(max, before, since);
        let resp = self
            .get(&url)
            .header("Accept", "application/x-ndjson")
            .send()
            .await
            .map_err(|e| ActivityError::Other(format!("request failed: {e}")))?;
        match resp.status() {
            s if s.is_success() => {}
            reqwest::StatusCode::UNAUTHORIZED => return Err(ActivityError::Unauthorized),
            reqwest::StatusCode::FORBIDDEN => return Err(ActivityError::MissingScope),
            reqwest::StatusCode::TOO_MANY_REQUESTS => return Err(ActivityError::RateLimited),
            _ => {
                return Err(ActivityError::Other(Self::format_http_error(
                    "Lichess API error",
                    &resp,
                )))
            }
        }
        let body = resp
            .text()
            .await
            .map_err(|e| ActivityError::Other(format!("read error: {e}")))?;
        Ok(parse_activity_ndjson(&body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::uci::Uci;
    use shakmaty::{CastlingMode, Color};

    /// Real response captured from `GET https://lichess.org/api/puzzle/next`
    /// on 2026-07-10, verbatim including the fields we do not deserialize.
    const NEXT_PUZZLE_FIXTURE: &str = r#"{"game":{"id":"6EG5pJyR","perf":{"key":"classical","name":"Classical"},"rated":true,"players":[{"name":"Pindakees","id":"pindakees","color":"white","rating":1800},{"name":"alaamir","id":"alaamir","color":"black","rating":1724}],"pgn":"d4 d5 c4 c6 Nc3 Nf6 Nf3 Bg4 e3 e6 cxd5 cxd5 Bb5+ Nbd7 h3 Bh5 O-O a6 Be2 Bb4 Bd2 O-O a3 Bxc3 bxc3 b5 Rb1 Ne4 Be1 f5 a4 f4 axb5 fxe3 fxe3 axb5 Bxb5 Bg6 Ra1 Nb6 Bd3 Qc7 Rxa8 Rxa8 Qc2 Na4 c4 Ng3 Bxg3 Qxg3 Bxg6 Qxg6 Qxg6 hxg6 Ne5 dxc4 Nxc4 Nc3 Ne5 Ne2+ Kf2 Ra2 Kf3 Nc3 Nxg6 Ra7 Kf4","clock":"15+15"},"puzzle":{"id":"1CwqP","rating":1292,"plays":24611,"solution":["a7f7","f4e5","f7f1"],"themes":["endgame","short","advantage","skewer"],"initialPly":66}}"#;

    #[test]
    fn derives_known_fen_from_scholars_mate_pgn() {
        let fen = puzzle_fen_from_pgn("e4 e5 Bc4 Nc6 Qh5 Nf6", 5).unwrap();
        assert_eq!(
            fen,
            "r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4"
        );
    }

    #[test]
    fn pgn_shorter_than_initial_ply_is_an_error() {
        let err = puzzle_fen_from_pgn("e4 e5", 5).unwrap_err();
        assert!(err.contains("need 6"), "{err}");
    }

    #[test]
    fn illegal_san_is_an_error() {
        assert!(puzzle_fen_from_pgn("e4 Ke5", 1).is_err());
        assert!(puzzle_fen_from_pgn("not_a_move", 0).is_err());
    }

    #[test]
    fn live_fixture_deserializes_and_solution_replays_from_derived_fen() {
        let parsed: LichessPuzzle = serde_json::from_str(NEXT_PUZZLE_FIXTURE).unwrap();
        assert_eq!(parsed.puzzle.id, "1CwqP");
        assert_eq!(parsed.puzzle.rating, 1292);
        assert_eq!(parsed.puzzle.initial_ply, 66);
        assert_eq!(parsed.puzzle.solution, ["a7f7", "f4e5", "f7f1"]);
        assert!(parsed.puzzle.themes.iter().any(|t| t == "skewer"));

        let fen = puzzle_fen_from_pgn(&parsed.game.pgn, parsed.puzzle.initial_ply).unwrap();
        let mut pos: Chess = fen
            .parse::<Fen>()
            .unwrap()
            .into_position(CastlingMode::Standard)
            .unwrap();
        // The solver is the side to move, and the full solution line must
        // replay legally from the derived position.
        assert_eq!(pos.turn(), Color::Black);
        for uci_str in &parsed.puzzle.solution {
            let m = uci_str
                .parse::<Uci>()
                .unwrap()
                .to_move(&pos)
                .unwrap_or_else(|e| panic!("solution move {uci_str} illegal: {e}"));
            pos.play_unchecked(&m);
        }
    }

    #[test]
    fn batch_url_sanitizes_angle_and_clamps_nb() {
        assert_eq!(
            puzzle_batch_url("fork", Some("harder"), 50),
            "https://lichess.org/api/puzzle/batch/fork?nb=50&difficulty=harder"
        );
        assert_eq!(
            puzzle_batch_url("", None, 200),
            "https://lichess.org/api/puzzle/batch/mix?nb=50"
        );
        assert_eq!(
            puzzle_batch_url("mate/../x", Some("bogus"), 0),
            "https://lichess.org/api/puzzle/batch/matex?nb=1"
        );
    }

    #[test]
    fn activity_url_and_ndjson_parse() {
        assert_eq!(
            puzzle_activity_url(500, Some(1700000000000), Some(5)),
            "https://lichess.org/api/puzzle/activity?max=500&before=1700000000000&since=5"
        );
        assert_eq!(
            puzzle_activity_url(0, None, None),
            "https://lichess.org/api/puzzle/activity?max=1"
        );
        let body = r#"{"date":1796166880580,"win":false,"puzzle":{"id":"1XuvU","rating":2187,"plays":26463,"solution":["e3h3","c4d3","h3d3"],"themes":["middlegame","short","crushing"],"fen":"r4r2/1pp2p1k/p2p3p/b2n1P2/2qP2Q1/2P1R3/P4PPP/2R4K w - - 1 1","lastMove":"f4d5"}}

not json
{"date":5,"win":true,"puzzle":{"id":"abcde","rating":900,"plays":1,"solution":["a1a2"],"themes":[],"fen":"8/8/8/8/8/8/8/K6k w - - 0 1","lastMove":"h2h1"}}
"#;
        let rows = parse_activity_ndjson(body);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].win);
        assert_eq!(rows[0].puzzle.solution.len(), 3);
        assert_eq!(rows[1].puzzle.id, "abcde");
    }

    #[test]
    fn batch_response_deserializes() {
        let json = format!(r#"{{"puzzles":[{NEXT_PUZZLE_FIXTURE}],"glicko":{{"rating":1500.0}}}}"#);
        let batch: PuzzleBatch = serde_json::from_str(&json).unwrap();
        assert_eq!(batch.puzzles.len(), 1);
        assert_eq!(batch.puzzles[0].puzzle.id, "1CwqP");
        let empty: PuzzleBatch = serde_json::from_str("{}").unwrap();
        assert!(empty.puzzles.is_empty());
    }
}
