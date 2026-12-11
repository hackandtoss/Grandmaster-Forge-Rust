use crate::state::*;
use crate::*;
use db_manager::SqliteStore;
use forge_core::service::side_to_move_label;
use forge_core::{tree, weakness};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub(crate) fn resolve_game_user_side(
    white: &str,
    black: &str,
    lichess_u: &str,
    chesscom_u: &str,
) -> Option<String> {
    // The usernames from Settings come first: an old LICHESS_USERNAME / CHESSCOM_USERNAME
    // in the environment (checked by `tree::user_side_for_game`) must not override them.
    let w = white.trim().to_lowercase();
    let b = black.trim().to_lowercase();
    for known in [lichess_u, chesscom_u] {
        let k = known.trim().to_lowercase();
        if k.is_empty() {
            continue;
        }
        if w == k {
            return Some("White".to_string());
        }
        if b == k {
            return Some("Black".to_string());
        }
    }
    if let Some(side) = tree::user_side_for_game(white, black) {
        return Some(side);
    }
    // Character bot games: if one player matches a known character bot persona, the other side is the user.
    let w_is_persona = forge_core::personas::all_personas()
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case(white.trim()));
    let b_is_persona = forge_core::personas::all_personas()
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case(black.trim()));
    if b_is_persona && !w_is_persona {
        return Some("White".to_string());
    }
    if w_is_persona && !b_is_persona {
        return Some("Black".to_string());
    }
    None
}

pub(crate) fn course_progress_text(
    total_lines: i32,
    mastered_lines: i32,
    due_lines: i32,
    weak_lines: i32,
) -> String {
    let mut text = format!("{mastered_lines}/{total_lines} mastered");
    if due_lines > 0 {
        text.push_str(&format!(" - {due_lines} due"));
    }
    if weak_lines > 0 {
        text.push_str(&format!(" - {weak_lines} weak"));
    }
    text
}

pub(crate) fn build_play_course_entries(
    courses: &[db_manager::CourseRecord],
    progress_map: &std::collections::HashMap<String, db_manager::CourseProgress>,
    query: &str,
) -> Vec<CourseTargetEntry> {
    let q = query.trim().to_lowercase();
    let mut scored: Vec<(u32, CourseTargetEntry)> = courses
        .iter()
        .filter(|c| !matches!(c.id.as_str(), "uncategorized-white" | "uncategorized-black"))
        .filter(|c| {
            q.is_empty()
                || c.title.to_lowercase().contains(&q)
                || c.tags.to_lowercase().contains(&q)
        })
        .filter_map(|c| {
            let total = progress_map.get(&c.id).map(|p| p.total_lines).unwrap_or(0);
            if total == 0 {
                return None;
            }
            Some((
                total,
                CourseTargetEntry {
                    id: slint::SharedString::from(c.id.clone()),
                    label: slint::SharedString::from(format!("{} ({total} lines)", c.title)),
                    side: slint::SharedString::from(c.side.clone()),
                },
            ))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
    scored.into_iter().map(|(_, e)| e).collect()
}

pub(crate) fn format_deviation_summary(
    report: &forge_core::service::OpeningDeviationReport,
) -> String {
    if report.games_scanned == 0 {
        return String::new();
    }
    let mut parts = Vec::new();
    if let Some(d) = report.top_user_deviations.first() {
        let exp = if d.expected_moves_san.is_empty() {
            "book".to_string()
        } else {
            d.expected_moves_san.join("/")
        };
        parts.push(format!(
            "You played {} instead of {} ({}x, ply {})",
            d.played_san, exp, d.count, d.ply
        ));
    }
    if let Some(o) = report.top_opponent_novelties.first() {
        let exp = if o.expected_moves_san.is_empty() {
            "prep".to_string()
        } else {
            o.expected_moves_san.join("/")
        };
        parts.push(format!(
            "Opponents played {} vs {} ({}x, ply {})",
            o.played_san, exp, o.count, o.ply
        ));
    }
    if parts.is_empty() {
        format!(
            "No repertoire deviations across last {} game(s) — clean prep!",
            report.games_scanned
        )
    } else {
        parts.join("  |  ")
    }
}

/// Readable name for a `training_events.kind` shown in the Recent Training Log.
fn training_kind_label(kind: &str) -> String {
    match kind {
        "puzzle" => "Puzzle".to_string(),
        "endgame_drill" => "Endgame drill".to_string(),
        "mistake_tree" => "Game review".to_string(),
        "repertoire_drill" => "Repertoire drill".to_string(),
        db_manager::LINE_RUN_EVENT => "Line run".to_string(),
        other => capitalize_first(&other.replace('_', " ")),
    }
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// True for a UCI move token such as `d2d4` or `e7e8q`.
fn is_uci_like(token: &str) -> bool {
    let bytes = token.as_bytes();
    let file = |b: u8| (b'a'..=b'h').contains(&b);
    let rank = |b: u8| (b'1'..=b'8').contains(&b);
    if bytes.len() < 4 || bytes.len() > 5 {
        return false;
    }
    if !(file(bytes[0]) && rank(bytes[1]) && file(bytes[2]) && rank(bytes[3])) {
        return false;
    }
    bytes.len() == 4 || matches!(bytes[4], b'q' | b'r' | b'b' | b'n')
}

/// Per-move events store `target_id` as "SAN UCI" (e.g. "d4 d2d4"); show only the SAN.
fn target_headline(target: &str) -> String {
    let mut parts = target.split_whitespace();
    if let (Some(san), Some(uci), None) = (parts.next(), parts.next(), parts.next()) {
        if is_uci_like(uci) {
            return san.to_string();
        }
    }
    target.to_string()
}

/// Learn/Practice/Review/Drill label for a finished `line_run` run.
fn line_run_phase(outcome: &str) -> &'static str {
    if outcome.starts_with("Lesson") {
        "Lesson"
    } else if outcome.starts_with("Review") {
        "Review"
    } else if outcome.starts_with("Drill") {
        "Drill"
    } else {
        "Practice"
    }
}

fn line_run_tone(outcome: &str) -> &'static str {
    match outcome {
        "Lesson complete" | "Practiced" | "Review passed" | "Drill clean" => "good",
        "Lesson retry" | "Practice retry" | "Review missed" | "Drill missed" => "bad",
        _ => "neutral",
    }
}

fn outcome_tone(outcome: &str) -> &'static str {
    let o = outcome.trim();
    if o.eq_ignore_ascii_case("correct") || o.eq_ignore_ascii_case("solved") {
        "good"
    } else if o.eq_ignore_ascii_case("failed") || o.eq_ignore_ascii_case("incorrect") {
        "bad"
    } else {
        "neutral"
    }
}

