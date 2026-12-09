use crate::LichessClient;
use serde::Deserialize;

#[derive(Debug, Deserialize, Clone)]
pub struct ExplorerResponse {
    pub white: i64,
    pub draws: i64,
    pub black: i64,
    pub moves: Vec<ExplorerMove>,
    pub opening: Option<ExplorerOpening>,
    /// Masters explorer only: the most notable games at this position.
    #[serde(default, rename = "topGames")]
    pub top_games: Vec<ExplorerGame>,
}

/// One master game reference from the explorer (`topGames`).
#[derive(Debug, Deserialize, Clone)]
pub struct ExplorerGame {
    pub id: String,
    #[serde(default)]
    pub uci: Option<String>,
    pub winner: Option<String>,
    pub white: ExplorerGamePlayer,
    pub black: ExplorerGamePlayer,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub month: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ExplorerGamePlayer {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub rating: Option<i32>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ExplorerMove {
    pub uci: String,
    pub san: String,
    pub white: i64,
    pub draws: i64,
    pub black: i64,
    #[serde(rename = "averageRating")]
    pub average_rating: Option<i32>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ExplorerOpening {
    pub eco: Option<String>,
    pub name: Option<String>,
}

impl LichessClient {
    pub fn build_lichess_explorer_url(fen: &str, ratings: &[u32], speeds: &[&str]) -> String {
        let mut url = format!(
            "https://explorer.lichess.org/lichess?fen={}&moves=12",
            urlencoding::encode(fen)
        );
        if !ratings.is_empty() {
            let joined = ratings
                .iter()
                .map(|r| r.to_string())
                .collect::<Vec<_>>()
                .join(",");
            url.push_str(&format!("&ratings={joined}"));
        }
        if !speeds.is_empty() {
            let joined = speeds.join(",");
            url.push_str(&format!("&speeds={joined}"));
        }
        url
    }

    pub async fn explorer_masters(&self, fen: &str) -> Result<ExplorerResponse, String> {
        let url = format!(
            "https://explorer.lichess.org/masters?fen={}&moves=10",
            urlencoding::encode(fen)
        );

        // The Lichess explorer requires a bearer token (HTTP 401 otherwise);
        // explorer.lichess.org is Lichess's own host.
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(Self::format_http_error("Explorer API error", &resp));
        }

        resp.json::<ExplorerResponse>()
            .await
            .map_err(|e| format!("parse error: {e}"))
    }

    /// Query the public Lichess human-games opening explorer filtered by rating
    /// brackets (e.g., `&[1400, 1600]`) and time controls (e.g., `&["blitz", "rapid"]`).
    /// Uses a short 2-second timeout so interactive bot play never stalls offline.
    pub async fn explorer_lichess(
        &self,
        fen: &str,
        ratings: &[u32],
        speeds: &[&str],
    ) -> Result<ExplorerResponse, String> {
        let url = Self::build_lichess_explorer_url(fen, ratings, speeds);

        let resp = self
            .get(&url)
            .timeout(std::time::Duration::from_secs(2))
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(Self::format_http_error("Lichess Explorer API error", &resp));
        }

        resp.json::<ExplorerResponse>()
            .await
            .map_err(|e| format!("parse error: {e}"))
    }

    /// Rating-filtered human-games explorer with a normal (non-interactive)
    /// timeout and a configurable move count. Used by Opening Insights.
    pub async fn explorer_lichess_stats(
        &self,
        fen: &str,
        ratings: &[u32],
        speeds: &[&str],
        moves: u32,
    ) -> Result<ExplorerResponse, String> {
        let url = Self::build_lichess_explorer_url(fen, ratings, speeds)
            .replace("&moves=12", &format!("&moves={moves}&topGames=0&recentGames=0"));
        let resp = self
            .get(&url)
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error("Lichess Explorer API error", &resp));
        }
        resp.json::<ExplorerResponse>()
            .await
            .map_err(|e| format!("parse error: {e}"))
    }

    /// Masters explorer including `topGames` (players, ratings, year, result).
    pub async fn explorer_masters_games(&self, fen: &str) -> Result<ExplorerResponse, String> {
        let url = format!(
            "https://explorer.lichess.org/masters?fen={}&moves=0&topGames=15",
            urlencoding::encode(fen)
        );
        let resp = self
            .get(&url)
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error("Masters Explorer API error", &resp));
        }
        resp.json::<ExplorerResponse>()
            .await
            .map_err(|e| format!("parse error: {e}"))
    }

    /// PGN of one masters-database game.
    pub async fn explorer_master_pgn(&self, game_id: &str) -> Result<String, String> {
        let url = format!(
            "https://explorer.lichess.org/masters/pgn/{}",
            urlencoding::encode(game_id)
        );
        let resp = self
            .get(&url)
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error("Masters PGN API error", &resp));
        }
        resp.text().await.map_err(|e| format!("read error: {e}"))
    }

    /// Current ratings per speed (`blitz`, `rapid`, ...) from `/api/user/{name}`.
    pub async fn fetch_user_ratings(
        &self,
        username: &str,
    ) -> Result<Vec<(String, i32, bool)>, String> {
        let name = username.trim();
        if name.is_empty() {
            return Err("Lichess username is empty".to_string());
        }
        let url = format!("https://lichess.org/api/user/{}", urlencoding::encode(name));
        let resp = self
            .get(&url)
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error("Lichess user API error", &resp));
        }
        let v: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("parse error: {e}"))?;
        Ok(parse_user_ratings(&v))
    }
}

