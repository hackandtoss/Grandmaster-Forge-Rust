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
}