/// `(title, detail, tone)` for one Recent Training Log row.
pub(crate) fn format_log_entry(row: &db_manager::TrainingLogRow) -> (String, String, String) {
    if row.kind == db_manager::LINE_RUN_EVENT {
        let title = match row.line_title.as_deref() {
            Some(t) if !t.trim().is_empty() => t.to_string(),
            _ => "Deleted line".to_string(),
        };
        let phase = line_run_phase(&row.outcome);
        let detail = match row.course_title.as_deref() {
            Some(c) if !c.trim().is_empty() => format!("{c} · {phase}"),
            _ => phase.to_string(),
        };
        return (title, detail, line_run_tone(&row.outcome).to_string());
    }
    let detail = training_kind_label(&row.kind);
    if row.kind == "puzzle" {
        // line_title holds the puzzle's themes: "Fork puzzle", "Smothered mate puzzle".
        if let Some(theme) = row
            .line_title
            .as_deref()
            .and_then(forge_core::puzzle_themes::primary_theme)
        {
            return (
                format!("{theme} puzzle"),
                detail,
                outcome_tone(&row.outcome).to_string(),
            );
        }
    }
    let headline = target_headline(&row.target_id);
    let title = if headline.trim().is_empty() {
        detail.clone()
    } else if row.kind == "puzzle" {
        format!("Puzzle {headline}")
    } else {
        headline
    };
    (title, detail, outcome_tone(&row.outcome).to_string())
}

/// `YYYY-MM-DD HH:MM` for a log timestamp (`YYYY-MM-DDTHH:MM:SSZ`); shorter input is kept as-is.
pub(crate) fn format_log_date(created_at: &str) -> String {
    let s = created_at.trim();
    if s.is_empty() {
        return String::new();
    }
    match s.split_once('T') {
        Some((date, rest)) => {
            let time = rest.trim_end_matches('Z');
            let hhmm = time.get(..5).unwrap_or(time);
            format!("{date} {hhmm}")
        }
        None => s.to_string(),
    }
}

/// Continue card button: Start Lesson (not taught), Review (due), Practice (not practiced), else Drill.
pub(crate) fn continue_action_label(
    progress: Option<&db_manager::LineProgress>,
    today: &str,
) -> &'static str {
    match progress {
        Some(p) if !p.lesson_done() => "Start Lesson",
        Some(p) if p.review_due(today) => "Review",
        Some(p) if !p.practice_done() => "Practice",
        Some(_) => "Drill",
        None => "",
    }
}

