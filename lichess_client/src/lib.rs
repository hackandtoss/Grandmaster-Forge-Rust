pub mod explorer;
pub mod games;
pub mod puzzles;
pub mod studies;
pub mod tablebase;

use std::time::Duration;

pub struct LichessClient {
    http: reqwest::Client,
    token: Option<String>,
}

impl LichessClient {
    pub fn new(token: &str) -> Self {
        let trimmed = token.trim();
        let token = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { http, token }
    }

    pub(crate) fn get(&self, url: &str) -> reqwest::RequestBuilder {
        let req = self.http.get(url);
        match &self.token {
            Some(tok) => req.header("Authorization", format!("Bearer {tok}")),
            None => req,
        }
    }

    pub(crate) fn format_http_error(prefix: &str, resp: &reqwest::Response) -> String {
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
                return format!("{prefix}: 429 Too Many Requests (Retry-After: {retry}{suffix})");
            }
            return format!("{prefix}: 429 Too Many Requests");
        }
        format!("{prefix}: {}", resp.status())
    }
}

/// One rating from a Lichess profile ("blitz", "puzzle", "storm", …).
#[derive(Debug, Clone, PartialEq)]
pub struct LichessRating {
    pub mode: String,
    pub rating: i32,
    /// Games played (runs for Storm/Racer/Streak).
    pub games: Option<u32>,
    pub provisional: bool,
    /// Rating change over the last games, when Lichess reports it.
    pub progress: Option<i32>,
}

/// Ratings from `/api/user/{user}` (`perfs`), standard modes and puzzles first.
pub fn parse_user_perfs(json: &str) -> Result<Vec<LichessRating>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("parse error: {e}"))?;
    let perfs = v
        .get("perfs")
        .and_then(|p| p.as_object())
        .ok_or("no perfs in the profile")?;
    let order = [
        "bullet",
        "blitz",
        "rapid",
        "classical",
        "correspondence",
        "puzzle",
        "storm",
        "racer",
        "streak",
    ];
    let mut out = Vec::new();
    for mode in order {
        let Some(p) = perfs.get(mode) else { continue };
        // Storm/Racer/Streak report a best score instead of a rating.
        let rating = p["rating"].as_i64().or_else(|| p["score"].as_i64());
        let Some(rating) = rating else { continue };
        let games = p["games"]
            .as_u64()
            .or_else(|| p["runs"].as_u64())
            .map(|g| g as u32);
        if games == Some(0) {
            continue;
        }
        out.push(LichessRating {
            mode: mode.to_string(),
            rating: rating as i32,
            games,
            provisional: p["prov"].as_bool().unwrap_or(false),
            progress: p["prog"].as_i64().map(|x| x as i32),
        });
    }
    Ok(out)
}

impl LichessClient {
    pub async fn fetch_user_perfs(&self, username: &str) -> Result<Vec<LichessRating>, String> {
        let user = username.trim();
        if user.is_empty() {
            return Err("Lichess username is empty".to_string());
        }
        let url = format!("https://lichess.org/api/user/{}", urlencoding::encode(user));
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error("Lichess API error", &resp));
        }
        let body = resp.text().await.map_err(|e| format!("read error: {e}"))?;
        parse_user_perfs(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omits_empty_or_whitespace_token() {
        assert!(LichessClient::new("").token.is_none());
        assert!(LichessClient::new("   \n").token.is_none());
        assert_eq!(
            LichessClient::new("  lip_abc123 \n").token.as_deref(),
            Some("lip_abc123")
        );
    }

    #[test]
    fn parses_profile_perfs() {
        let json = r#"{"id":"x","perfs":{"blitz":{"games":120,"rating":1650,"rd":60,"prog":-12},
            "bullet":{"games":0,"rating":1500,"rd":500,"prov":true},
            "puzzle":{"games":900,"rating":1900,"rd":70,"prog":15},
            "storm":{"runs":12,"score":31}}}"#;
        let r = super::parse_user_perfs(json).unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].mode, "blitz");
        assert_eq!(r[0].progress, Some(-12));
        assert_eq!(r[1].mode, "puzzle");
        assert_eq!(r[1].rating, 1900);
        assert_eq!(r[2].mode, "storm");
        assert_eq!(r[2].rating, 31);
        assert_eq!(r[2].games, Some(12));
    }
}
