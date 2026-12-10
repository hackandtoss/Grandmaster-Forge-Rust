use serde::Deserialize;

pub struct ChesscomClient {
    http: reqwest::Client,
    user_agent: String,
}

#[derive(Debug, Deserialize)]
pub struct ArchivesResponse {
    pub archives: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ChesscomPlayer {
    pub username: String,
    pub rating: Option<i32>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ChesscomGame {
    pub url: Option<String>,
    pub uuid: Option<String>,
    pub pgn: Option<String>,
    pub end_time: Option<u64>,
    pub time_class: Option<String>,
    pub rules: Option<String>,
    pub white: Option<ChesscomPlayer>,
    pub black: Option<ChesscomPlayer>,
}

impl ChesscomGame {
    pub fn is_standard(&self) -> bool {
        self.rules.as_deref().unwrap_or("chess") == "chess"
    }
}

#[derive(Debug, Deserialize)]
pub struct MonthlyGamesResponse {
    pub games: Vec<ChesscomGame>,
}

/// Deterministic 64-bit FNV-1a hash (stable across Rust toolchain versions and restarts).
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Stable dedup id: non-empty uuid, else numeric tail of the game url, else a deterministic hash fallback.
pub fn game_external_id(g: &ChesscomGame) -> String {
    if let Some(u) = g.uuid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return u.to_string();
    }
    if let Some(url) = &g.url {
        let stripped = url
            .split(['?', '#'])
            .next()
            .unwrap_or(url)
            .trim_end_matches('/');
        if let Some(tail) = stripped.rsplit('/').next().filter(|s| !s.is_empty()) {
            return tail.to_string();
        }
    }
    let hash = fnv1a_64(g.pgn.as_deref().unwrap_or("").as_bytes());
    format!("anon_{}_{:016x}", g.end_time.unwrap_or(0), hash)
}

impl ChesscomClient {
    /// Chess.com's public API requires a descriptive User-Agent with contact info.
    pub fn new(user_agent: &str) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let ua = user_agent.trim();
        Self {
            http,
            user_agent: if ua.is_empty() {
                "GrandmasterForge/0.1".to_string()
            } else {
                ua.to_string()
            },
        }
    }

    fn format_http_error(resp: &reqwest::Response) -> String {
        if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            if let Some(retry) = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let suffix = if retry.chars().all(|c| c.is_ascii_digit()) {
                    "s"
                } else {
                    ""
                };
                return format!(
                    "chess.com API error: 429 Too Many Requests (Retry-After: {retry}{suffix})"
                );
            }
            return "chess.com API error: 429 Too Many Requests".to_string();
        }
        format!("chess.com API error: {}", resp.status())
    }

    pub async fn fetch_archives(&self, username: &str) -> Result<Vec<String>, String> {
        let clean_user = username.trim().to_lowercase();
        if clean_user.is_empty() {
            return Err("Chess.com username is empty".to_string());
        }
        let url = format!(
            "https://api.chess.com/pub/player/{}/games/archives",
            urlencoding::encode(&clean_user)
        );
        let resp = self
            .http
            .get(&url)
            .header("User-Agent", &self.user_agent)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error(&resp));
        }
        resp.json::<ArchivesResponse>()
            .await
            .map(|a| a.archives)
            .map_err(|e| format!("parse error: {e}"))
    }

    pub async fn fetch_month(&self, archive_url: &str) -> Result<Vec<ChesscomGame>, String> {
        if !archive_url.starts_with("https://api.chess.com/") {
            return Err(format!("unexpected Chess.com archive URL: {archive_url}"));
        }
        let resp = self
            .http
            .get(archive_url)
            .header("User-Agent", &self.user_agent)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error(&resp));
        }
        resp.json::<MonthlyGamesResponse>()
            .await
            .map(|m| m.games)
            .map_err(|e| format!("parse error: {e}"))
    }
}

/// One rating from a player's public stats ("rapid", "blitz", "puzzles", …).
#[derive(Debug, Clone, PartialEq)]
pub struct ChesscomRating {
    pub mode: String,
    pub rating: i32,
    pub best: Option<i32>,
    /// (wins, losses, draws) for game modes.
    pub record: Option<(u32, u32, u32)>,
}