/// Repertoire-screen mode for a Continue action.
pub(crate) fn continue_mode_for_action(action: &str) -> &'static str {
    match action {
        "Start Lesson" => "learn",
        "Review" | "Practice" => "practice",
        "Drill" => "drill",
        _ => "learn",
    }
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let state = ctx.state.clone();
    let app_weak = app.as_weak();
    let refresh_courses_catalog = ctx.refresh_courses_catalog.clone();

    // Course catalog search / side filter (fast path — does not run full refresh_data)
    {
        let app_weak = app_weak.clone();
        let refresh_catalog = refresh_courses_catalog.clone();
        app.on_filter_courses(move |query, side| {
            if let Some(app) = app_weak.upgrade() {
                app.set_course_search(query);
                app.set_course_side_filter(side);
            }
            refresh_catalog();
        });
    }

    // Dashboard "Start Activity" CTA: route BlunderPrevention directly into Game Mistakes course if present.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_start_recommended_activity(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            match app.get_rec_mode().as_str() {
                "ReviewRecentGame" => app.set_active_screen(slint::SharedString::from("review")),
                "PuzzleRush" => app.set_active_screen(slint::SharedString::from("puzzles")),
                "BlunderPrevention" => {
                    let mistake_course_id = {
                        let st = lock_state(&state);
                        st.db
                            .get_courses()
                            .unwrap_or_default()
                            .into_iter()
                            .find(|c| c.source == "mistake" || c.id.starts_with("mistakes-"))
                            .map(|c| c.id)
                    };
                    app.set_active_screen(slint::SharedString::from("repertoire"));
                    if let Some(cid) = mistake_course_id {
                        app.invoke_select_course(slint::SharedString::from(cid));
                    }
                }
                _ => app.set_active_screen(slint::SharedString::from("repertoire")),
            }
        });
    }

    // Wiring screen selection
    {
        let app_weak = app_weak.clone();
        app.on_select_screen(move |screen| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            crate::live_ctrl::screen_changed(&app, screen.as_str());
            app.set_active_screen(screen);
        });
    }

    // Continue card: reopen the last touched line in the mode its progress calls for.
    // The state lock is dropped before any callback runs — they take it themselves.
    {
        let state = state.clone();
        let app_weak = app_weak.clone();
        app.on_continue_last_line(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let today = tree::local_now_str();
            let active = {
                let st = lock_state(&state);
                st.db.last_active_line().ok().flatten()
            };
            let Some(active) = active else {
                return;
            };
            let mode =
                continue_mode_for_action(continue_action_label(Some(&active.progress), &today));
            app.invoke_select_screen(slint::SharedString::from("repertoire"));
            app.invoke_select_course(slint::SharedString::from(active.course_id));
            app.invoke_select_repertoire_line(slint::SharedString::from(active.line_id));
            app.invoke_set_drill_mode(slint::SharedString::from(mode));
        });
    }
}

pub fn make_refresh_courses_catalog(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
) -> RefreshFn {
    let state = state.clone();
    let app_weak = app_weak.clone();
    Arc::new(move || {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        let search_query = app.get_course_search().to_string().trim().to_lowercase();
        let side_filter = app.get_course_side_filter().to_string();
        let today = tree::local_now_str();
        let (courses, progress_map) = {
            let st = lock_state(&state);
            let courses = st.db.get_courses().unwrap_or_default();
            let progress_map = st.db.all_courses_progress(&today).unwrap_or_default();
            (courses, progress_map)
        };
        let line_entries = {
            let st = lock_state(&state);
            crate::course_catalog::build_catalog(
                &st.db,
                &courses,
                &progress_map,
                &search_query,
                &side_filter,
                app.get_course_sort().as_ref(),
            )
        };
        app.set_opening_lines(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            line_entries,
        ))));
    })
}

