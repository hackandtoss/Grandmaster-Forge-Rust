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
    if let Some(side) = tree::user_side_for_game(white, black) {
        return Some(side);
    }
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
            let total = progress_map
                .get(&c.id)
                .map(|p| p.total_lines)
                .unwrap_or(0);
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

pub(crate) fn course_detail_entries(
    db: &SqliteStore,
    course_id: &str,
    today: &str,
) -> Vec<CourseDetailEntry> {
    db.course_detail_rows(course_id, today)
        .unwrap_or_default()
        .into_iter()
        .map(|row| CourseDetailEntry {
            id: slint::SharedString::from(row.id),
            title: slint::SharedString::from(row.title),
            meta: if row.is_chapter {
                slint::SharedString::from("")
            } else {
                slint::SharedString::from(format!("{} | {} moves", row.status, row.move_count))
            },
            is_chapter: row.is_chapter,
            ..Default::default()
        })
        .collect()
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
        let mut line_entries = Vec::new();
        for course in &courses {
            if side_filter != "All" && course.side != side_filter && course.side != "Mixed" {
                continue;
            }
            if !search_query.is_empty()
                && !course.title.to_lowercase().contains(&search_query)
                && !course.tags.to_lowercase().contains(&search_query)
            {
                continue;
            }
            let progress = progress_map.get(&course.id).copied().unwrap_or_default();
            let total = progress.total_lines as i32;
            let mastered = progress.mastered_lines as i32;
            let due = progress.due_lines as i32;
            let weak = progress.weak_lines as i32;
            line_entries.push(OpeningLineEntry {
                id: slint::SharedString::from(course.id.clone()),
                name: slint::SharedString::from(course.title.clone()),
                moves: slint::SharedString::from(course_progress_text(total, mastered, due, weak)),
                confidence: if total == 0 {
                    0.0
                } else {
                    mastered as f32 / total as f32
                },
                start_fen: slint::SharedString::from(course.thumbnail_fen.clone()),
                side: slint::SharedString::from(course.side.clone()),
                source: slint::SharedString::from(course.source.clone()),
                line_count: total,
                ..Default::default()
            });
        }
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
                            .map(|(ply, _, loss, class, eco, motif, _, _)| {
                                (ply, loss, class, eco, motif)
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
            let reviewed_map = st.db.get_reviewed_games_map().unwrap_or_default();
            let courses = st.db.get_courses().unwrap_or_default();
            let progress_map = st.db.all_courses_progress(&today).unwrap_or_default();
            let raw_targets = st.db.get_all_course_targets().unwrap_or_default();
            let selected_detail = if !selected_course_id.is_empty()
                && courses.iter().any(|c| c.id == selected_course_id)
            {
                Some(course_detail_entries(&st.db, &selected_course_id, &today))
            } else {
                None
            };

            let log_list: Vec<HistoryEntry> = st
                .db
                .conn
                .prepare(
                    "SELECT kind, target_id, outcome, score_delta, created_at
                     FROM training_events
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT 50",
                )
                .ok()
                .and_then(|mut stmt| {
                    let rows = stmt
                        .query_map([], |row| {
                            Ok(HistoryEntry {
                                kind: slint::SharedString::from(row.get::<_, String>(0)?),
                                target: slint::SharedString::from(row.get::<_, String>(1)?),
                                outcome: slint::SharedString::from(row.get::<_, String>(2)?),
                                delta: row.get::<_, f64>(3)? as f32,
                                date: slint::SharedString::from(row.get::<_, String>(4)?),
                            })
                        })
                        .ok()?;
                    Some(rows.flatten().collect())
                })
                .unwrap_or_default();

            (
                snapshot,
                unreviewed_games,
                undiscovered_openings,
                wr,
                games,
                reviewed_map,
                courses,
                progress_map,
                raw_targets,
                selected_detail,
                log_list,
            )
        };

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
                let user_side = resolve_game_user_side(
                    &g.white,
                    &g.black,
                    &lichess_u,
                    &chesscom_u,
                );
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
                let reviewed_entry = reviewed_map.get(&g.id);
                let reviewed = reviewed_entry.is_some();
                let accuracy_text = reviewed_entry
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
                    accuracy_text: slint::SharedString::from(accuracy_text),
                }
            })
            .collect();
        app.set_games(slint::ModelRc::from(Rc::new(slint::VecModel::from(
            game_entries,
        ))));

        let mut line_entries = Vec::new();
        for course in &courses {
            if side_filter != "All" && course.side != side_filter && course.side != "Mixed" {
                continue;
            }
            if !search_query.is_empty()
                && !course.title.to_lowercase().contains(&search_query)
                && !course.tags.to_lowercase().contains(&search_query)
            {
                continue;
            }
            let progress = progress_map.get(&course.id).copied().unwrap_or_default();
            let total = progress.total_lines as i32;
            let mastered = progress.mastered_lines as i32;
            let due = progress.due_lines as i32;
            let weak = progress.weak_lines as i32;
            line_entries.push(OpeningLineEntry {
                id: slint::SharedString::from(course.id.clone()),
                name: slint::SharedString::from(course.title.clone()),
                moves: slint::SharedString::from(course_progress_text(total, mastered, due, weak)),
                confidence: if total == 0 {
                    0.0
                } else {
                    mastered as f32 / total as f32
                },
                start_fen: slint::SharedString::from(course.thumbnail_fen.clone()),
                side: slint::SharedString::from(course.side.clone()),
                source: slint::SharedString::from(course.source.clone()),
                line_count: total,
                ..Default::default()
            });
        }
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
            let progress = progress_map.get(&course.id).copied().unwrap_or_default();
            let progress_text = course_progress_text(
                progress.total_lines as i32,
                progress.mastered_lines as i32,
                progress.due_lines as i32,
                progress.weak_lines as i32,
            );
            app.set_selected_course_title(slint::SharedString::from(course.title.clone()));
            app.set_selected_course_progress(slint::SharedString::from(progress_text));
            app.set_course_detail(slint::ModelRc::from(Rc::new(slint::VecModel::from(detail))));
        } else if !selected_course_id.is_empty() {
            app.set_selected_course_id(slint::SharedString::from(""));
            app.set_selected_course_title(slint::SharedString::from(""));
            app.set_selected_course_progress(slint::SharedString::from(""));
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