/// Ratings from `/pub/player/{user}/stats`: game modes, tactics (puzzles) and Puzzle Rush.
pub fn parse_stats(json: &str) -> Result<Vec<ChesscomRating>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("parse error: {e}"))?;
    let int = |x: &serde_json::Value| x.as_i64().map(|n| n as i32);
    let mut out = Vec::new();
    for (key, mode) in [
        ("chess_bullet", "bullet"),
        ("chess_blitz", "blitz"),
        ("chess_rapid", "rapid"),
        ("chess_daily", "daily"),
        ("chess960_daily", "960 daily"),
    ] {
        let Some(m) = v.get(key) else { continue };
        let Some(rating) = int(&m["last"]["rating"]) else {
            continue;
        };
        let rec = &m["record"];
        let record = rec["win"].as_u64().map(|w| {
            (
                w as u32,
                rec["loss"].as_u64().unwrap_or(0) as u32,
                rec["draw"].as_u64().unwrap_or(0) as u32,
            )
        });
        out.push(ChesscomRating {
            mode: mode.to_string(),
            rating,
            best: int(&m["best"]["rating"]),
            record,
        });
    }
    // Chess.com reports puzzles as "tactics": highest and lowest, no current rating.
    if let Some(best) = int(&v["tactics"]["highest"]["rating"]) {
        out.push(ChesscomRating {
            mode: "puzzles".to_string(),
            rating: best,
            best: Some(best),
            record: None,
        });
    }
    if let Some(score) = int(&v["puzzle_rush"]["best"]["score"]) {
        out.push(ChesscomRating {
            mode: "puzzle rush".to_string(),
            rating: score,
            best: Some(score),
            record: None,
        });
    }
    Ok(out)
}

impl ChesscomClient {
    pub async fn fetch_stats(&self, username: &str) -> Result<Vec<ChesscomRating>, String> {
        let clean_user = username.trim().to_lowercase();
        if clean_user.is_empty() {
            return Err("Chess.com username is empty".to_string());
        }
        let url = format!(
            "https://api.chess.com/pub/player/{}/stats",
            urlencoding::encode(&clean_user)
        );
        let resp = self
            .http
            .get(&url)
            .header("User-Agent", &self.user_agent)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error(&resp));
        }
        let body = resp.text().await.map_err(|e| format!("read error: {e}"))?;
        parse_stats(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_archives_response() {
        let json = r#"{"archives":["https://api.chess.com/pub/player/x/games/2026/05","https://api.chess.com/pub/player/x/games/2026/06"]}"#;
        let a: ArchivesResponse = serde_json::from_str(json).unwrap();
        assert_eq!(a.archives.len(), 2);
        assert!(a.archives[1].ends_with("2026/06"));
    }

    #[test]
    fn parses_monthly_games_and_external_id() {
        let json = r#"{"games":[{"url":"https://www.chess.com/game/live/1234567","pgn":"[Event \"Live Chess\"]\n\n1. e4 e5 1-0","end_time":1750000000,"time_class":"rapid","uuid":"abc-def","white":{"username":"ElectricMindGames","rating":900},"black":{"username":"opp","rating":905}}]}"#;
        let m: MonthlyGamesResponse = serde_json::from_str(json).unwrap();
        assert_eq!(m.games.len(), 1);
        let g = &m.games[0];
        assert_eq!(g.white.as_ref().unwrap().username, "ElectricMindGames");
        assert_eq!(game_external_id(g), "abc-def");
        let mut no_uuid = g.clone();
        no_uuid.uuid = None;
        assert_eq!(game_external_id(&no_uuid), "1234567");
    }

    #[test]
    fn tolerates_missing_fields() {
        let json = r#"{"games":[{"end_time":1}]}"#;
        let m: MonthlyGamesResponse = serde_json::from_str(json).unwrap();
        assert!(m.games[0].pgn.is_none());
        assert!(!game_external_id(&m.games[0]).is_empty());
        assert!(m.games[0].is_standard());
    }

    #[test]
    fn external_id_handles_empty_uuid_trailing_slash_and_query_and_rules() {
        let json = r#"{"games":[{"url":"https://www.chess.com/game/live/987654/?move=0","uuid":"","rules":"chess960"}]}"#;
        let m: MonthlyGamesResponse = serde_json::from_str(json).unwrap();
        assert_eq!(game_external_id(&m.games[0]), "987654");
        assert!(!m.games[0].is_standard());
    }

    #[test]
    fn parses_player_stats() {
        let json = r#"{"chess_rapid":{"last":{"rating":905,"date":1},"best":{"rating":1010},"record":{"win":40,"loss":35,"draw":5}},
            "chess_blitz":{"last":{"rating":700}},
            "tactics":{"highest":{"rating":1800},"lowest":{"rating":400}},
            "puzzle_rush":{"best":{"total_attempts":30,"score":24}},
            "fide":0}"#;
        let r = parse_stats(json).unwrap();
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].mode, "blitz");
        assert_eq!(r[1].mode, "rapid");
        assert_eq!(r[1].rating, 905);
        assert_eq!(r[1].best, Some(1010));
        assert_eq!(r[1].record, Some((40, 35, 5)));
        assert_eq!(r[2].mode, "puzzles");
        assert_eq!(r[2].rating, 1800);
        assert_eq!(r[3].rating, 24);
    }
}
