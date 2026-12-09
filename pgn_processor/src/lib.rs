use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MistakeClass {
    Inaccuracy,
    Mistake,
    Blunder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedGame {
    pub headers: HashMap<String, String>,
    pub moves: Vec<String>,
    pub result: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MistakeEvent {
    pub ply: u32,
    pub played_move: String,
    pub centipawn_loss: i32,
    pub class: MistakeClass,
}

pub fn parse_pgn(text: &str) -> ParsedGame {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let headers = parse_headers(text);
    let (moves, result_token) = parse_san_moves_and_result(text);
    let result = headers.get("Result").cloned().or(result_token);

    ParsedGame {
        headers,
        moves,
        result,
    }
}

pub fn first_critical_mistake(moves: &[String], losses: &[i32]) -> Option<MistakeEvent> {
    let idx = losses
        .iter()
        .position(|loss| classify_centipawn_loss(*loss).is_some())?;
    let loss = *losses.get(idx)?;
    let class = classify_centipawn_loss(loss)?;
    let played_move = moves.get(idx)?.clone();

    Some(MistakeEvent {
        ply: idx as u32 + 1,
        played_move,
        centipawn_loss: loss,
        class,
    })
}

pub fn game_to_fen_and_uci(moves: &[String]) -> Result<Vec<(String, String)>, String> {
    game_to_fen_and_uci_from_fen(moves, None)
}

pub fn game_to_fen_and_uci_from_fen(
    moves: &[String],
    start_fen: Option<&str>,
) -> Result<Vec<(String, String)>, String> {
    use shakmaty::{san::San, uci::Uci, CastlingMode, Chess, EnPassantMode, Position};
    let mut pos = match start_fen {
        Some(fen_str) => {
            let parsed: shakmaty::fen::Fen = fen_str
                .parse()
                .map_err(|e| format!("invalid starting FEN '{fen_str}': {e}"))?;
            parsed
                .into_position(CastlingMode::Standard)
                .map_err(|e| format!("illegal starting FEN '{fen_str}': {e}"))?
        }
        None => Chess::default(),
    };
    let mut result = Vec::new();
    for san_str in moves {
        let fen_before =
            shakmaty::fen::Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string();
        let normalized = normalize_castling_san(san_str);
        let san: San = normalized
            .parse()
            .map_err(|e| format!("invalid SAN move '{san_str}': {e}"))?;
        let m = san
            .to_move(&pos)
            .map_err(|e| format!("illegal move '{san_str}' in pos {fen_before}: {e}"))?;
        let uci_move = Uci::from_move(&m, CastlingMode::Standard).to_string();
        pos = pos
            .play(&m)
            .map_err(|e| format!("failed to play move '{san_str}' in pos {fen_before}: {e}"))?;
        result.push((fen_before, uci_move));
    }
    Ok(result)
}

fn normalize_castling_san(san: &str) -> String {
    if let Some(rest) = san.strip_prefix("0-0-0") {
        format!("O-O-O{rest}")
    } else if let Some(rest) = san.strip_prefix("0-0") {
        format!("O-O{rest}")
    } else {
        san.to_string()
    }
}

fn clean_movetext_token(raw: &str) -> Option<String> {
    let t = raw.trim_end_matches(['?', '!']);
    if t.is_empty()
        || t.starts_with('$')
        || is_result_token(t)
        || t == "..."
        || t.eq_ignore_ascii_case("e.p.")
    {
        return None;
    }
    // Preserve spaced zero-castling (`0-0`, `0-0-0`, `0-0+`, etc.) before stripping move numbers.
    let stripped = if t.starts_with("0-0") {
        t
    } else {
        let after_digits = t.trim_start_matches(|c: char| c.is_ascii_digit());
        if after_digits.len() != t.len() {
            if after_digits.starts_with('.') {
                after_digits.trim_start_matches('.')
            } else if after_digits.is_empty() {
                return None;
            } else {
                t
            }
        } else if let Some(rest) = t.strip_prefix("...") {
            rest
        } else {
            t
        }
    };
    if stripped.is_empty()
        || stripped == "..."
        || stripped.chars().all(|c| c.is_ascii_digit() || c == '.')
    {
        return None;
    }
    Some(normalize_castling_san(stripped))
}

pub fn classify_centipawn_loss(loss: i32) -> Option<MistakeClass> {
    if loss >= 250 {
        Some(MistakeClass::Blunder)
    } else if loss >= 120 {
        Some(MistakeClass::Mistake)
    } else if loss >= 60 {
        Some(MistakeClass::Inaccuracy)
    } else {
        None
    }
}

fn unescape_pgn_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_headers(text: &str) -> HashMap<String, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut headers = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('%') {
            continue;
        }
        if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
            // Movetext has started; do not scan comments or later text for fake tags.
            break;
        }

        let body = trimmed.trim_start_matches('[').trim_end_matches(']');
        let mut split = body.splitn(2, char::is_whitespace);
        let key = split.next().unwrap_or_default().trim();
        let rest = split.next().unwrap_or_default().trim();
        let value = rest
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .map(unescape_pgn_value)
            .unwrap_or_else(|| rest.trim_matches('"').to_string());

        if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            headers.insert(key.to_string(), value);
        }
    }
    headers
}

