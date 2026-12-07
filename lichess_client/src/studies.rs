use crate::LichessClient;

impl LichessClient {
    /// All of a user's studies as one multi-game PGN with variations.
    pub async fn fetch_studies_pgn(&self, username: &str) -> Result<String, String> {
        let trimmed_user = username.trim();
        if trimmed_user.is_empty() {
            return Err("Lichess username is empty".to_string());
        }
        let url = format!(
            "https://lichess.org/api/study/by/{}/export.pgn",
            urlencoding::encode(trimmed_user)
        );
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error("Lichess studies API error", &resp));
        }
        resp.text().await.map_err(|e| format!("read error: {e}"))
    }
}
