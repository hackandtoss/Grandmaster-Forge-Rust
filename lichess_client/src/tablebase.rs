//! Public Lichess tablebase endpoint (no token). Returns the raw JSON body so callers can
//! cache it verbatim and parse with `forge_core::tablebase`.

use crate::LichessClient;

impl LichessClient {
    /// `GET https://tablebase.lichess.ovh/standard?fen=...`. Never sends the user's token
    /// to this third-party host. A 429 is reported with the `429` marker so callers back off.
    pub async fn tablebase_standard(&self, fen: &str) -> Result<String, String> {
        let url = format!(
            "https://tablebase.lichess.ovh/standard?fen={}",
            fen.trim().replace(' ', "_")
        );
        let resp = self
            .http
            .get(&url)
            .timeout(std::time::Duration::from_secs(6))
            .send()
            .await
            .map_err(|e| format!("tablebase request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::format_http_error("Tablebase API error", &resp));
        }
        resp.text()
            .await
            .map_err(|e| format!("tablebase read error: {e}"))
    }
}
