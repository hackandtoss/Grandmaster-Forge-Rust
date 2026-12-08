//! Repertoire course catalog: grouping/ordering, recency labels, course art,
//! signature mini-board positions and display names for course lines.
//! Everything here is display-only; nothing is written to course tables.

use crate::util::fen_to_pieces;
use crate::{CourseDetailEntry, OpeningLineEntry};
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, Utc};
use db_manager::{
    CourseDetailRow, CourseLearningSummary, CourseLineMoves, CourseProgress, CourseRecord,
    LineProgress, SqliteStore,
};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

pub const SETTING_LAST_COURSE: &str = "last_course_id";
pub const SETTING_COURSE_SORT: &str = "course_sort";

/// Avatar ids that ship as `app/ui/avatars/<id>.svg`.
pub const AVATAR_IDS: &[&str] = &[
    "aria_stafford",
    "barnaby_weird",
    "baron_vienna",
    "bram_blackmar",
    "cedric_fork",
    "chef_fried_liver",
    "clara_club",
    "custom_engine",
    "dr_trompowsky",
    "duchess_pawns",
    "elena_kid",
    "gareth_skewer",
    "gm_capablanca",
    "gm_carlsen",
    "gm_fischer",
    "gm_kasparov",
    "gm_tal",
    "greta_scholar",
    "headless_horseman",
    "inspector_caro",
    "ivy_opposition",
    "lyra_bishop",
    "marco_london",
    "merry_and_pippin",
    "nadia_benko",
    "otto_rookie",
    "pip_the_squire",
    "sentinel_backrank",
    "sgt_icbm",
    "sir_knights",
    "toby_wayward",
    "tomas_ladder",
    "valkyrie_scandi",
    "viktor_danish",
    "warden_rook",
    "zara_englund",
    "zorp_alien",
];

pub fn is_valid_sort(s: &str) -> bool {
    matches!(s, "recent" | "oldest" | "name" | "due")
}

// ---------------------------------------------------------------- activity

/// Parse an ISO-8601-ish timestamp (RFC 3339, `YYYY-MM-DD HH:MM:SS`, or a bare date) to UTC.
pub fn parse_activity(ts: &str) -> Option<DateTime<Utc>> {
    let ts = ts.trim();
    if ts.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(ts, fmt) {
            return Some(n.and_utc());
        }
    }
    NaiveDate::parse_from_str(ts.get(..10)?, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|n| n.and_utc())
}

/// "Today", "Yesterday", "N days ago", "N weeks ago", else a short date.
pub fn activity_label(activity: NaiveDate, today: NaiveDate) -> String {
    let days = (today - activity).num_days();
    match days {
        d if d <= 0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        2..=6 => format!("{days} days ago"),
        7..=29 => {
            let w = days / 7;
            if w == 1 {
                "1 week ago".to_string()
            } else {
                format!("{w} weeks ago")
            }
        }
        _ => {
            let m = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ][activity.month0() as usize];
            if activity.year() == today.year() {
                format!("{m} {}", activity.day())
            } else {
                format!("{m} {}, {}", activity.day(), activity.year())
            }
        }
    }
}

/// Label for a raw timestamp string ("" when unknown), using local calendar days.
pub fn activity_label_for(ts: Option<&str>, today: NaiveDate) -> String {
    ts.and_then(parse_activity)
        .map(|dt| activity_label(dt.with_timezone(&Local).date_naive(), today))
        .unwrap_or_default()
}

// ---------------------------------------------------------------- ordering

#[derive(Debug, Clone)]
pub struct SortRow {
    pub name: String,
    pub started: bool,
    pub is_current: bool,
    pub ts: Option<i64>,
    pub due: u32,
}

/// Current first, then started (by `sort`), then not-started A-Z. Groups stay contiguous.
pub fn compare_rows(a: &SortRow, b: &SortRow, sort: &str) -> Ordering {
    let name = |x: &SortRow| x.name.to_lowercase();
    b.is_current
        .cmp(&a.is_current)
        .then(b.started.cmp(&a.started))
        .then_with(|| {
            if !a.started {
                return Ordering::Equal;
            }
            match sort {
                "oldest" => a.ts.cmp(&b.ts),
                "name" => Ordering::Equal,
                "due" => b.due.cmp(&a.due).then(b.ts.cmp(&a.ts)),
                _ => b.ts.cmp(&a.ts),
            }
        })
        .then_with(|| name(a).cmp(&name(b)))
}