fn strip_leading_headers(text: &str) -> &str {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut offset = 0usize;
    let bytes = text.as_bytes();
    while offset < bytes.len() {
        let Some(rest) = text.get(offset..) else {
            break;
        };
        let line_end = rest
            .find('\n')
            .map(|i| offset + i + 1)
            .unwrap_or(bytes.len());
        let trimmed = text.get(offset..line_end).unwrap_or("").trim();
        if trimmed.is_empty()
            || trimmed.starts_with(';')
            || trimmed.starts_with('%')
            || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        {
            offset = line_end;
        } else {
            break;
        }
    }
    text.get(offset..).unwrap_or("")
}

fn parse_san_moves_and_result(text: &str) -> (Vec<String>, Option<String>) {
    let movetext = strip_leading_headers(text);
    let mut body = String::with_capacity(movetext.len());
    let mut chars = movetext.chars();
    let mut variation_depth = 0usize;

    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                body.push(' ');
                for c in chars.by_ref() {
                    if c == '}' {
                        break;
                    }
                }
            }
            ';' => {
                body.push(' ');
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '(' => {
                body.push(' ');
                variation_depth += 1;
            }
            ')' => {
                body.push(' ');
                variation_depth = variation_depth.saturating_sub(1);
            }
            _ if variation_depth == 0 => {
                body.push(ch);
            }
            _ => {}
        }
    }

    let mut moves = Vec::new();
    let mut result = None;
    for raw in body.split_whitespace() {
        if is_result_token(raw) {
            if result.is_none() {
                result = Some(raw.to_string());
            }
            continue;
        }
        if let Some(san) = clean_movetext_token(raw) {
            moves.push(san);
        }
    }

    (moves, result)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkedMove {
    pub parent_fen: String,
    pub child_fen: String,
    pub uci: String,
    pub san: String,
}

/// Normalized FEN used as a repertoire-tree key (must match db_manager::normalize_fen).
pub fn position_key(pos: &shakmaty::Chess) -> String {
    use shakmaty::EnPassantMode;
    let fen = shakmaty::fen::Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string();
    let fields: Vec<&str> = fen.split_whitespace().take(4).collect();
    format!("{} 0 1", fields.join(" "))
}

/// Split a multi-game PGN on [Event headers.
pub fn split_games(text: &str) -> Vec<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut games: Vec<String> = Vec::new();
    let mut current = String::new();
    for raw_line in text.lines() {
        let line = raw_line.strip_prefix('\u{feff}').unwrap_or(raw_line);
        if line.trim_start().starts_with("[Event ") && !current.trim().is_empty() {
            games.push(std::mem::take(&mut current));
        }
        current.push_str(line);
        current.push('\n');
    }
    if !current.trim().is_empty() {
        games.push(current);
    }
    games
}

