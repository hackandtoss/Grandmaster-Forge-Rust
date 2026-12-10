//! Plain-English status text for the FSRS-scheduled Puzzle Trainer (due/new/weakness
//! reasons, session line, theme picker rows, attempt summaries) and the "record the
//! first outcome exactly once" bookkeeping. Pure: no UI, no clock.

use crate::puzzle_themes::{level_label, theme_name, themes_display, THEMES};
use crate::service::{PuzzleAttemptResult, PuzzleSchedulingStats, ScheduledPuzzle};

/// One puzzle outcome that still has to be written through
/// `ForgeService::record_puzzle_attempt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAttempt {
    pub puzzle_id: String,
    pub solved: bool,
    pub elapsed_secs: Option<u64>,
}

/// Returns the attempt to record for this outcome, or `None` if the puzzle's
/// first outcome was already taken (`recorded` is flipped on the first call).
/// `elapsed_secs` is the time since the puzzle was shown, if known.
pub fn take_attempt(
    recorded: &mut bool,
    puzzle_id: &str,
    solved: bool,
    elapsed_secs: Option<u64>,
) -> Option<PendingAttempt> {
    if *recorded {
        return None;
    }
    *recorded = true;
    Some(PendingAttempt {
        puzzle_id: puzzle_id.to_string(),
        solved,
        elapsed_secs,
    })
}

/// "12/03/26" for "2026-12-03" (anything after the date is dropped); other text as is.
pub fn short_date(d: &str) -> String {
    let b = d.as_bytes();
    let digits = |r: std::ops::Range<usize>| {
        b.get(r.clone())
            .is_some_and(|x| x.iter().all(u8::is_ascii_digit))
    };
    if b.len() >= 10
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
    {
        format!("{}/{}/{}", &d[5..7], &d[8..10], &d[2..4])
    } else {
        d.to_string()
    }
}

/// "Due review (due 12/03/26)" / "Weakness: Back rank mate, Mate in 1" / "New puzzle".
/// A "due" pick whose date is still ahead is a repeat (nothing new left to serve);
/// a new pick far from the level's target says so, since a fetch would fix it.
pub fn pick_reason_text(s: &ScheduledPuzzle, today: &str) -> String {
    match s.reason.as_str() {
        "due" => match &s.due_date {
            Some(d) if d.as_str() > today => "Repeat — nothing new left here".to_string(),
            Some(d) => format!("Due review (due {})", short_date(d)),
            None => "Due review".to_string(),
        },
        "weakness" => format!("Weakness: {}", themes_display(&s.puzzle.theme)),
        "new" if s.target_rating > 0 && (s.puzzle.difficulty - s.target_rating).abs() > 300 => {
            format!("New · closest to your level ({})", s.target_rating)
        }
        "new" => "New puzzle".to_string(),
        "review" => "From your game review".to_string(),
        other => other.to_string(),
    }
}

/// "This session: 4 of 5 solved · rating +23" (empty before the first attempt).
pub fn session_text(tried: u32, solved: u32, rating_change: i32) -> String {
    if tried == 0 {
        return String::new();
    }
    let sign = if rating_change > 0 { "+" } else { "" };
    format!("This session: {solved} of {tried} solved · rating {sign}{rating_change}")
}

/// One theme-picker row: (key, label, count, is_header).
pub type ThemeRow = (String, String, u32, bool);

/// "All themes", then every catalogue group (header + its themes with counts),
/// then any stored theme the catalogue does not know under "Other".
pub fn theme_rows(counts: &[(String, u32)], total: u32) -> Vec<ThemeRow> {
    let count = |key: &str| {
        counts
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map_or(0, |(_, n)| *n)
    };
    let mut rows: Vec<ThemeRow> = vec![(String::new(), "All themes".into(), total, false)];
    let mut group = "";
    for (key, name, g) in THEMES {
        if *g != group {
            group = g;
            rows.push((String::new(), (*g).to_string(), 0, true));
        }
        rows.push(((*key).to_string(), (*name).to_string(), count(key), false));
    }
    let others: Vec<&(String, u32)> = counts
        .iter()
        .filter(|(k, _)| !THEMES.iter().any(|(t, _, _)| t.eq_ignore_ascii_case(k)))
        .collect();
    if !others.is_empty() {
        rows.push((String::new(), "Other".into(), 0, true));
        for (k, n) in others {
            rows.push((k.clone(), theme_name(k), *n, false));
        }
    }
    rows
}

/// Picker button text: "All themes · 57" / "Fork · 12" / "Skewer · none yet".
pub fn theme_button_label(theme: &str, counts: &[(String, u32)], total: u32) -> String {
    if theme.is_empty() {
        return format!("All themes · {total}");
    }
    let n = counts
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(theme))
        .map_or(0, |(_, n)| *n);
    if n == 0 {
        format!("{} · none yet", theme_name(theme))
    } else {
        format!("{} · {n}", theme_name(theme))
    }
}

/// "Fetch 50 Fork puzzles (Harder)" / "Fetch 50 mixed puzzles (Normal)".
pub fn fetch_label(theme: &str, level: &str) -> String {
    let what = if theme.is_empty() {
        "mixed".to_string()
    } else {
        theme_name(theme)
    };
    format!("Fetch 50 {what} puzzles ({})", level_label(level))
}

/// "Due 3 · New 120 · Learning 4 · Mature 2 · next due 12/09/26".
pub fn fsrs_status_text(st: &PuzzleSchedulingStats) -> String {
    let mut out = format!(
        "Due {} · New {} · Learning {} · Mature {}",
        st.due_today, st.new_available, st.learning, st.mature
    );
    if let Some(d) = &st.next_due_date {
        out.push_str(&format!(" · next due {}", short_date(d)));
    }
    out
}