/// `(perf, rating, provisional)` for every perf object carrying a rating.
pub fn parse_user_ratings(v: &serde_json::Value) -> Vec<(String, i32, bool)> {
    let mut out = Vec::new();
    if let Some(perfs) = v.get("perfs").and_then(|p| p.as_object()) {
        for (name, p) in perfs {
            if let Some(r) = p.get("rating").and_then(|r| r.as_i64()) {
                let prov = p.get("prov").and_then(|b| b.as_bool()).unwrap_or(false);
                out.push((name.clone(), r as i32, prov));
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_masters_top_games() {
        let json = r#"{"white":1,"draws":0,"black":0,"moves":[],"topGames":[{"uci":"e2e4","id":"aAbqI4ey","winner":"white","white":{"name":"Carlsen, M","rating":2850},"black":{"name":"Nepo","rating":2790},"year":2021,"month":"2021-12"}]}"#;
        let resp: ExplorerResponse = serde_json::from_str(json).expect("parse");
        assert_eq!(resp.top_games.len(), 1);
        assert_eq!(resp.top_games[0].white.rating, Some(2850));
        assert_eq!(resp.top_games[0].winner.as_deref(), Some("white"));
    }

    #[test]
    fn parses_user_ratings() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"perfs":{"blitz":{"rating":1500,"prov":true},"rapid":{"rating":1462},"puzzle":{"rating":1593},"x":{"games":0}}}"#,
        )
        .expect("json");
        let r = parse_user_ratings(&v);
        assert!(r.contains(&("blitz".to_string(), 1500, true)));
        assert!(r.contains(&("rapid".to_string(), 1462, false)));
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn parses_explorer_response() {
        let json = r#"{"white":5000,"draws":2000,"black":3000,"moves":[{"uci":"e2e4","san":"e4","white":3000,"draws":1000,"black":1000,"averageRating":2600}]}"#;
        let resp: ExplorerResponse = serde_json::from_str(json).expect("should parse");
        assert_eq!(resp.moves.len(), 1);
        assert_eq!(resp.moves[0].san, "e4");
    }

    #[test]
    fn builds_lichess_rating_bracket_url() {
        let url = LichessClient::build_lichess_explorer_url(
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1",
            &[1400, 1600],
            &["blitz", "rapid", "classical"],
        );
        assert!(url.starts_with("https://explorer.lichess.org/lichess?fen="));
        assert!(url.contains("&moves=12"));
        assert!(url.contains("&ratings=1400,1600"));
        assert!(url.contains("&speeds=blitz,rapid,classical"));
    }
}