pub fn make_refresh_data(
    state: &Arc<Mutex<AppState>>,
    app_weak: &slint::Weak<AppWindow>,
    db_path: &Arc<str>,
) -> RefreshFn {
    let state = state.clone();
    let app_weak = app_weak.clone();
    let db_path = db_path.clone();
    Arc::new(move || {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        let search_query = app.get_course_search().to_string().trim().to_lowercase();
        let side_filter = app.get_course_side_filter().to_string();
        let selected_course_id = app.get_selected_course_id().to_string();
        let today = tree::local_now_str();

        let (
            snapshot,
            unreviewed_games,
            undiscovered_openings,
            wr,
            games,
            reviewed_map,
            courses,
            progress_map,
            learning_summaries,
            raw_targets,
            selected_detail,
            log_list,
        ) = {
            let mut st = lock_state(&state);
            let unreviewed_games = st.db.get_unreviewed_games_count().unwrap_or(0);
            let due_mistakes = st.db.get_due_mistake_count(&today).unwrap_or(0);
            let review_due_openings = st.db.get_review_due_move_count(&today).unwrap_or(0);
            let undiscovered_openings = st.db.get_undiscovered_move_count().unwrap_or(0);
            let snapshot = mastery_ui::UserSnapshot {
                opening_due: review_due_openings,
                blunder_hotspots: due_mistakes,
                puzzle_rating: st.db.get_puzzle_rating("default_user").unwrap_or(1500),
                unreviewed_games,
            };

            // Weakness profile (include tactical motifs + true FEN-turn user-side filtering)
            let all_positions: Vec<weakness::PositionSummary> = st
                .db
                .conn
                .prepare(
                    "SELECT p.ply, p.fen, p.centipawn_loss, p.mistake_class, g.eco, p.tactical_theme, g.white, g.black
                     FROM positions p JOIN games g ON g.id = p.game_id
                     WHERE p.centipawn_loss IS NOT NULL",
                )
                .ok()
                .and_then(|mut stmt| {
                    let rows = stmt
                        .query_map([], |row| {
                            Ok((
                                row.get::<_, u32>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, Option<i32>>(2)?,
                                row.get::<_, Option<String>>(3)?,
                                row.get::<_, Option<String>>(4)?,
                                row.get::<_, Option<String>>(5)?,
                                row.get::<_, String>(6)?,
                                row.get::<_, String>(7)?,
                            ))
                        })
                        .ok()?;
                    Some(
                        rows.filter_map(|r| r.ok())
                            .filter(|(_, fen, _, _, _, _, white, black)| {
                                match tree::user_side_for_game(white, black) {
                                    Some(side) => side_to_move_label(fen) == side,
                                    None => true,
                                }
                            })
                            .map(|(ply, fen, loss, class, eco, motif, _, _)| {
                                (
                                    ply,
                                    loss,
                                    class,
                                    eco,
                                    motif,
                                    forge_core::phase::phase_of(&fen),
                                )
                            })
                            .collect(),
                    )
                })
                .unwrap_or_default();

            let avg_endgame_acc: Option<f32> = st
                .db
                .conn
                .query_row(
                    "SELECT AVG(accuracy_endgame) FROM games WHERE accuracy_endgame IS NOT NULL",
                    [],
                    |row| row.get::<_, Option<f64>>(0),
                )
                .ok()
                .flatten()
                .map(|v| v as f32);
            let wr = weakness::build_weakness_report(&all_positions, avg_endgame_acc);
            st.top_weakness_motif = wr.top_tactical_motif.as_ref().map(|(m, _)| m.clone());

            let games = st.db.get_games().unwrap_or_default();
            // (engine-analysed games -> accuracy, the user's own review status)
            let reviewed_map = (
                st.db.get_reviewed_games_map().unwrap_or_default(),
                st.db.review_statuses().unwrap_or_default(),
            );
            let courses = st.db.get_courses().unwrap_or_default();
            let progress_map = st.db.all_courses_progress(&today).unwrap_or_default();
            let learning_summaries = st.db.course_learning_summaries().unwrap_or_default();
            let raw_targets = st.db.get_all_course_targets().unwrap_or_default();
            let selected_detail = if !selected_course_id.is_empty()
                && courses.iter().any(|c| c.id == selected_course_id)
            {
                courses
                    .iter()
                    .find(|c| c.id == selected_course_id)
                    .map(|c| crate::course_catalog::detail_entries(&st.db, c, &today))
            } else {
                None
            };

            let log_list: Vec<HistoryEntry> = st
                .db
                .recent_training_log(50)
                .unwrap_or_default()
                .into_iter()
                .map(|row| {
                    let (title, detail, tone) = format_log_entry(&row);
                    HistoryEntry {
                        kind: slint::SharedString::from(row.kind),
                        target: slint::SharedString::from(row.target_id),
                        outcome: slint::SharedString::from(row.outcome),
                        delta: row.score_delta,
                        date: slint::SharedString::from(format_log_date(&row.created_at)),
                        title: slint::SharedString::from(title),
                        detail: slint::SharedString::from(detail),
                        tone: slint::SharedString::from(tone),
                    }
                })
                .collect();

            (
                snapshot,
                unreviewed_games,
                undiscovered_openings,
                wr,
                games,
                reviewed_map,
                courses,
                progress_map,
                learning_summaries,
                raw_targets,
                selected_detail,
                log_list,
            )
        };

        // Continue card: the line touched most recently in Learn/Practice/Drill.
        let last_active = {
            let st = lock_state(&state);
            st.db.last_active_line().ok().flatten()
        };
        match last_active {
            Some(active) => {
                let status = db_manager::line_status_label_on(Some(&active.progress), &today);
                let action = continue_action_label(Some(&active.progress), &today);
                app.set_continue_visible(true);
                app.set_continue_title(slint::SharedString::from(active.line_title));
                app.set_continue_detail(slint::SharedString::from(format!(
                    "{} · {status}",
                    active.course_title
                )));
                app.set_continue_action(slint::SharedString::from(action));
            }
            None => {
                app.set_continue_visible(false);
                app.set_continue_title(slint::SharedString::default());
                app.set_continue_detail(slint::SharedString::default());
                app.set_continue_action(slint::SharedString::default());
            }
        }

        let deviation_summary = SqliteStore::new(&db_path)
            .ok()
            .map(|db| forge_core::service::ForgeService::from_store(db, &db_path, ""))
            .and_then(|svc| svc.opening_deviation_report(30).ok())
            .map(|rep| format_deviation_summary(&rep))
            .unwrap_or_default();

        app.set_weakness_summary(slint::SharedString::from(wr.top_training_priority));
        app.set_deviation_summary(slint::SharedString::from(deviation_summary));
        let rec = mastery_ui::recommend_next_action(&snapshot);
        app.set_rec_mode(slint::SharedString::from(format!("{:?}", rec.mode)));
        app.set_rec_reason(slint::SharedString::from(rec.reason));
        app.set_stat_unreviewed(unreviewed_games as i32);
        app.set_stat_blunders(snapshot.blunder_hotspots as i32);
        app.set_stat_openings(snapshot.opening_due as i32);
        app.set_stat_undiscovered(undiscovered_openings as i32);
        app.set_stat_rating(snapshot.puzzle_rating);

        let lichess_u = app.get_lichess_username().to_string();
        let chesscom_u = app.get_chesscom_username().to_string();
        let date_fmt = app.get_date_format().to_string();
        let time_fmt = app.get_time_format().to_string();
        let game_entries: Vec<GameEntry> = games
            .into_iter()
            .map(|g| {
                let parsed_hdrs = pgn_processor::parse_pgn(&g.pgn).headers;
                let user_side = resolve_game_user_side(&g.white, &g.black, &lichess_u, &chesscom_u);
                let (opponent_name, opp_elo_hdr) = match user_side.as_deref() {
                    Some("Black") => (
                        g.white.clone(),
                        parsed_hdrs.get("WhiteElo").cloned().unwrap_or_default(),
                    ),
                    _ => (
                        g.black.clone(),
                        parsed_hdrs.get("BlackElo").cloned().unwrap_or_default(),
                    ),
                };
                let bot_id_hdr = parsed_hdrs.get("BotId").map(String::as_str);
                let matched_persona = bot_id_hdr
                    .and_then(forge_core::personas::find_persona)
                    .or_else(|| {
                        let opp_low = opponent_name.trim().to_lowercase();
                        forge_core::personas::all_personas()
                            .iter()
                            .find(|p| p.name.to_lowercase() == opp_low)
                    });
                let is_bot = matched_persona.is_some()
                    || bot_id_hdr.is_some()
                    || opponent_name.eq_ignore_ascii_case("Forge Bot")
                    || parsed_hdrs
                        .get("Event")
                        .is_some_and(|e| e.to_ascii_lowercase().contains("bot game"));
                let avatar_id = if let Some(p) = matched_persona {
                    p.id.to_string()
                } else if bot_id_hdr == Some("custom_engine") {
                    "custom_engine".to_string()
                } else if is_bot {
                    "bot".to_string()
                } else {
                    "player".to_string()
                };
                let opponent_elo = if !opp_elo_hdr.trim().is_empty() && opp_elo_hdr != "?" {
                    opp_elo_hdr
                } else if let Some(p) = matched_persona {
                    p.elo.to_string()
                } else {
                    String::new()
                };
                let res_str = g.result.clone().unwrap_or_else(|| "*".to_string());
                let outcome_kind = match (res_str.as_str(), user_side.as_deref()) {
                    ("1-0", Some("White")) | ("0-1", Some("Black")) => "win",
                    ("0-1", Some("White")) | ("1-0", Some("Black")) => "loss",
                    ("1/2-1/2", _) => "draw",
                    _ => "",
                };
                let formatted_date = crate::util::format_game_datetime(
                    g.played_at.as_deref(),
                    &parsed_hdrs,
                    &date_fmt,
                    &time_fmt,
                );
                let analysed_entry = reviewed_map.0.get(&g.id);
                let analysed = analysed_entry.is_some();
                let review = reviewed_map.1.get(&g.id).copied();
                let reviewed = review == Some(db_manager::ReviewStatus::Reviewed);
                let in_progress = review == Some(db_manager::ReviewStatus::Started);
                let accuracy_text = analysed_entry
                    .and_then(|opt| *opt)
                    .map(|acc| format!("{:.0}%", acc))
                    .unwrap_or_default();
                GameEntry {
                    id: slint::SharedString::from(g.id),
                    white: slint::SharedString::from(g.white),
                    black: slint::SharedString::from(g.black),
                    result: slint::SharedString::from(res_str),
                    date: slint::SharedString::from(formatted_date),
                    opponent: slint::SharedString::from(opponent_name),
                    opponent_elo: slint::SharedString::from(opponent_elo),
                    is_bot,
                    avatar_id: slint::SharedString::from(avatar_id),
                    outcome_kind: slint::SharedString::from(outcome_kind),
                    reviewed,
                    in_progress,
                    analysed,
                    accuracy_text: slint::SharedString::from(accuracy_text),
                }
            })
            .collect();
        crate::review_session::set_game_list(&app, game_entries);
        crate::review_session::refresh_insights(&app, &lock_state(&state).db);

        let line_entries = {
            let st = lock_state(&state);
            crate::course_catalog::build_catalog(
                &st.db,
                &courses,
                &progress_map,
                &search_query,
                &side_filter,
                app.get_course_sort().as_ref(),
            )
        };
        let course_pick = {
            let rows: Vec<crate::coach_recommend::CourseRow> = line_entries
                .iter()
                .map(|e| crate::coach_recommend::CourseRow {
                    id: e.id.as_str(),
                    name: e.name.as_str(),
                    is_current: e.is_current,
                    review_due: e.review_due.max(0) as u32,
                    lessons_done: e.lessons_done.max(0) as u32,
                    line_total: e.line_total.max(0) as u32,
                })
                .collect();
            crate::coach_recommend::recommend_course(&rows)
        };
        app.set_opening_lines(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            line_entries,
        ))));

        let course_targets: Vec<CourseTargetEntry> = raw_targets
            .into_iter()
            .filter(|t| {
                !matches!(
                    t.course_id.as_str(),
                    "uncategorized-white" | "uncategorized-black"
                )
            })
            .map(|t| CourseTargetEntry {
                id: slint::SharedString::from(t.chapter_id),
                label: slint::SharedString::from(format!(
                    "{} / {}",
                    t.course_title, t.chapter_title
                )),
                side: slint::SharedString::from(t.course_side),
            })
            .collect();
        app.set_course_targets(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            course_targets,
        ))));

        let play_search = app.get_play_course_search().to_string();
        let play_courses = build_play_course_entries(&courses, &progress_map, &play_search);
        app.set_play_courses(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            play_courses,
        ))));

        if let (Some(course), Some(detail)) = (
            courses.iter().find(|c| c.id == selected_course_id),
            selected_detail,
        ) {
            let learning = learning_summaries
                .get(&course.id)
                .cloned()
                .unwrap_or_default();
            let progress_text = format!(
                "{}/{} lessons · {}/{} practiced",
                learning.lessons_done, learning.line_total, learning.practiced, learning.line_total
            );
            let (selected_avatar, review_due, weak) = {
                let st = lock_state(&state);
                let today = tree::local_now_str();
                let review_due = st
                    .db
                    .course_review_due_counts(&today)
                    .ok()
                    .and_then(|m| m.get(&course.id).copied())
                    .unwrap_or(0);
                let weak = st
                    .db
                    .weak_line_ids(&course.id)
                    .map(|v| v.len())
                    .unwrap_or(0);
                (
                    crate::course_catalog::course_avatar(&st.db, course),
                    review_due,
                    weak,
                )
            };
            app.set_selected_course_title(slint::SharedString::from(course.title.clone()));
            app.set_selected_course_progress(slint::SharedString::from(progress_text));
            app.set_selected_course_lessons_done(learning.lessons_done as i32);
            app.set_selected_course_practiced(learning.practiced as i32);
            app.set_selected_course_line_total(learning.line_total as i32);
            app.set_selected_course_drillable(learning.lessons_done as i32);
            app.set_selected_course_review_due(review_due as i32);
            app.set_selected_course_weak(weak as i32);
            app.set_selected_course_side(slint::SharedString::from(course.side.clone()));
            app.set_selected_course_avatar(slint::SharedString::from(selected_avatar));
            let line_pick = {
                let rows: Vec<crate::coach_recommend::LineRow> = detail
                    .iter()
                    .filter(|e| !e.is_chapter)
                    .map(|e| crate::coach_recommend::LineRow {
                        id: e.id.as_str(),
                        title: e.title.as_str(),
                        status: e.status.as_str(),
                    })
                    .collect();
                let weak_ids = lock_state(&state)
                    .db
                    .weak_line_ids(&course.id)
                    .unwrap_or_default();
                crate::coach_recommend::recommend_line(&rows, &weak_ids)
            };
            set_recommendation(
                &app,
                "line",
                line_pick,
                crate::coach_recommend::ALL_PRACTICED,
            );
            app.set_course_detail(slint::ModelRc::from(Rc::new(slint::VecModel::from(detail))));
        } else {
            set_recommendation(
                &app,
                "course",
                course_pick,
                crate::coach_recommend::NO_COURSE_STARTED,
            );
            app.set_selected_course_id(slint::SharedString::from(""));
            app.set_selected_course_title(slint::SharedString::from(""));
            app.set_selected_course_progress(slint::SharedString::from(""));
            app.set_selected_course_lessons_done(0);
            app.set_selected_course_practiced(0);
            app.set_selected_course_line_total(0);
            app.set_selected_course_drillable(0);
            app.set_selected_course_review_due(0);
            app.set_selected_course_weak(0);
            app.set_selected_course_side(slint::SharedString::from(""));
            app.set_selected_course_avatar(slint::SharedString::from(""));
            app.set_course_detail(slint::ModelRc::from(Rc::new(slint::VecModel::from(Vec::<
                CourseDetailEntry,
            >::new(
            )))));
        }

        app.set_history(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            log_list,
        ))));
    })
}