/// Current = remembered course if it still exists and is started, else most recent activity.
pub fn pick_current(
    last_course: Option<&str>,
    started: &HashMap<String, Option<i64>>,
) -> Option<String> {
    if let Some(id) = last_course {
        if started.contains_key(id) {
            return Some(id.to_string());
        }
    }
    started
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(id, _)| id.clone())
}

// ---------------------------------------------------------------- art

fn norm(s: &str) -> String {
    let mapped: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect();
    format!(
        " {} ",
        mapped.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

/// Auto avatar for a course, derived from persona data. "" when nothing clearly fits.
pub fn auto_avatar(course_id: &str, title: &str) -> &'static str {
    use forge_core::personas::{all_personas, BotCategory};
    let personas = all_personas();
    let id_lc = course_id.to_lowercase();
    // 1) The course is one of the persona's top two preferred courses.
    let mut best: Option<(usize, usize, &'static str)> = None;
    for (pi, p) in personas.iter().enumerate() {
        if !AVATAR_IDS.contains(&p.id) {
            continue;
        }
        if let Some(rank) = p
            .preferred_course_ids
            .iter()
            .position(|c| c.eq_ignore_ascii_case(&id_lc))
        {
            if rank <= 1 && best.is_none_or(|(r, i, _)| (rank, pi) < (r, i)) {
                best = Some((rank, pi, p.id));
            }
        }
    }
    if let Some((_, _, id)) = best {
        return id;
    }
    // 2) Title mentions the persona's headline opening (first phrase of opening_tag).
    let t = norm(title);
    for p in personas {
        if !AVATAR_IDS.contains(&p.id)
            || !matches!(
                p.category,
                BotCategory::Club | BotCategory::GambitsAndTraps | BotCategory::Beginner
            )
        {
            continue;
        }
        let phrase = p.opening_tag.split(['&', ',']).next().unwrap_or("");
        let ph = norm(phrase);
        if ph.trim().len() < 5 {
            continue;
        }
        let tt = t.trim();
        if t.contains(&ph) || (tt.len() >= 5 && ph.trim_start().starts_with(tt)) {
            return p.id;
        }
    }
    ""
}

/// User override (`course_avatar:<id>`) else auto mapping.
pub fn course_avatar(db: &SqliteStore, course: &CourseRecord) -> String {
    if let Ok(Some(v)) = db.get_setting(&format!("course_avatar:{}", course.id)) {
        if AVATAR_IDS.contains(&v.as_str()) {
            return v;
        }
    }
    auto_avatar(&course.id, &course.title).to_string()
}

// ---------------------------------------------------------------- signature

/// Position after the longest common SAN prefix of all lines (cap 10 plies);
/// when lines diverge at ply 1, the first line's first 6 plies.
pub fn signature_fen(lines: &[CourseLineMoves], fallback: &str) -> String {
    let with_moves: Vec<&CourseLineMoves> = lines.iter().filter(|l| !l.moves.is_empty()).collect();
    let Some(first) = with_moves.first() else {
        return fallback.to_string();
    };
    let mut common = first.moves.len().min(10);
    for l in &with_moves[1..] {
        let n = first
            .moves
            .iter()
            .zip(&l.moves)
            .take(common)
            .take_while(|(a, b)| a.san == b.san)
            .count();
        common = common.min(n);
    }
    if common == 0 {
        common = first.moves.len().min(6);
    }
    first.moves[common - 1].child_fen.clone()
}

fn sig_cache() -> &'static Mutex<HashMap<String, (u32, String)>> {
    static C: OnceLock<Mutex<HashMap<String, (u32, String)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn cached_signature(db: &SqliteStore, course: &CourseRecord, line_count: u32) -> String {
    if let Some((n, fen)) = sig_cache()
        .lock()
        .ok()
        .and_then(|c| c.get(&course.id).cloned())
    {
        if n == line_count {
            return fen;
        }
    }
    let fen = if line_count == 0 {
        course.thumbnail_fen.clone()
    } else {
        let lines = db
            .course_line_moves_for_course(&course.id, Some(10))
            .unwrap_or_default();
        signature_fen(&lines, &course.thumbnail_fen)
    };
    if let Ok(mut c) = sig_cache().lock() {
        c.insert(course.id.clone(), (line_count, fen.clone()));
    }
    fen
}

// ---------------------------------------------------------------- catalog

fn started_course_timestamps(
    courses: &[CourseRecord],
    summaries: &HashMap<String, CourseLearningSummary>,
) -> HashMap<String, Option<i64>> {
    courses
        .iter()
        .filter_map(|course| {
            let summary = summaries.get(&course.id)?;
            if summary.touched == 0 {
                return None;
            }
            let timestamp = summary
                .last_activity
                .as_deref()
                .and_then(parse_activity)
                .map(|activity| activity.timestamp());
            Some((course.id.clone(), timestamp))
        })
        .collect()
}

pub fn course_progress_text(total: i32, mastered: i32, due: i32, weak: i32) -> String {
    crate::dashboard_ctrl::course_progress_text(total, mastered, due, weak)
}

/// Build the ordered, filtered catalog list shared by both refresh paths.
pub fn build_catalog(
    db: &SqliteStore,
    courses: &[CourseRecord],
    progress_map: &HashMap<String, CourseProgress>,
    search_query: &str,
    side_filter: &str,
    sort: &str,
) -> Vec<OpeningLineEntry> {
    let sort = if is_valid_sort(sort) { sort } else { "recent" };
    let learning = db.course_learning_summaries().unwrap_or_default();
    let summary_of = |id: &str| learning.get(id).cloned().unwrap_or_default();
    let ts_of = |id: &str| {
        summary_of(id)
            .last_activity
            .as_deref()
            .and_then(parse_activity)
            .map(|d| d.timestamp())
    };
    let started = started_course_timestamps(courses, &learning);
    let last = db.get_setting(SETTING_LAST_COURSE).ok().flatten();
    let current = pick_current(last.as_deref(), &started);
    let today_text = forge_core::tree::local_now_str();
    let today = NaiveDate::parse_from_str(&today_text, "%Y-%m-%d")
        .unwrap_or_else(|_| Local::now().date_naive());
    let review_due_counts = db.course_review_due_counts(&today_text).unwrap_or_default();

    let mut rows: Vec<(SortRow, OpeningLineEntry)> = Vec::new();
    for course in courses {
        if side_filter != "All" && course.side != side_filter && course.side != "Mixed" {
            continue;
        }
        if !search_query.is_empty()
            && !course.title.to_lowercase().contains(search_query)
            && !course.tags.to_lowercase().contains(search_query)
        {
            continue;
        }
        let p = progress_map.get(&course.id).copied().unwrap_or_default();
        let learning_summary = summary_of(&course.id);
        let total = p.total_lines as i32;
        let (mastered, due, weak) = (
            p.mastered_lines as i32,
            p.due_lines as i32,
            p.weak_lines as i32,
        );
        let started_flag = started.contains_key(&course.id);
        let is_current = current.as_deref() == Some(course.id.as_str());
        let start_fen = cached_signature(db, course, p.total_lines);
        let thumb: Vec<slint::SharedString> = fen_to_pieces(&start_fen);
        let entry = OpeningLineEntry {
            id: course.id.as_str().into(),
            name: course.title.as_str().into(),
            moves: course_progress_text(total, mastered, due, weak).into(),
            confidence: if total == 0 {
                0.0
            } else {
                mastered as f32 / total as f32
            },
            start_fen: start_fen.into(),
            thumb_pieces: slint::ModelRc::from(Rc::new(slint::VecModel::from(thumb))),
            side: course.side.as_str().into(),
            source: course.source.as_str().into(),
            line_count: total,
            avatar: course_avatar(db, course).into(),
            started: started_flag,
            is_current,
            last_activity: if started_flag {
                activity_label_for(learning_summary.last_activity.as_deref(), today).into()
            } else {
                slint::SharedString::default()
            },
            due,
            mastered,
            weak,
            lessons_done: learning_summary.lessons_done as i32,
            practiced: learning_summary.practiced as i32,
            line_total: learning_summary.line_total as i32,
            review_due: review_due_counts
                .get(&course.id)
                .copied()
                .unwrap_or_default() as i32,
        };
        rows.push((
            SortRow {
                name: course.title.clone(),
                started: started_flag,
                is_current,
                ts: ts_of(&course.id),
                due: p.due_lines,
            },
            entry,
        ));
    }
    rows.sort_by(|a, b| compare_rows(&a.0, &b.0, sort));
    rows.into_iter().map(|(_, e)| e).collect()
}

// ---------------------------------------------------------------- line names

/// "Line 12: Scotch #1" -> (Some(12), "Scotch #1").
pub fn parse_line_title(title: &str) -> (Option<i32>, String) {
    let t = title.trim();
    if let Some(rest) = t.strip_prefix("Line ").or_else(|| t.strip_prefix("line ")) {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<i32>() {
            let after = rest[digits.len()..].trim_start();
            if let Some(r) = after.strip_prefix(':').or_else(|| after.strip_prefix('-')) {
                return (Some(n), r.trim().to_string());
            }
            if after.is_empty() {
                return (Some(n), String::new());
            }
        }
    }
    (None, t.to_string())
}

fn strip_move_number(tok: &str) -> &str {
    let t = tok.trim_start_matches(|c: char| c.is_ascii_digit());
    t.trim_start_matches('.')
}

fn clean_san(tok: &str) -> &str {
    strip_move_number(tok).trim_end_matches(['+', '#', '!', '?'])
}

fn is_unnamed(rest: &str, sans: &[String]) -> bool {
    let r = rest.trim();
    if r.is_empty() {
        return true;
    }
    let lc = r.to_lowercase();
    if matches!(
        lc.as_str(),
        "unnamed line" | "unnamed" | "untitled" | "line" | "untitled line"
    ) {
        return true;
    }
    let set: Vec<&str> = sans.iter().map(|s| clean_san(s)).collect();
    r.split_whitespace().all(|t| {
        let c = clean_san(t);
        c.is_empty() || set.contains(&c)
    })
}

fn parse_root(fen: &str) -> (bool, usize) {
    let mut it = fen.split_whitespace();
    let white = it.nth(1) != Some("b");
    let full = it.nth(3).and_then(|s| s.parse().ok()).unwrap_or(1);
    (white, full.max(1))
}

/// Numbered move text for `sans[from..to]` ("7.Nxe5 Bxe5", "7...Bxe5 8.Nf3").
pub fn format_moves(root_fen: &str, sans: &[String], from: usize, to: usize) -> String {
    let (white, full) = parse_root(root_fen);
    let mut out: Vec<String> = Vec::new();
    for (i, san) in sans.iter().enumerate().take(to.min(sans.len())).skip(from) {
        let white_move = white != (i % 2 == 1);
        let n = full + (i + usize::from(!white)) / 2;
        out.push(if white_move {
            format!("{n}.{san}")
        } else if out.is_empty() {
            format!("{n}...{san}")
        } else {
            san.clone()
        });
    }
    out.join(" ")
}

pub fn move_preview(root_fen: &str, sans: &[String]) -> String {
    let mut s = format_moves(root_fen, sans, 0, 10);
    if sans.len() > 10 {
        s.push_str(" …");
    }
    s
}

/// Drop the opening family ("Sicilian Defense: ") when the course title already names it,
/// so rows read "Alapin Variation" inside an "Alapin Sicilian" course instead of repeating it.
pub fn short_opening_name(name: &str, course_title: &str) -> String {
    const GENERIC: &[&str] = &[
        "game",
        "games",
        "defense",
        "defence",
        "opening",
        "attack",
        "variation",
        "gambit",
        "system",
        "line",
        "lines",
        "counter",
        "the",
        "with",
        "and",
        "accepted",
        "declined",
    ];
    let Some((family, rest)) = name.split_once(": ") else {
        return name.to_string();
    };
    let course = norm(course_title);
    let shares_word = norm(family)
        .split_whitespace()
        .any(|w| w.len() >= 4 && !GENERIC.contains(&w) && course.contains(&format!(" {w} ")));
    if shares_word && !rest.trim().is_empty() {
        rest.to_string()
    } else {
        name.to_string()
    }
}

pub struct LineDisplay {
    pub number: i32,
    pub title: String,
    pub subtitle: String,
    /// Title came from the opening-name table (not the user's own line name).
    pub generated: bool,
    /// Last two moves, e.g. "7.Nxe5 Bxe5", used to tell same-named lines apart.
    pub tail: String,
}

type NameLookup<'a> = &'a dyn Fn(&[&str]) -> Option<(&'static str, usize)>;

pub fn line_display(
    raw_title: &str,
    index: usize,
    course_title: &str,
    line: Option<&CourseLineMoves>,
    lookup: NameLookup,
) -> LineDisplay {
    let (num, rest) = parse_line_title(raw_title);
    let sans: Vec<String> = line
        .map(|l| l.moves.iter().map(|m| m.san.clone()).collect())
        .unwrap_or_default();
    let root = line.map(|l| l.root_fen.as_str()).unwrap_or("");
    let label_n = num.unwrap_or(index as i32 + 1);
    let tail = format_moves(root, &sans, sans.len().saturating_sub(2), sans.len());
    let mut generated = false;
    let title = if !is_unnamed(&rest, &sans) {
        rest
    } else {
        let refs: Vec<&str> = sans.iter().map(String::as_str).collect();
        // Keep names at least as specific as the course ("Ruy Lopez: Berlin Defense"
        // in a "Ruy Lopez" course); drop ones the course title already says.
        let named = lookup(&refs)
            .map(|(n, _)| short_opening_name(n, course_title))
            .filter(|n| {
                let (a, b) = (norm(n), norm(course_title));
                a != b && !b.contains(&a)
            });
        match named {
            Some(n) => {
                generated = true;
                n
            }
            None if sans.is_empty() => format!("Line {label_n}"),
            None => format!("Line {label_n} · {tail}"),
        }
    };
    LineDisplay {
        number: num.unwrap_or(0),
        title,
        subtitle: move_preview(root, &sans),
        generated,
        tail,
    }
}

/// Append " (2)", " (3)" to repeated names, in order.
pub fn dedup_names(names: &mut [String]) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for n in names.iter_mut() {
        let c = seen.entry(n.clone()).or_insert(0);
        *c += 1;
        if *c > 1 {
            *n = format!("{n} ({c})");
        }
    }
}

pub fn detail_entries(
    db: &SqliteStore,
    course: &CourseRecord,
    today: &str,
) -> Vec<CourseDetailEntry> {
    let rows = db.course_detail_rows(&course.id, today).unwrap_or_default();
    let lines = db
        .course_line_moves_for_course(&course.id, None)
        .unwrap_or_default();
    let progress = db.line_progress_for_course(&course.id).unwrap_or_default();
    build_detail(rows, &lines, &progress, &course.title, today, &|s| {
        forge_core::opening_names::opening_name(s)
    })
}

pub fn build_detail(
    rows: Vec<CourseDetailRow>,
    lines: &[CourseLineMoves],
    progress: &HashMap<String, LineProgress>,
    course_title: &str,
    today: &str,
    lookup: NameLookup,
) -> Vec<CourseDetailEntry> {
    let by_id: HashMap<&str, &CourseLineMoves> =
        lines.iter().map(|l| (l.line_id.as_str(), l)).collect();
    let mut displays: Vec<Option<LineDisplay>> = Vec::new();
    let mut idx = 0;
    for r in &rows {
        if r.is_chapter {
            displays.push(None);
        } else {
            displays.push(Some(line_display(
                &r.title,
                idx,
                course_title,
                by_id.get(r.id.as_str()).copied(),
                lookup,
            )));
            idx += 1;
        }
    }
    // Generated names shared by several lines get the line's last moves appended
    // ("Vienna Game: Vienna Gambit · 7.Nxe5 Bxe5") before falling back to "(2)".
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for d in displays.iter().flatten() {
        *counts.entry(d.title.as_str()).or_insert(0) += 1;
    }
    let mut names: Vec<String> = displays
        .iter()
        .flatten()
        .map(|d| {
            if d.generated && counts[d.title.as_str()] > 1 && !d.tail.is_empty() {
                format!("{} · {}", d.title, d.tail)
            } else {
                d.title.clone()
            }
        })
        .collect();
    dedup_names(&mut names);
    let mut names = names.into_iter();
    rows.into_iter()
        .zip(displays)
        .map(|(r, d)| match d {
            None => CourseDetailEntry {
                id: r.id.into(),
                title: r.title.into(),
                is_chapter: true,
                ..Default::default()
            },
            Some(d) => {
                let status = db_manager::line_status_label_on(progress.get(&r.id), today);
                let review = db_manager::line_review_text(progress.get(&r.id), today);
                CourseDetailEntry {
                    id: r.id.into(),
                    title: names.next().unwrap_or(d.title).into(),
                    meta: format!("{status} · {} moves", r.move_count).into(),
                    is_chapter: false,
                    status: status.into(),
                    move_count: r.move_count as i32,
                    subtitle: d.subtitle.into(),
                    number: d.number,
                    review: review.into(),
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_manager::CourseLineMoveRow;

    fn d(y: i32, m: u32, dd: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, dd).unwrap()
    }

    #[test]
    fn labels() {
        let now = d(2026, 12, 7);
        assert_eq!(activity_label(d(2026, 12, 7), now), "Today");
        assert_eq!(activity_label(d(2026, 12, 6), now), "Yesterday");
        assert_eq!(activity_label(d(2026, 12, 4), now), "3 days ago");
        assert_eq!(activity_label(d(2026, 11, 30), now), "1 week ago");
        assert_eq!(activity_label(d(2026, 11, 16), now), "3 weeks ago");
        assert_eq!(activity_label(d(2026, 3, 5), now), "Mar 5");
        assert_eq!(activity_label(d(2025, 3, 5), now), "Mar 5, 2025");
        assert_eq!(activity_label_for(None, now), "");
        assert!(parse_activity("2026-03-01T10:00:00Z").is_some());
        assert!(parse_activity("2026-03-01 10:00:00").is_some());
        assert!(parse_activity("garbage").is_none());
    }

    fn row(name: &str, started: bool, cur: bool, ts: Option<i64>, due: u32) -> SortRow {
        SortRow {
            name: name.into(),
            started,
            is_current: cur,
            ts,
            due,
        }
    }

    fn order(mut v: Vec<SortRow>, sort: &str) -> Vec<String> {
        v.sort_by(|a, b| compare_rows(a, b, sort));
        v.into_iter().map(|r| r.name).collect()
    }

    #[test]
    fn ordering_groups() {
        let v = || {
            vec![
                row("Zed", false, false, None, 0),
                row("Alpha", false, false, None, 0),
                row("B", true, false, Some(10), 1),
                row("C", true, false, Some(30), 5),
                row("D", true, true, Some(20), 0),
                row("A2", true, false, Some(5), 5),
            ]
        };
        assert_eq!(order(v(), "recent"), ["D", "C", "B", "A2", "Alpha", "Zed"]);
        assert_eq!(order(v(), "oldest"), ["D", "A2", "B", "C", "Alpha", "Zed"]);
        assert_eq!(order(v(), "name"), ["D", "A2", "B", "C", "Alpha", "Zed"]);
        assert_eq!(order(v(), "due"), ["D", "C", "A2", "B", "Alpha", "Zed"]);
    }

    #[test]
    fn current_pick() {
        let mut s = HashMap::new();
        s.insert("a".to_string(), Some(5));
        s.insert("b".to_string(), Some(9));
        assert_eq!(pick_current(Some("a"), &s).as_deref(), Some("a"));
        assert_eq!(pick_current(Some("gone"), &s).as_deref(), Some("b"));
        assert_eq!(pick_current(None, &HashMap::new()), None);
    }

    #[test]
    fn started_group_uses_only_touched_learning_summaries() {
        let course = |id: &str| CourseRecord {
            id: id.into(),
            title: id.into(),
            description: String::new(),
            side: "White".into(),
            source: "personal".into(),
            tags: String::new(),
            thumbnail_fen: START.into(),
        };
        let courses = vec![
            course("review-only"),
            course("untouched"),
            course("started"),
        ];
        let summaries = HashMap::from([
            (
                "review-only".to_string(),
                CourseLearningSummary {
                    touched: 0,
                    last_activity: Some("2026-12-07T10:00:00Z".into()),
                    ..Default::default()
                },
            ),
            ("untouched".to_string(), CourseLearningSummary::default()),
            (
                "started".to_string(),
                CourseLearningSummary {
                    touched: 1,
                    last_activity: Some("2026-12-06T10:00:00Z".into()),
                    ..Default::default()
                },
            ),
        ]);

        let started = started_course_timestamps(&courses, &summaries);
        assert_eq!(started.len(), 1);
        assert!(started.contains_key("started"));
        assert!(!started.contains_key("review-only"));
        assert!(!started.contains_key("untouched"));
        assert_eq!(
            pick_current(Some("review-only"), &started).as_deref(),
            Some("started")
        );
        assert_eq!(
            pick_current(Some("untouched"), &started).as_deref(),
            Some("started")
        );
    }

    fn sans(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn line(id: &str, title: &str, root: &str, v: &[&str]) -> CourseLineMoves {
        CourseLineMoves {
            line_id: id.into(),
            title: title.into(),
            root_fen: root.into(),
            moves: v
                .iter()
                .enumerate()
                .map(|(i, s)| CourseLineMoveRow {
                    san: s.to_string(),
                    child_fen: format!("{id}-{i}"),
                })
                .collect(),
        }
    }

    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    #[test]
    fn title_parsing() {
        assert_eq!(
            parse_line_title("Line 28: Scotch #1"),
            (Some(28), "Scotch #1".into())
        );
        assert_eq!(
            parse_line_title("Line 12: Unnamed Line"),
            (Some(12), "Unnamed Line".into())
        );
        assert_eq!(
            parse_line_title("Line 40: Rook on the 3rd rank! - 11...Nxc3"),
            (Some(40), "Rook on the 3rd rank! - 11...Nxc3".into())
        );
        assert_eq!(parse_line_title("Main"), (None, "Main".into()));
    }

    #[test]
    fn move_text() {
        let s = sans(&["e4", "e5", "Nf3", "Nc6"]);
        assert_eq!(format_moves(START, &s, 0, 4), "1.e4 e5 2.Nf3 Nc6");
        assert_eq!(format_moves(START, &s, 1, 3), "1...e5 2.Nf3");
        assert_eq!(format_moves(START, &s, 2, 4), "2.Nf3 Nc6");
        let black = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        assert_eq!(
            format_moves(black, &sans(&["e5", "Nf3"]), 0, 2),
            "1...e5 2.Nf3"
        );
        let long: Vec<String> = (0..12).map(|_| "Nf3".to_string()).collect();
        assert!(move_preview(START, &long).ends_with(" …"));
        assert!(!move_preview(START, &s).contains('…'));
    }

    #[test]
    fn naming_and_dedup() {
        let l = line(
            "l",
            "x",
            START,
            &["e4", "e5", "Nf3", "Nc6", "Bb5", "a6", "Ba4"],
        );
        let none = |_: &[&str]| None;
        let d1 = line_display("Line 12: Unnamed Line", 0, "Ruy", Some(&l), &none);
        assert_eq!(d1.title, "Line 12 · 3...a6 4.Ba4");
        assert_eq!(d1.number, 12);
        assert!(d1.subtitle.starts_with("1.e4 e5 2.Nf3"));
        // raw moves count as unnamed
        let d2 = line_display("Line 3: 1.e4 e5 2.Nf3", 2, "Ruy", Some(&l), &none);
        assert!(d2.title.starts_with("Line 3 · "));
        // real title kept
        let d3 = line_display("Line 28: Scotch #1", 0, "Ruy", Some(&l), &none);
        assert_eq!(d3.title, "Scotch #1");
        // opening name preferred unless redundant with course title
        let nm = |_: &[&str]| Some(("Ruy Lopez: Morphy Defense", 6usize));
        assert_eq!(
            line_display("Line 1: Unnamed Line", 0, "Italian", Some(&l), &nm).title,
            "Ruy Lopez: Morphy Defense"
        );
        // more specific than the course title is kept
        let deeper = |_: &[&str]| Some(("Ruy Lopez: Morphy Defense", 6usize));
        assert_eq!(
            line_display("Line 1: Unnamed Line", 0, "Ruy Lopez", Some(&l), &deeper).title,
            "Morphy Defense"
        );
        // family already named by the course is trimmed
        assert_eq!(
            short_opening_name("Sicilian Defense: Alapin Variation", "Alapin Sicilian"),
            "Alapin Variation"
        );
        assert_eq!(
            short_opening_name(
                "King's Gambit Accepted: Kieseritzky Gambit",
                "King's Gambit"
            ),
            "Kieseritzky Gambit"
        );
        assert_eq!(
            short_opening_name("Italian Game: Two Knights Defense", "Traxler Counterattack"),
            "Italian Game: Two Knights Defense"
        );
        let same = |_: &[&str]| Some(("Italian Game", 5usize));
        assert!(
            line_display("Line 1: Unnamed Line", 0, "Italian Game", Some(&l), &same)
                .title
                .starts_with("Line 1 · ")
        );
        let mut n = sans(&["A", "B", "A", "A"]);
        dedup_names(&mut n);
        assert_eq!(n, ["A", "B", "A (2)", "A (3)"]);
    }

    #[test]
    fn detail_status_and_review_mapping_uses_today() {
        let practiced = LineProgress {
            line_id: "line".into(),
            lesson_done_at: Some("2026-12-01".into()),
            practice_done_at: Some("2026-12-01".into()),
            review_due_at: Some("2026-12-07".into()),
            ..Default::default()
        };
        assert_eq!(
            db_manager::line_status_label_on(Some(&practiced), "2026-12-07"),
            "Review due"
        );
        assert_eq!(
            db_manager::line_review_text(Some(&practiced), "2026-12-07"),
            "Review due"
        );

        let upcoming = LineProgress {
            review_due_at: Some("2026-12-10".into()),
            ..practiced
        };
        assert_eq!(
            db_manager::line_status_label_on(Some(&upcoming), "2026-12-07"),
            "Practiced"
        );
        assert_eq!(
            db_manager::line_review_text(Some(&upcoming), "2026-12-07"),
            "Review in 3 days"
        );
    }

    #[test]
    fn detail_build() {
        let rows = vec![
            CourseDetailRow {
                id: String::new(),
                title: "Ch".into(),
                status: String::new(),
                move_count: 0,
                is_chapter: true,
            },
            CourseDetailRow {
                id: "a".into(),
                title: "Line 1: Same".into(),
                status: "Learning".into(),
                move_count: 2,
                is_chapter: false,
            },
            CourseDetailRow {
                id: "b".into(),
                title: "Line 2: Same".into(),
                status: "Mastered".into(),
                move_count: 2,
                is_chapter: false,
            },
        ];
        let lines = vec![
            line("a", "", START, &["e4", "e5"]),
            line("b", "", START, &["d4", "d5"]),
        ];
        let progress = HashMap::from([
            (
                "a".to_string(),
                LineProgress {
                    line_id: "a".into(),
                    lesson_done_at: Some("2026-12-07".into()),
                    practice_done_at: None,
                    lesson_runs: 1,
                    practice_runs: 0,
                    updated_at: "2026-12-07".into(),
                    ..Default::default()
                },
            ),
            (
                "b".to_string(),
                LineProgress {
                    line_id: "b".into(),
                    lesson_done_at: Some("2026-12-07".into()),
                    practice_done_at: Some("2026-12-07".into()),
                    review_due_at: Some("2026-12-07".into()),
                    lesson_runs: 1,
                    practice_runs: 1,
                    updated_at: "2026-12-07".into(),
                    ..Default::default()
                },
            ),
        ]);
        let out = build_detail(rows, &lines, &progress, "Course", "2026-12-07", &|_| None);
        assert!(out[0].is_chapter);
        assert_eq!(out[1].title, "Same");
        assert_eq!(out[2].title, "Same (2)");
        assert_eq!(out[1].status, "Lesson done");
        assert_eq!(out[1].meta, "Lesson done · 2 moves");
        assert_eq!(out[2].meta, "Review due · 2 moves");
        assert_eq!(out[2].status, "Review due");
        assert_eq!(out[2].review, "Review due");
        assert_eq!(out[2].number, 2);
        assert_eq!(out[1].subtitle, "1.e4 e5");

        // Same generated name on two lines -> distinguished by their last moves.
        let rows2 = vec![
            CourseDetailRow {
                id: "a".into(),
                title: "Line 1: Unnamed Line".into(),
                status: "Learning".into(),
                move_count: 2,
                is_chapter: false,
            },
            CourseDetailRow {
                id: "b".into(),
                title: "Line 2: Unnamed Line".into(),
                status: "Learning".into(),
                move_count: 2,
                is_chapter: false,
            },
        ];
        let out2 = build_detail(rows2, &lines, &progress, "Course", "2026-12-07", &|_| {
            Some(("Queen's Gambit", 3))
        });
        assert_eq!(out2[0].title, "Queen's Gambit · 1.e4 e5");
        assert_eq!(out2[1].title, "Queen's Gambit · 1.d4 d5");
    }

    #[test]
    fn signature() {
        let a = line("a", "", START, &["e4", "e5", "Nf3", "Nc6"]);
        let b = line("b", "", START, &["e4", "e5", "Nf3", "d6"]);
        assert_eq!(signature_fen(&[a.clone(), b], "fb"), "a-2");
        let c = line("c", "", START, &["d4", "d5"]);
        assert_eq!(signature_fen(&[a, c], "fb"), "a-3");
        assert_eq!(signature_fen(&[], "fb"), "fb");
        let long = line("l", "", START, &["e4"; 12]);
        assert_eq!(signature_fen(&[long], "fb"), "l-9");
    }

    #[test]
    fn avatars() {
        assert_eq!(auto_avatar("chessreps-vienna-gambit", "x"), "baron_vienna");
        assert_eq!(auto_avatar("zzz", "Vienna Gambit"), "baron_vienna");
        assert_eq!(auto_avatar("zzz", "Caro-Kann Defense"), "inspector_caro");
        assert_eq!(auto_avatar("zzz", "ICBM / Tennison Gambit"), "sgt_icbm");
        assert_eq!(auto_avatar("zzz", "Alien Gambit"), "zorp_alien");
        assert_eq!(auto_avatar("zzz", "Fried Liver Attack"), "chef_fried_liver");
        assert_eq!(auto_avatar("zzz", "London"), "marco_london");
        assert_eq!(
            auto_avatar("zzz", "Scandinavian Defense"),
            "valkyrie_scandi"
        );
        assert_eq!(auto_avatar("zzz", "Totally Unknown Thing"), "");
    }

    #[test]
    fn avatar_ids_match_files() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/avatars");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let p = e.path();
                (p.extension()? == "svg").then(|| p.file_stem()?.to_str().map(String::from))?
            })
            .collect();
        files.sort();
        let mut ids: Vec<String> = AVATAR_IDS.iter().map(|s| s.to_string()).collect();
        ids.sort();
        assert_eq!(files, ids);
    }
}