/// Walk every game and every nested variation; emit one WalkedMove per legal move.
/// Illegal moves abort only the branch they occur in.
pub fn walk_pgn_variations(text: &str) -> Result<Vec<WalkedMove>, String> {
    use shakmaty::san::San;
    use shakmaty::uci::Uci;
    use shakmaty::{CastlingMode, Chess, Position};

    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim().is_empty() {
        return Err("empty PGN input".to_string());
    }

    let mut out = Vec::new();
    for game_text in split_games(text) {
        let headers = parse_headers(&game_text);
        let movetext = strip_leading_headers(&game_text);

        let mut pos = match headers.get("FEN") {
            Some(fen_str) => match fen_str
                .parse::<shakmaty::fen::Fen>()
                .ok()
                .and_then(|f| f.into_position(CastlingMode::Standard).ok())
            {
                Some(p) => p,
                None => continue,
            },
            None => Chess::default(),
        };
        let mut prev: Option<Chess> = None;
        // Each '(' pushes (position_to_return_to, prev_at_that_point).
        let mut stack: Vec<(Chess, Option<Chess>)> = Vec::new();
        let mut dead_branch_depth: Option<usize> = None; // skip tokens after illegal move until branch closes

        let mut chars = movetext.chars().peekable();
        let mut token = String::new();
        let flush = |token: &mut String,
                     pos: &mut Chess,
                     prev: &mut Option<Chess>,
                     dead: &mut Option<usize>,
                     depth: usize,
                     out: &mut Vec<WalkedMove>| {
            if token.is_empty() {
                return;
            }
            let raw = std::mem::take(token);
            if dead.is_some() {
                return;
            }
            let Some(cleaned) = clean_movetext_token(&raw) else {
                return;
            };
            match cleaned.parse::<San>() {
                Ok(san) => match san.to_move(pos) {
                    Ok(m) => {
                        let parent = position_key(pos);
                        let uci = Uci::from_move(&m, CastlingMode::Standard).to_string();
                        let san_str = San::from_move(pos, &m).to_string();
                        let Ok(next) = pos.clone().play(&m) else {
                            *dead = Some(depth);
                            return;
                        };
                        *prev = Some(pos.clone());
                        *pos = next;
                        out.push(WalkedMove {
                            parent_fen: parent,
                            child_fen: position_key(pos),
                            uci,
                            san: san_str,
                        });
                    }
                    Err(_) => *dead = Some(depth),
                },
                Err(_) => *dead = Some(depth),
            }
        };

        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    flush(
                        &mut token,
                        &mut pos,
                        &mut prev,
                        &mut dead_branch_depth,
                        stack.len(),
                        &mut out,
                    );
                    for c in chars.by_ref() {
                        if c == '}' {
                            break;
                        }
                    }
                }
                ';' => {
                    flush(
                        &mut token,
                        &mut pos,
                        &mut prev,
                        &mut dead_branch_depth,
                        stack.len(),
                        &mut out,
                    );
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                '(' => {
                    flush(
                        &mut token,
                        &mut pos,
                        &mut prev,
                        &mut dead_branch_depth,
                        stack.len(),
                        &mut out,
                    );
                    stack.push((pos.clone(), prev.clone()));
                    if dead_branch_depth.is_none() {
                        if let Some(p) = prev.clone() {
                            pos = p; // variation replaces the last played move
                        }
                    }
                }
                ')' => {
                    flush(
                        &mut token,
                        &mut pos,
                        &mut prev,
                        &mut dead_branch_depth,
                        stack.len(),
                        &mut out,
                    );
                    if let Some((restored, restored_prev)) = stack.pop() {
                        if let Some(d) = dead_branch_depth {
                            if stack.len() < d {
                                dead_branch_depth = None;
                            }
                        }
                        pos = restored;
                        prev = restored_prev;
                    }
                }
                c if c.is_whitespace() => {
                    flush(
                        &mut token,
                        &mut pos,
                        &mut prev,
                        &mut dead_branch_depth,
                        stack.len(),
                        &mut out,
                    );
                }
                c => token.push(c),
            }
        }
        flush(
            &mut token,
            &mut pos,
            &mut prev,
            &mut dead_branch_depth,
            0,
            &mut out,
        );
    }
    Ok(out)
}

