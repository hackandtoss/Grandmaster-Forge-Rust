use crate::LichessClient;
use serde::Deserialize;

#[derive(Debug, Deserialize, Clone)]
pub struct LichessGame {
    pub id: String,
    pub rated: bool,
    pub speed: String,
    pub variant: Option<String>,
    pub pgn: Option<String>,
    pub players: Players,
    #[serde(rename = "createdAt")]
    pub created_at: Option<u64>,
    pub opening: Option<Opening>,
}

impl LichessGame {
    pub fn is_standard(&self) -> bool {
        self.variant.as_deref().unwrap_or("standard") == "standard"
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct Players {
    pub white: PlayerInfo,
    pub black: PlayerInfo,
}

#[derive(Debug, Deserialize, Clone)]
pub struct PlayerInfo {
    pub user: Option<UserRef>,
    pub rating: Option<i32>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct UserRef {
    pub name: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Opening {
    pub eco: Option<String>,
    pub name: Option<String>,
}

impl LichessClient {
    pub async fn fetch_user_games(
        &self,
        username: &str,
        max: u32,
    ) -> Result<Vec<LichessGame>, String> {
        use futures_util::StreamExt;

        let trimmed_user = username.trim();
        if trimmed_user.is_empty() {
            return Err("Lichess username is empty".to_string());
        }
        let url = format!(
            "https://lichess.org/api/games/user/{}?max={}&pgnInJson=true&opening=true",
            urlencoding::encode(trimmed_user),
            max
        );

        let resp = self
            .get(&url)
            .header("Accept", "application/x-ndjson")
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(Self::format_http_error("Lichess API error", &resp));
        }

        let mut stream = resp.bytes_stream();
        let mut games = Vec::new();
        let mut raw_buf: Vec<u8> = Vec::new();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("stream error: {e}"))?;
            raw_buf.extend_from_slice(&chunk);
            parse_ndjson_lines(&mut raw_buf, false, &mut games);
        }
        parse_ndjson_lines(&mut raw_buf, true, &mut games);

        Ok(games)
    }
}

fn parse_ndjson_lines(raw_buf: &mut Vec<u8>, flush_tail: bool, games: &mut Vec<LichessGame>) {
    let mut start = 0usize;
    while let Some(rel_nl) = raw_buf
        .get(start..)
        .and_then(|slice| slice.iter().position(|&b| b == b'\n'))
    {
        let end = start + rel_nl;
        if let Some(slice) = raw_buf.get(start..end) {
            let line = String::from_utf8_lossy(slice);
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                match serde_json::from_str::<LichessGame>(trimmed) {
                    Ok(game) => games.push(game),
                    Err(e) => eprintln!("skipping malformed game JSON: {e}"),
                }
            }
        }
        start = end + 1;
    }
    if start > 0 {
        raw_buf.drain(..start);
    }
    if flush_tail && !raw_buf.is_empty() {
        let line = String::from_utf8_lossy(raw_buf);
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            match serde_json::from_str::<LichessGame>(trimmed) {
                Ok(game) => games.push(game),
                Err(e) => eprintln!("skipping malformed trailing game JSON: {e}"),
            }
        }
        raw_buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_game_json() {
        let json = r#"{"id":"abc123","rated":true,"speed":"rapid","pgn":"1. e4 e5","players":{"white":{"user":{"name":"hackandtoss"},"rating":1500},"black":{"user":{"name":"opponent"},"rating":1480}}}"#;
        let game: LichessGame = serde_json::from_str(json).expect("should parse");
        assert_eq!(game.id, "abc123");
        assert_eq!(
            game.players.white.user.as_ref().unwrap().name,
            "hackandtoss"
        );
        assert!(game.is_standard());
    }

    #[test]
    fn ndjson_handles_split_utf8_and_trailing_line_without_newline() {
        let payload = concat!(
            r#"{"id":"g1","rated":true,"speed":"rapid","variant":"standard","pgn":"1. e4","players":{"white":{"user":{"name":"Łukasz"}},"black":{"user":{"name":"opp"}}}}"#,
            "\n",
            r#"{"id":"g2","rated":true,"speed":"blitz","variant":"chess960","pgn":"1. d4","players":{"white":{"user":{"name":"a"}},"black":{"user":{"name":"b"}}}}"#
        );
        let bytes = payload.as_bytes();
        // Split right inside the two-byte UTF-8 character 'Ł'
        let split_at = payload.find('Ł').unwrap() + 1;
        let mut buf = Vec::new();
        let mut games = Vec::new();
        buf.extend_from_slice(&bytes[..split_at]);
        parse_ndjson_lines(&mut buf, false, &mut games);
        assert_eq!(games.len(), 0);
        buf.extend_from_slice(&bytes[split_at..]);
        parse_ndjson_lines(&mut buf, false, &mut games);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].players.white.user.as_ref().unwrap().name, "Łukasz");
        parse_ndjson_lines(&mut buf, true, &mut games);
        assert_eq!(games.len(), 2);
        assert!(!games[1].is_standard());
    }
}