/// Replace a puzzle-solved/failed status with the rating + next-review summary.
pub fn attempt_summary(r: &PuzzleAttemptResult) -> String {
    let sign = if r.rating_delta > 0 { "+" } else { "" };
    format!(
        "Puzzle rating {} ({sign}{}) · next review {}",
        r.new_puzzle_rating,
        r.rating_delta,
        short_date(&r.next_due_date)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::PuzzleView;

    fn view(theme: &str) -> PuzzleView {
        PuzzleView {
            id: "p1".into(),
            fen: "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1".into(),
            side_to_move: "White".into(),
            theme: theme.into(),
            difficulty: 800,
            solver_moves_count: 1,
        }
    }

    fn sched(reason: &str, due: Option<&str>, theme: &str) -> ScheduledPuzzle {
        ScheduledPuzzle {
            puzzle: view(theme),
            reason: reason.into(),
            due_date: due.map(str::to_string),
            stability: None,
            reps: 0,
            target_rating: 800,
        }
    }

    #[test]
    fn pick_reason_text_covers_all_reasons() {
        let today = "2026-12-05";
        assert_eq!(
            pick_reason_text(&sched("due", Some("2026-12-03"), "x"), today),
            "Due review (due 12/03/26)"
        );
        assert_eq!(
            pick_reason_text(&sched("due", Some("2026-12-20"), "x"), today),
            "Repeat — nothing new left here"
        );
        assert_eq!(
            pick_reason_text(&sched("due", None, "x"), today),
            "Due review"
        );
        assert_eq!(
            pick_reason_text(&sched("weakness", None, "backRankMate,mateIn1"), today),
            "Weakness: Back rank mate, Mate in 1"
        );
        assert_eq!(
            pick_reason_text(&sched("new", None, "x"), today),
            "New puzzle"
        );
        let mut far = sched("new", None, "x");
        far.target_rating = 1500;
        assert_eq!(
            pick_reason_text(&far, today),
            "New · closest to your level (1500)"
        );
    }

    #[test]
    fn session_and_picker_texts() {
        assert_eq!(session_text(0, 0, 0), "");
        assert_eq!(
            session_text(5, 4, 23),
            "This session: 4 of 5 solved · rating +23"
        );
        let counts = vec![("fork".to_string(), 12), ("weirdTheme".to_string(), 1)];
        assert_eq!(theme_button_label("", &counts, 57), "All themes · 57");
        assert_eq!(theme_button_label("fork", &counts, 57), "Fork · 12");
        assert_eq!(
            theme_button_label("skewer", &counts, 57),
            "Skewer · none yet"
        );
        assert_eq!(fetch_label("", "normal"), "Fetch 50 mixed puzzles (Normal)");
        assert_eq!(
            fetch_label("fork", "harder"),
            "Fetch 50 Fork puzzles (Harder)"
        );
        let rows = theme_rows(&counts, 57);
        assert_eq!(
            rows[0],
            (String::new(), "All themes".to_string(), 57, false)
        );
        assert_eq!(rows[1], (String::new(), "Tactics".to_string(), 0, true));
        assert!(rows.contains(&("fork".to_string(), "Fork".to_string(), 12, false)));
        assert_eq!(rows.last().unwrap().0, "weirdTheme");
    }

    #[test]
    fn fsrs_status_text_formats_counts_and_optional_next_due() {
        let mut st = PuzzleSchedulingStats {
            total_puzzles: 130,
            attempted: 6,
            due_today: 3,
            new_available: 120,
            learning: 4,
            mature: 2,
            lapsed: 1,
            next_due_date: Some("2026-12-09".into()),
            puzzle_rating: 1500,
            top_motif: None,
        };
        assert_eq!(
            fsrs_status_text(&st),
            "Due 3 · New 120 · Learning 4 · Mature 2 · next due 12/09/26"
        );
        st.next_due_date = None;
        assert_eq!(
            fsrs_status_text(&st),
            "Due 3 · New 120 · Learning 4 · Mature 2"
        );
    }

    #[test]
    fn short_date_is_month_day_year() {
        assert_eq!(short_date("2026-12-03"), "12/03/26");
        assert_eq!(short_date("2026-01-09T10:00:00Z"), "01/09/26");
        assert_eq!(short_date("today"), "today");
    }

    #[test]
    fn take_attempt_yields_only_the_first_outcome() {
        let mut recorded = false;
        let first = take_attempt(&mut recorded, "p1", false, Some(12));
        assert_eq!(first.as_ref().map(|a| a.solved), Some(false));
        assert_eq!(first.and_then(|a| a.elapsed_secs), Some(12));
        assert!(take_attempt(&mut recorded, "p1", true, None).is_none());
    }

    #[test]
    fn session_and_attempt_summary_signs() {
        assert_eq!(
            session_text(2, 1, -8),
            "This session: 1 of 2 solved · rating -8"
        );
        assert_eq!(
            session_text(2, 1, 0),
            "This session: 1 of 2 solved · rating 0"
        );
        let r = PuzzleAttemptResult {
            new_puzzle_rating: 1469,
            rating_delta: -31,
            next_due_date: "2026-12-03".into(),
            puzzle_id: "p1".into(),
            rating: "again".into(),
            stability: 1.0,
            reps: 1,
        };
        assert_eq!(
            attempt_summary(&r),
            "Puzzle rating 1469 (-31) · next review 12/03/26"
        );
    }
}