fn is_result_token(token: &str) -> bool {
    matches!(token, "1-0" | "0-1" | "1/2-1/2" | "*")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers_and_moves() {
        let pgn = r#"
[Event "Rapid"]
[Result "1-0"]

1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 1-0
"#;
        let game = parse_pgn(pgn);
        assert_eq!(game.headers.get("Event"), Some(&"Rapid".to_string()));
        assert_eq!(game.moves, vec!["e4", "e5", "Nf3", "Nc6", "Bb5", "a6"]);
        assert_eq!(game.result, Some("1-0".to_string()));
    }

    #[test]
    fn finds_first_critical_mistake() {
        let moves = vec!["e4".into(), "e5".into(), "Qh5".into()];
        let losses = vec![8, 30, 170];
        let critical = first_critical_mistake(&moves, &losses).expect("expected mistake");
        assert_eq!(critical.ply, 3);
        assert_eq!(critical.class, MistakeClass::Mistake);
    }

    #[test]
    fn converts_game_moves_to_fen_and_uci() {
        let moves = vec!["e4".to_string(), "e5".to_string(), "Nf3".to_string()];
        let fen_and_uci = game_to_fen_and_uci(&moves).unwrap();
        assert_eq!(fen_and_uci.len(), 3);
        assert_eq!(
            fen_and_uci[0].0,
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
        );
        assert_eq!(fen_and_uci[0].1, "e2e4");
        assert_eq!(fen_and_uci[1].1, "e7e5");
        assert_eq!(fen_and_uci[2].1, "g1f3");
    }

    #[test]
    fn walks_nested_variations() {
        let pgn = r#"
[Event "Repertoire"]

1. e4 e5 (1... c5 2. Nf3 (2. Nc3 Nc6) 2... d6) 2. Nf3 Nc6 1-0
"#;
        let walked = walk_pgn_variations(pgn).unwrap();
        // Mainline: e4 e5 Nf3 Nc6 = 4. Var A: c5 Nf3 d6 = 3. Var B (nested): Nc3 Nc6 = 2.
        assert_eq!(walked.len(), 9);
        let sans: Vec<&str> = walked.iter().map(|w| w.san.as_str()).collect();
        assert!(sans.contains(&"c5"));
        assert!(sans.contains(&"Nc3"));
        // The two 2.Nf3 moves come from different parents (after e5 vs after c5)
        let nf3: Vec<&WalkedMove> = walked.iter().filter(|w| w.uci == "g1f3").collect();
        assert_eq!(nf3.len(), 2);
        assert_ne!(nf3[0].parent_fen, nf3[1].parent_fen);
    }

    #[test]
    fn walks_multiple_games_and_skips_malformed() {
        let pgn = r#"
[Event "One"]

1. d4 d5 1/2-1/2

[Event "Two"]

1. e4 Qxe4 1-0

[Event "Three"]

1. c4 e5 *
"#;
        let walked = walk_pgn_variations(pgn).unwrap();
        // Game Two dies at illegal Qxe4 after emitting e4; Games One and Three emit 2 each.
        let sans: Vec<&str> = walked.iter().map(|w| w.san.as_str()).collect();
        assert!(sans.contains(&"d4"));
        assert!(sans.contains(&"c4"));
        assert_eq!(walked.len(), 5);
    }

    #[test]
    fn strips_comments_nags_and_annotations() {
        let pgn = "[Event \"X\"]\n\n1. e4! {best by test} $1 e5?? 2. Nf3 1-0";
        let walked = walk_pgn_variations(pgn).unwrap();
        assert_eq!(walked.len(), 3);
        assert_eq!(walked[0].san, "e4");
        assert_eq!(walked[1].san, "e5");
    }

    #[test]
    fn semicolon_comment_skips_only_to_end_of_line() {
        let pgn = "[Event \"X\"]\n\n1. e4 e5 ; best by test\n2. Nf3 Nc6 1-0";
        let walked = walk_pgn_variations(pgn).unwrap();
        assert_eq!(walked.len(), 4);
        assert_eq!(walked[2].san, "Nf3");
        assert_eq!(walked[3].san, "Nc6");
    }

    #[test]
    fn unspaced_move_numbers_keep_the_move() {
        let pgn = "[Event \"X\"]\n\n1.e4 e5 2.Nf3 1-0";
        let walked = walk_pgn_variations(pgn).unwrap();
        assert_eq!(walked.len(), 3);
        let sans: Vec<&str> = walked.iter().map(|w| w.san.as_str()).collect();
        assert_eq!(sans, vec!["e4", "e5", "Nf3"]);
    }

    #[test]
    fn game_to_fen_uses_legal_en_passant_matching_position_key() {
        let moves = vec!["e4".to_string(), "e5".to_string()];
        let fens = game_to_fen_and_uci(&moves).unwrap();
        // After 1. e4, no Black pawn can capture en passant, so ep square must be '-'
        assert_eq!(
            fens[1].0,
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1"
        );
    }

    #[test]
    fn parse_pgn_handles_bom_clk_comments_nags_unspaced_and_zero_castling() {
        let pgn = "\u{feff}[Event \"Open (Group A\"]\n\n1.e4! { [%clk 0:05:00]\n[%eval 0.2] } $1 ... e5?? ; line comment\n2.Nf3{no space}Nc6 3.Bc4 Bc5 4.0-0 1-0";
        let game = parse_pgn(pgn);
        assert_eq!(
            game.headers.get("Event"),
            Some(&"Open (Group A".to_string())
        );
        assert_eq!(
            game.moves,
            vec!["e4", "e5", "Nf3", "Nc6", "Bc4", "Bc5", "O-O"]
        );
        assert_eq!(game.result, Some("1-0".to_string()));

        let walked = walk_pgn_variations(pgn).unwrap();
        assert_eq!(walked.len(), 7);
        assert_eq!(walked[6].san, "O-O");
    }

    #[test]
    fn respects_custom_fen_header_in_walk_and_convert() {
        let pgn = "[Event \"Endgame\"]\n[SetUp \"1\"]\n[FEN \"6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1\"]\n\n1. Rd8# 1-0";
        let game = parse_pgn(pgn);
        assert_eq!(game.moves, vec!["Rd8#"]);
        let walked = walk_pgn_variations(pgn).unwrap();
        assert_eq!(walked.len(), 1);
        assert_eq!(walked[0].uci, "d1d8");
        let fens =
            game_to_fen_and_uci_from_fen(&game.moves, game.headers.get("FEN").map(String::as_str))
                .unwrap();
        assert_eq!(fens[0].1, "d1d8");
    }

    #[test]
    fn spaced_zero_castling_unspaced_ellipsis_and_comment_brackets() {
        let pgn = "; leading comment\n[Event \"Castle Test\"]\n[Result \"1-0\"]\n\n\
            1. e4 ...e5 { commentary\n[Result \"0-1\"]\n} 2. Nf3 Nc6 3. Bc4 Bc5 4. 0-0 d6 5. Nc3 Bd7 6. d3 Qe7 7. Be3 0-0-0 1-0";
        let game = parse_pgn(pgn);
        assert_eq!(game.result, Some("1-0".to_string()));
        assert_eq!(game.headers.get("Result"), Some(&"1-0".to_string()));
        assert!(game.moves.contains(&"O-O".to_string()));
        assert!(game.moves.contains(&"O-O-O".to_string()));
        assert_eq!(game.moves[1], "e5");
        let walked = walk_pgn_variations(pgn).unwrap();
        assert_eq!(walked.len(), 14);
        assert_eq!(walked[6].san, "O-O");
        assert_eq!(walked[13].san, "O-O-O");
    }

    #[test]
    fn split_games_handles_concatenated_boms() {
        let pgn = "\u{feff}[Event \"G1\"]\n\n1. e4 e5 *\n\u{feff}[Event \"G2\"]\n\n1. d4 d5 *\n";
        let games = split_games(pgn);
        assert_eq!(games.len(), 2);
        assert_eq!(parse_pgn(&games[1]).moves, vec!["d4", "d5"]);
    }
}