/// The coach's suggestion on the Repertoire page while no line is loaded: a line of the
/// selected course (`kind` "line") or a course of the catalog ("course").
fn set_recommendation(
    app: &AppWindow,
    kind: &str,
    pick: Option<crate::coach_recommend::Recommendation>,
    fallback: &str,
) {
    let pick = pick.unwrap_or_default();
    let text = if pick.text.is_empty() {
        fallback
    } else {
        pick.text.as_str()
    };
    app.set_coach_recommend_kind(slint::SharedString::from(if pick.id.is_empty() {
        ""
    } else {
        kind
    }));
    app.set_coach_recommend_id(slint::SharedString::from(pick.id.as_str()));
    app.set_coach_recommend_label(slint::SharedString::from(pick.label.as_str()));
    app.set_coach_recommend_text(slint::SharedString::from(text));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_usernames_win_over_other_rules() {
        // "You" would make White the user, but Settings names Black.
        assert_eq!(
            resolve_game_user_side("You", "Bob", "bob", "").as_deref(),
            Some("Black")
        );
        assert_eq!(
            resolve_game_user_side("Alice", "Forge Bot", "", "").as_deref(),
            Some("White")
        );
        assert_eq!(resolve_game_user_side("Alice", "Bob", "", "carol"), None);
    }

    #[test]
    fn course_progress_text_reports_mastered_and_due_lines() {
        assert_eq!(course_progress_text(3, 2, 1, 0), "2/3 mastered - 1 due");
        assert_eq!(
            course_progress_text(3, 2, 1, 1),
            "2/3 mastered - 1 due - 1 weak"
        );
        assert_eq!(course_progress_text(3, 1, 0, 2), "1/3 mastered - 2 weak");
        assert_eq!(course_progress_text(3, 3, 0, 0), "3/3 mastered");
    }

    #[test]
    fn due_opening_count_excludes_mistake_edges_and_course_targets_join_matches() {
        use db_manager::{CourseChapterRecord, CourseRecord, SqliteStore, TrainingStore};
        let mut db = SqliteStore::new_in_memory().unwrap();
        db.bootstrap().unwrap();
        db.run_migrations().unwrap();

        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        forge_core::tree::add_move_edge(&mut db, start, "e2e4", "White", "manual").unwrap();
        forge_core::tree::add_move_edge(&mut db, start, "d2d4", "White", "mistake").unwrap();
        assert_eq!(db.get_due_repertoire_move_count("2026-07-01").unwrap(), 1);
        assert_eq!(db.get_due_mistake_count("2026-07-01").unwrap(), 1);

        db.insert_course(&CourseRecord {
            id: "c1".into(),
            title: "Italian".into(),
            description: String::new(),
            side: "White".into(),
            source: "personal".into(),
            tags: String::new(),
            thumbnail_fen: start.into(),
        })
        .unwrap();
        db.insert_course_chapter(&CourseChapterRecord {
            id: "ch1".into(),
            course_id: "c1".into(),
            title: "Main Line".into(),
            description: String::new(),
            sort_order: 0,
        })
        .unwrap();
        let targets = db.get_all_course_targets().unwrap();
        assert!(targets.iter().any(|t| {
            t.course_id == "c1"
                && t.course_title == "Italian"
                && t.course_side == "White"
                && t.chapter_id == "ch1"
                && t.chapter_title == "Main Line"
        }));
    }

    #[test]
    fn format_deviation_summary_handles_empty_clean_and_populated_reports() {
        use forge_core::service::{OpeningDeviationEntry, OpeningDeviationReport};

        let empty = OpeningDeviationReport {
            games_scanned: 0,
            top_user_deviations: Vec::new(),
            top_opponent_novelties: Vec::new(),
        };
        assert_eq!(format_deviation_summary(&empty), "");

        let clean = OpeningDeviationReport {
            games_scanned: 5,
            top_user_deviations: Vec::new(),
            top_opponent_novelties: Vec::new(),
        };
        assert!(format_deviation_summary(&clean).contains("5 game(s)"));

        let populated = OpeningDeviationReport {
            games_scanned: 3,
            top_user_deviations: vec![OpeningDeviationEntry {
                fen: String::new(),
                ply: 3,
                side: "White".to_string(),
                played_uci: "f1c4".to_string(),
                played_san: "Bc4".to_string(),
                expected_moves_san: vec!["Nf3".to_string()],
                count: 2,
                sample_game_id: "g1".to_string(),
            }],
            top_opponent_novelties: vec![OpeningDeviationEntry {
                fen: String::new(),
                ply: 2,
                side: "White".to_string(),
                played_uci: "c7c5".to_string(),
                played_san: "c5".to_string(),
                expected_moves_san: vec!["e5".to_string()],
                count: 3,
                sample_game_id: "g2".to_string(),
            }],
        };
        let text = format_deviation_summary(&populated);
        assert!(text.contains("You played Bc4 instead of Nf3 (2x, ply 3)"));
        assert!(text.contains("Opponents played c5 vs e5 (3x, ply 2)"));
    }

    fn log_row(kind: &str, target: &str, outcome: &str) -> db_manager::TrainingLogRow {
        db_manager::TrainingLogRow {
            kind: kind.to_string(),
            target_id: target.to_string(),
            outcome: outcome.to_string(),
            score_delta: 10.0,
            created_at: "2026-12-08T09:30:00Z".to_string(),
            line_title: None,
            course_title: None,
        }
    }

    #[test]
    fn format_log_entry_names_line_runs_with_phase_and_tone() {
        let mut row = log_row(db_manager::LINE_RUN_EVENT, "line-1", "Practiced");
        row.line_title = Some("The Failed Semi-Tarrasch".to_string());
        row.course_title = Some("Semi-Tarrasch".to_string());
        assert_eq!(
            format_log_entry(&row),
            (
                "The Failed Semi-Tarrasch".to_string(),
                "Semi-Tarrasch · Practice".to_string(),
                "good".to_string()
            )
        );

        for (outcome, phase, tone) in [
            ("Lesson complete", "Lesson", "good"),
            ("Lesson retry", "Lesson", "bad"),
            ("Practiced", "Practice", "good"),
            ("Practice retry", "Practice", "bad"),
            ("Review passed", "Review", "good"),
            ("Review missed", "Review", "bad"),
            ("Drill clean", "Drill", "good"),
            ("Drill missed", "Drill", "bad"),
        ] {
            let row = log_row(db_manager::LINE_RUN_EVENT, "line-1", outcome);
            let (title, detail, got_tone) = format_log_entry(&row);
            assert_eq!(title, "Deleted line", "{outcome}");
            assert_eq!(detail, phase, "{outcome}");
            assert_eq!(got_tone, tone, "{outcome}");
        }
    }

    #[test]
    fn format_log_entry_names_other_kinds_and_trims_san_uci_targets() {
        let puzzle = log_row("puzzle", "seed_1", "Correct");
        assert_eq!(
            format_log_entry(&puzzle),
            (
                "Puzzle seed_1".to_string(),
                "Puzzle".to_string(),
                "good".to_string()
            )
        );
        let failed = log_row("puzzle", "seed_2", "Failed");
        assert_eq!(format_log_entry(&failed).2, "bad");
        let mut themed = log_row("puzzle", "lichess_x", "Correct");
        themed.line_title = Some("short,advantage,fork,opening".into());
        assert_eq!(format_log_entry(&themed).0, "Fork puzzle");

        let drill = log_row("repertoire_drill", "d4 d2d4", "");
        assert_eq!(
            format_log_entry(&drill),
            (
                "d4".to_string(),
                "Repertoire drill".to_string(),
                "neutral".to_string()
            )
        );
        // A target that is not "SAN UCI" is kept whole.
        let odd = log_row("repertoire_drill", "d4", "");
        assert_eq!(format_log_entry(&odd).0, "d4");

        let review = log_row("mistake_tree", "game-7", "12 mistake drill line(s) added");
        assert_eq!(
            format_log_entry(&review),
            (
                "game-7".to_string(),
                "Game review".to_string(),
                "neutral".to_string()
            )
        );
        let endgame = log_row("endgame_drill", "KQvK", "Passed");
        assert_eq!(format_log_entry(&endgame).1, "Endgame drill");
    }

    #[test]
    fn format_log_date_is_readable_and_tolerates_short_input() {
        assert_eq!(format_log_date("2026-12-08T09:30:00Z"), "2026-12-08 09:30");
        assert_eq!(format_log_date("2026-12-08"), "2026-12-08");
        assert_eq!(format_log_date("  "), "");
    }

    #[test]
    fn continue_action_follows_line_progress() {
        let today = "2026-12-08";
        let mut p = db_manager::LineProgress::default();
        assert_eq!(continue_action_label(Some(&p), today), "Start Lesson");

        p.lesson_done_at = Some("2026-12-01T10:00:00Z".to_string());
        assert_eq!(continue_action_label(Some(&p), today), "Practice");

        p.review_due_at = Some("2026-12-08".to_string());
        assert_eq!(continue_action_label(Some(&p), today), "Review");
        assert_eq!(continue_mode_for_action("Review"), "practice");

        p.review_due_at = Some("2026-12-20".to_string());
        p.practice_done_at = Some("2026-12-02T10:00:00Z".to_string());
        assert_eq!(continue_action_label(Some(&p), today), "Drill");

        assert_eq!(continue_action_label(None, today), "");
    }

    #[test]
    fn continue_mode_matches_the_action() {
        assert_eq!(continue_mode_for_action("Start Lesson"), "learn");
        assert_eq!(continue_mode_for_action("Review"), "practice");
        assert_eq!(continue_mode_for_action("Practice"), "practice");
        assert_eq!(continue_mode_for_action("Drill"), "drill");
    }
}
