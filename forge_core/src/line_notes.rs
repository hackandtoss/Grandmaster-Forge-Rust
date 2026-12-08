//! Personal notes attached to repertoire moves: text cleanup and PGN comment helpers.

/// Longest note kept per move.
pub const MAX_NOTE_CHARS: usize = 300;

/// Collapses whitespace, drops PGN-breaking braces and caps the length.
pub fn sanitize_note(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c == '{' || c == '}' { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(MAX_NOTE_CHARS).collect()
}

/// PGN comment block for a note, e.g. `{Note: keeps the bishop pair}`; `None` when empty.
pub fn note_pgn_comment(note: &str) -> Option<String> {
    let clean = sanitize_note(note);
    (!clean.is_empty()).then(|| format!("{{Note: {clean}}}"))
}

/// Text shown in drills after a move: `Your note: ...`.
pub fn note_display(note: &str) -> Option<String> {
    let clean = sanitize_note(note);
    (!clean.is_empty()).then(|| format!("Your note: {clean}"))
}

/// Puts the note line first, ahead of existing coach text (the coach card elides long text).
pub fn prepend_note(text: &str, note: &str) -> String {
    match note_display(note) {
        Some(n) if text.trim().is_empty() => n,
        Some(n) => format!("{n}\n{}", text.trim_start()),
        None => text.to_string(),
    }
}

/// "3. Nf3" or "3... Nc6": the move number label for `san` played from `fen`.
pub fn move_number_label(fen: &str, san: &str) -> String {
    let black = fen.split_whitespace().nth(1) == Some("b");
    let number = fen
        .split_whitespace()
        .nth(5)
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or(1);
    if black {
        format!("{number}... {san}")
    } else {
        format!("{number}. {san}")
    }
}

/// Header block for a game that starts from a FEN: `[SetUp "1"]` + `[FEN "..."]`.
pub fn start_fen_headers(fen: &str) -> String {
    format!(
        "[SetUp \"1\"]\n[FEN \"{}\"]\n",
        fen.replace(['"', '\n', '\r'], "")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_braces_and_collapses_space() {
        assert_eq!(
            sanitize_note("  keep {the}\n bishop  pair "),
            "keep the bishop pair"
        );
        assert_eq!(sanitize_note("   "), "");
        assert_eq!(
            sanitize_note(&"a".repeat(500)).chars().count(),
            MAX_NOTE_CHARS
        );
    }

    #[test]
    fn pgn_comment_prefix_and_empty() {
        assert_eq!(
            note_pgn_comment("trap: Qxd5?").as_deref(),
            Some("{Note: trap: Qxd5?}")
        );
        assert_eq!(note_pgn_comment("  "), None);
    }

    #[test]
    fn display_and_append() {
        assert_eq!(note_display("plan").as_deref(), Some("Your note: plan"));
        assert_eq!(prepend_note("Good.", "plan"), "Your note: plan\nGood.");
        assert_eq!(prepend_note("", "plan"), "Your note: plan");
        assert_eq!(prepend_note("Good.", ""), "Good.");
    }

    #[test]
    fn move_labels_follow_the_side_to_move() {
        let w = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let b = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
        assert_eq!(move_number_label(w, "e4"), "1. e4");
        assert_eq!(move_number_label(b, "e5"), "1... e5");
        assert_eq!(
            move_number_label("8/8/8/8/8/8/8/K6k w - -", "Kb1"),
            "1. Kb1"
        );
    }

    #[test]
    fn start_fen_headers_are_pgn_setup_pair() {
        assert_eq!(
            start_fen_headers("8/8/8/4k3/8/3K4/8/R7 w - - 0 1"),
            "[SetUp \"1\"]\n[FEN \"8/8/8/4k3/8/3K4/8/R7 w - - 0 1\"]\n"
        );
    }
}
