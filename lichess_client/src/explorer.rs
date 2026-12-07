use crate::LichessClient;
use serde::Deserialize;

#[derive(Debug, Deserialize, Clone)]
pub struct ExplorerResponse {
    pub white: i64,
    pub draws: i64,
    pub black: i64,
    pub moves: Vec<ExplorerMove>,
    pub opening: Option<ExplorerOpening>,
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
            "https://explorer.lichess.ovh/lichess?fen={}&moves=12",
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
            "https://explorer.lichess.ovh/masters?fen={}&moves=10",
            urlencoding::encode(fen)
        );

        // Explorer is a public endpoint on explorer.lichess.ovh — never send
        // the user's personal lichess.org API token to a third-party host.
        let resp = self
            .http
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

        // Public explorer.lichess.ovh endpoint — never attach personal API tokens.
        let resp = self
            .http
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(url.starts_with("https://explorer.lichess.ovh/lichess?fen="));
        assert!(url.contains("&moves=12"));
        assert!(url.contains("&ratings=1400,1600"));
        assert!(url.contains("&speeds=blitz,rapid,classical"));
    }
}
