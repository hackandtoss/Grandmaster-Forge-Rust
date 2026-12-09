//! Command-line interface for Grandmaster Forge (`forge`).
//!
//! Supports both human-readable output and `--json` for scripts/automation,
//! plus `forge mcp` to start the JSON-RPC 2.0 MCP stdio server directly.

use crate::curate_cmds;
use crate::mcp;
use forge_core::service::ForgeService;
use serde::Serialize;
use std::io::Read;

#[derive(Debug, Clone)]
struct GlobalOpts {
    db_path: String,
    stockfish: Option<String>,
    json: bool,
}

pub fn run(args: &[String]) -> Result<(), i32> {
    let mut opts = GlobalOpts {
        db_path: std::env::var("FORGE_DB").unwrap_or_else(|_| "forge.db".to_string()),
        stockfish: None,
        json: false,
    };

    let mut rest: Vec<String> = Vec::new();
    let mut i = 0usize;
    while let Some(arg) = args.get(i) {
        match arg.as_str() {
            "--db" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --db requires a path");
                    return Err(2);
                };
                opts.db_path = val.clone();
                i += 2;
            }
            "--stockfish" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --stockfish requires a path");
                    return Err(2);
                };
                opts.stockfish = Some(val.clone());
                i += 2;
            }
            "--json" => {
                opts.json = true;
                i += 1;
            }
            "-h" | "--help" if rest.is_empty() => {
                print_help();
                return Ok(());
            }
            _ => {
                rest.push(arg.clone());
                i += 1;
            }
        }
    }

    let Some(cmd) = rest.first().map(String::as_str) else {
        print_help();
        return Ok(());
    };
    let sub = rest.get(1..).unwrap_or(&[]);

    if cmd == "help" {
        print_help();
        return Ok(());
    }

    let mut svc = match ForgeService::open(&opts.db_path, opts.stockfish.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: failed to open database '{}': {e}", opts.db_path);
            return Err(1);
        }
    };

    match dispatch(&mut svc, &opts, cmd, sub) {
        Ok(()) => Ok(()),
        Err(msg) => {
            eprintln!("error: {msg}");
            Err(1)
        }
    }
}

fn dispatch(
    svc: &mut ForgeService,
    opts: &GlobalOpts,
    cmd: &str,
    sub: &[String],
) -> Result<(), String> {
    if let Some(result) = curate_cmds::dispatch(svc, opts.json, cmd, sub) {
        return result;
    }
    match cmd {
        "mcp" => mcp::serve_stdio(svc),
        "status" => {
            let report = svc.status()?;
            if opts.json {
                print_json(&report)?;
            } else {
                println!("Grandmaster Forge Status ({})", report.today);
                println!(
                    "  Recommended:           {} — {}",
                    report.recommended_mode, report.recommended_reason
                );
                println!("  Weakness Focus:        {}", report.weakness_priority);
                println!("  Review Due Openings:   {}", report.review_due_openings);
                println!("  Undiscovered Openings: {}", report.undiscovered_openings);
                println!("  Blunder Hotspots:      {}", report.due_mistakes);
                println!("  Unreviewed Games:      {}", report.unreviewed_games);
                println!("  Puzzle Rating:         {}", report.puzzle_rating);
                println!(
                    "  Library:               {} courses | {} games | {} repertoire moves",
                    report.total_courses, report.total_games, report.total_repertoire_moves
                );
            }
            Ok(())
        }
        "doctor" => {
            let report = svc.doctor()?;
            if opts.json {
                print_json(&report)?;
            } else {
                println!("Database: {}", report.db_path);
                println!("  integrity_check:    {}", report.integrity_check);
                println!("  foreign_key_errors: {}", report.foreign_key_errors);
                println!(
                    "  engine:             {} ({})",
                    report.engine_path,
                    if report.engine_is_mock {
                        "mock"
                    } else {
                        "stockfish"
                    }
                );
                for (tbl, cnt) in &report.table_counts {
                    println!("  {tbl:<20} {cnt}");
                }
            }
            Ok(())
        }
        "courses" => {
            let side = flag_value(sub, "--side");
            let search = flag_value(sub, "--search");
            let list = svc.list_courses(side.as_deref(), search.as_deref())?;
            if opts.json {
                print_json(&list)?;
            } else {
                println!(
                    "{:<36} {:<6} {:<6} {:<10} {:<6} {:<6} TITLE",
                    "ID", "SIDE", "LINES", "MASTERED", "DUE", "WEAK"
                );
                for c in &list {
                    println!(
                        "{:<36} {:<6} {:<6} {:<10} {:<6} {:<6} {}",
                        c.id,
                        c.side,
                        c.total_lines,
                        c.mastered_lines,
                        c.due_lines,
                        c.weak_lines,
                        c.title
                    );
                }
                println!("Total: {} course(s)", list.len());
            }
            Ok(())
        }
        "course" => {
            let cid =
                positional(sub, 0).ok_or_else(|| "usage: forge course <COURSE_ID>".to_string())?;
            let detail = svc.get_course_detail(cid)?;
            if opts.json {
                print_json(&detail)?;
            } else {
                println!("{} [{}] ({})", detail.title, detail.side, detail.id);
                for row in &detail.rows {
                    if row.is_chapter {
                        println!("\n  [Chapter] {}", row.title);
                    } else {
                        println!(
                            "    - {:<12} ({:>2} moves)  {}  [{}]",
                            row.status, row.move_count, row.title, row.id
                        );
                    }
                }
            }
            Ok(())
        }
        "create-course" => {
            let title = positional(sub, 0).ok_or_else(|| {
                "usage: forge create-course <TITLE> --side White|Black [--description DESC] [--tags TAGS]"
                    .to_string()
            })?;
            let side = flag_value(sub, "--side")
                .ok_or_else(|| "missing --side White|Black".to_string())?;
            let description = flag_value(sub, "--description").unwrap_or_default();
            let tags = flag_value(sub, "--tags").unwrap_or_default();
            let course = svc.create_course(title, &side, &description, &tags)?;
            if opts.json {
                print_json(&course)?;
            } else {
                println!(
                    "Created course '{}' [{}] ({})",
                    course.title, course.side, course.id
                );
            }
            Ok(())
        }
        "rename-course" => {
            let course_id = positional(sub, 0)
                .ok_or_else(|| "usage: forge rename-course <COURSE_ID> <NEW_TITLE>".to_string())?;
            let new_title = positional(sub, 1)
                .ok_or_else(|| "usage: forge rename-course <COURSE_ID> <NEW_TITLE>".to_string())?;
            let renamed = svc.rename_course(course_id, new_title)?;
            if opts.json {
                print_json(&serde_json::json!({
                    "course_id": course_id,
                    "new_title": new_title,
                    "renamed": renamed
                }))?;
            } else if renamed {
                println!("Renamed course {course_id} to '{new_title}'.");
            } else {
                println!("Course not found: {course_id}");
            }
            Ok(())
        }
        "delete-course" => {
            let course_id = positional(sub, 0)
                .ok_or_else(|| "usage: forge delete-course <COURSE_ID>".to_string())?;
            let deleted = svc.delete_course(course_id)?;
            if opts.json {
                print_json(&serde_json::json!({
                    "course_id": course_id,
                    "deleted": deleted
                }))?;
            } else if deleted {
                println!("Deleted course {course_id}.");
            } else {
                println!("Course not found: {course_id}");
            }
            Ok(())
        }
        "create-chapter" => {
            let course_id = positional(sub, 0)
                .ok_or_else(|| "usage: forge create-chapter <COURSE_ID> <TITLE>".to_string())?;
            let title = positional(sub, 1)
                .ok_or_else(|| "usage: forge create-chapter <COURSE_ID> <TITLE>".to_string())?;
            let chapter_id = svc.create_chapter(course_id, title)?;
            if opts.json {
                print_json(&serde_json::json!({
                    "course_id": course_id,
                    "chapter_id": chapter_id,
                    "title": title
                }))?;
            } else {
                println!("Created chapter '{title}' ({chapter_id}) in course {course_id}.");
            }
            Ok(())
        }
        "export-course" => {
            let course_id = positional(sub, 0)
                .ok_or_else(|| "usage: forge export-course <COURSE_ID> [--out FILE]".to_string())?;
            let out_path = flag_value(sub, "--out");
            let pgn = svc.export_course_pgn(course_id)?;
            if let Some(path) = out_path {
                std::fs::write(&path, &pgn).map_err(|e| format!("failed writing '{path}': {e}"))?;
                if opts.json {
                    print_json(&serde_json::json!({
                        "course_id": course_id,
                        "out": path,
                        "bytes": pgn.len()
                    }))?;
                } else {
                    println!(
                        "Exported course {course_id} PGN ({} bytes) to {path}.",
                        pgn.len()
                    );
                }
            } else if opts.json {
                print_json(&serde_json::json!({
                    "course_id": course_id,
                    "pgn": pgn
                }))?;
            } else if !pgn.is_empty() {
                println!("{pgn}");
            }
            Ok(())
        }
        "smart-session" => {
            let course_id = flag_value(sub, "--course-id");
            let mode = flag_value(sub, "--mode").unwrap_or_else(|| "review_due".to_string());
            let limit = flag_value(sub, "--limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(10);
            let lines = svc.get_smart_session(course_id.as_deref(), &mode, limit)?;
            if opts.json {
                print_json(&lines)?;
            } else if lines.is_empty() {
                println!("No lines found for smart session (mode={mode}).");
            } else {
                for line in &lines {
                    println!(
                        "  [{:<12}] ({:<5})  {}  [{}]",
                        line.status, line.side, line.title, line.line_id
                    );
                }
            }
            Ok(())
        }
        "deviations" => {
            let limit_games = flag_value(sub, "--limit-games")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(50);
            let report = svc.opening_deviation_report(limit_games)?;
            if opts.json {
                print_json(&report)?;
            } else {
                println!(
                    "Opening Deviation & Novelty Report ({} game(s) scanned)",
                    report.games_scanned
                );
                println!("  Top User Deviations:");
                if report.top_user_deviations.is_empty() {
                    println!("    (none)");
                } else {
                    for d in &report.top_user_deviations {
                        println!(
                            "    {:>2}x  [{}] ply {:>2}  played {} (expected: {})  game={}",
                            d.count,
                            d.side,
                            d.ply,
                            d.played_san,
                            d.expected_moves_san.join(", "),
                            d.sample_game_id
                        );
                    }
                }
                println!("  Top Opponent Novelties:");
                if report.top_opponent_novelties.is_empty() {
                    println!("    (none)");
                } else {
                    for n in &report.top_opponent_novelties {
                        println!(
                            "    {:>2}x  [{}] ply {:>2}  opponent {} (expected: {})  game={}",
                            n.count,
                            n.side,
                            n.ply,
                            n.played_san,
                            n.expected_moves_san.join(", "),
                            n.sample_game_id
                        );
                    }
                }
            }
            Ok(())
        }
        "lookup" => {
            let fen = positional(sub, 0)
                .ok_or_else(|| "usage: forge lookup <FEN> [--side White|Black]".to_string())?;
            let side = flag_value(sub, "--side");
            let moves = svc.lookup_position(fen, side.as_deref())?;
            if opts.json {
                print_json(&moves)?;
            } else if moves.is_empty() {
                println!("No repertoire moves stored for this position.");
            } else {
                for m in &moves {
                    println!(
                        "  #{}  {:<7} ({})  mine={:<5} src={:<8} reps={} due={} stab={}",
                        m.id,
                        m.san,
                        m.uci,
                        m.is_my_move,
                        m.source,
                        m.srs_reps,
                        if m.srs_due_date.is_empty() {
                            "now"
                        } else {
                            m.srs_due_date.as_str()
                        },
                        m.fsrs_stability
                            .map(|s| format!("{s:.1}d"))
                            .unwrap_or_else(|| "-".to_string())
                    );
                }
            }
            Ok(())
        }
        "due" => {
            let side = flag_value(sub, "--side");
            let mistakes_only = has_flag(sub, "--mistakes-only");
            let limit = flag_value(sub, "--limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(25);
            let moves = svc.get_due_moves(side.as_deref(), mistakes_only, limit)?;
            if opts.json {
                print_json(&moves)?;
            } else if moves.is_empty() {
                println!("No due repertoire moves.");
            } else {
                for m in &moves {
                    println!(
                        "  #{}  {:<7} ({})  src={:<8} due={:<10} fen={}",
                        m.id,
                        m.san,
                        m.uci,
                        m.source,
                        if m.srs_due_date.is_empty() {
                            "now"
                        } else {
                            m.srs_due_date.as_str()
                        },
                        m.parent_fen
                    );
                }
            }
            Ok(())
        }
        "drill-grade" => {
            let move_id: i64 = positional(sub, 0)
                .ok_or_else(|| {
                    "usage: forge drill-grade <MOVE_ID> --rating again|hard|good|easy".to_string()
                })?
                .parse()
                .map_err(|_| "MOVE_ID must be an integer".to_string())?;
            let rating = flag_value(sub, "--rating")
                .ok_or_else(|| "missing --rating again|hard|good|easy".to_string())?;
            let source = flag_value(sub, "--source").unwrap_or_else(|| "cli_drill".to_string());
            let course_id = flag_value(sub, "--course-id");
            let line_id = flag_value(sub, "--line-id");
            let res = svc.grade_move(
                move_id,
                &rating,
                &source,
                course_id.as_deref(),
                line_id.as_deref(),
            )?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!(
                    "Graded #{} ({} / {}) as {} -> reps={}, due={}, stability={}",
                    res.move_id,
                    res.san,
                    res.uci,
                    res.rating,
                    res.new_reps,
                    res.new_due_date,
                    res.new_stability
                        .map(|s| format!("{s:.2}d"))
                        .unwrap_or_else(|| "-".to_string())
                );
            }
            Ok(())
        }
        "import-repertoire" => {
            let path = positional(sub, 0)
                .ok_or_else(|| "usage: forge import-repertoire <PGN_FILE|-> --side White|Black [--chapter-id ID]".to_string())?;
            let side = flag_value(sub, "--side")
                .ok_or_else(|| "missing --side White|Black".to_string())?;
            let chapter_id = flag_value(sub, "--chapter-id");
            let source = flag_value(sub, "--source").unwrap_or_else(|| "pgn".to_string());
            let pgn = read_pgn_source(path)?;
            let res = svc.import_repertoire_pgn(&pgn, &side, chapter_id.as_deref(), &source)?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!(
                    "Imported {} new move(s) and {} named line(s) into {} chapter {}.",
                    res.new_edges, res.named_lines, res.side, res.chapter_id
                );
            }
            Ok(())
        }
        "games" => {
            let limit = flag_value(sub, "--limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(25);
            let games = svc.list_games(limit)?;
            if opts.json {
                print_json(&games)?;
            } else if games.is_empty() {
                println!("No games stored yet.");
            } else {
                for g in &games {
                    let acc = g
                        .accuracy_overall
                        .map(|a| format!("{a:.0}%"))
                        .unwrap_or_else(|| "-".to_string());
                    println!(
                        "  {}  {} vs {} ({})  acc={}  plies={}/{}",
                        g.id,
                        g.white,
                        g.black,
                        g.result.as_deref().unwrap_or("*"),
                        acc,
                        g.analyzed_plies,
                        g.total_plies
                    );
                }
            }
            Ok(())
        }
        "import-game" => {
            let path = positional(sub, 0).ok_or_else(|| {
                "usage: forge import-game <PGN_FILE|-> [--analyze] [--depth N]".to_string()
            })?;
            let analyze = has_flag(sub, "--analyze");
            let depth = flag_value(sub, "--depth")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(8);
            let pgn = read_pgn_source(path)?;
            let game_id = svc.ingest_pgn_game(&pgn, "CLI Import")?;
            if analyze {
                let summary = svc.analyze_game(&game_id, depth)?;
                if opts.json {
                    print_json(&summary)?;
                } else {
                    println!(
                        "Imported & analyzed {} ({}/{} plies, overall accuracy {:?}, {} mistake line(s))",
                        summary.game_id,
                        summary.classified_plies,
                        summary.total_plies,
                        summary.accuracy_overall,
                        summary.mistake_lines_created
                    );
                }
            } else if opts.json {
                print_json(&serde_json::json!({ "game_id": game_id, "analyzed": false }))?;
            } else {
                println!("Imported game: {game_id}");
            }
            Ok(())
        }
        "analyze-game" => {
            let game_id = positional(sub, 0)
                .ok_or_else(|| "usage: forge analyze-game <GAME_ID> [--depth N]".to_string())?;
            let depth = flag_value(sub, "--depth")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(8);
            let summary = svc.analyze_game(game_id, depth)?;
            if opts.json {
                print_json(&summary)?;
            } else {
                println!(
                    "Analyzed {} ({}/{} plies) — overall={:?}, opening={:?}, middle={:?}, endgame={:?}, mistake_lines={}",
                    summary.game_id,
                    summary.classified_plies,
                    summary.total_plies,
                    summary.accuracy_overall,
                    summary.accuracy_opening,
                    summary.accuracy_middlegame,
                    summary.accuracy_endgame,
                    summary.mistake_lines_created
                );
                if let Some(notice) = &summary.engine_notice {
                    println!("  Note: {notice}");
                }
            }
            Ok(())
        }
        "review-game" => {
            let game_id = positional(sub, 0)
                .ok_or_else(|| "usage: forge review-game <GAME_ID>".to_string())?;
            let review = svc.get_game_review(game_id)?;
            if opts.json {
                print_json(&review)?;
            } else {
                println!(
                    "{} vs {} ({})  overall={:?}",
                    review.white,
                    review.black,
                    review.result.as_deref().unwrap_or("*"),
                    review.accuracy_overall
                );
                for p in &review.plies {
                    let cls = p.mistake_class.as_deref().unwrap_or("-");
                    let loss = p
                        .centipawn_loss
                        .map(|l| format!("-{l}cp"))
                        .unwrap_or_else(|| "-".to_string());
                    let best = p
                        .best_move_san
                        .as_deref()
                        .or(p.best_move_uci.as_deref())
                        .unwrap_or("-");
                    let motif = p.tactical_theme.as_deref().unwrap_or("");
                    println!(
                        "  {:>3}. {:<7} {:<10} {:<7} best={:<7} {}",
                        p.ply, p.played_san, cls, loss, best, motif
                    );
                }
            }
            Ok(())
        }
        "evaluate" => {
            let fen = positional(sub, 0).ok_or_else(|| {
                "usage: forge evaluate <FEN> [--depth N] [--multipv N]".to_string()
            })?;
            let depth = flag_value(sub, "--depth")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(12);
            let multipv = flag_value(sub, "--multipv")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(3);
            let eval = svc.evaluate_fen(fen, depth, multipv)?;
            if opts.json {
                print_json(&eval)?;
            } else {
                println!(
                    "Best move: {} ({}) [{} to move]",
                    eval.bestmove_san.as_deref().unwrap_or(&eval.bestmove_uci),
                    eval.bestmove_uci,
                    eval.side_to_move
                );
                for l in &eval.lines {
                    println!(
                        "  PV{} (d{}): {:>6}  {}",
                        l.multipv,
                        l.depth,
                        l.score_display,
                        l.pv_san.join(" ")
                    );
                }
                if let Some(notice) = &eval.engine_notice {
                    println!("  Note: {notice}");
                }
            }
            Ok(())
        }
        "scrutinize" => {
            let fen = positional(sub, 0).ok_or_else(|| {
                "usage: forge scrutinize <FEN> <PLAYED_UCI> <BEST_UCI>".to_string()
            })?;
            let played = positional(sub, 1).ok_or_else(|| {
                "usage: forge scrutinize <FEN> <PLAYED_UCI> <BEST_UCI>".to_string()
            })?;
            let best = positional(sub, 2).ok_or_else(|| {
                "usage: forge scrutinize <FEN> <PLAYED_UCI> <BEST_UCI>".to_string()
            })?;
            let report = svc.scrutinize(fen, played, best)?;
            if opts.json {
                print_json(&report)?;
            } else {
                println!("Motif: {}", report.primary_motif);
                if !report.secondary_motifs.is_empty() {
                    println!("Secondary: {}", report.secondary_motifs.join(", "));
                }
                println!("Note: {}", report.note);
            }
            Ok(())
        }
        "import-puzzle-db" => {
            use forge_core::puzzle_import::{
                default_puzzle_db_path, import_puzzle_db, ImportOptions,
            };
            let file = flag_value(sub, "--file")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(default_puzzle_db_path);
            let mut o = ImportOptions::default();
            if let Some(v) = parse_flag::<usize>(sub, "--max")? {
                o.max_total = v;
            }
            if let Some(v) = parse_flag::<usize>(sub, "--per-bucket")? {
                o.per_bucket = v;
            }
            if let Some(v) = parse_flag::<i32>(sub, "--min-rating")? {
                o.min_rating = v;
            }
            if let Some(v) = parse_flag::<i32>(sub, "--max-rating")? {
                o.max_rating = v;
            }
            if let Some(t) = flag_value(sub, "--themes") {
                o.themes = t
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            let quiet = opts.json;
            let mut last = String::new();
            let summary = import_puzzle_db(&mut svc.db, &file, &o, &mut |p| {
                let line = p.status_line();
                if !quiet && line != last {
                    eprint!("\r{line:<100}");
                    last = line;
                }
            })?;
            if !quiet {
                eprintln!();
            }
            if opts.json {
                print_json(&serde_json::json!({
                    "rows_scanned": summary.rows_scanned,
                    "passed_filter": summary.passed_filter,
                    "already_stored": summary.already_stored,
                    "strata": summary.strata,
                    "unreadable": summary.unreadable,
                    "inserted": summary.inserted,
                    "seconds": summary.elapsed.as_secs_f64(),
                    "by_primary_theme": summary.by_theme,
                }))?;
            } else {
                println!("{}", summary.describe());
                println!("  themes covered: {}", summary.by_theme.len());
                for (src, n) in svc.db.puzzle_source_counts()? {
                    println!("  library: {src:<10} {n}");
                }
            }
            Ok(())
        }
        "make-game-puzzles" => {
            let limit = parse_flag::<usize>(sub, "--limit")?;
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let human = !opts.json;
            let mut last = String::new();
            let summary = svc.make_game_puzzles(
                &forge_core::game_puzzles::MakeOptions {
                    limit,
                    ..Default::default()
                },
                &cancel,
                |p| {
                    if human && p.message != last {
                        eprintln!("[{}/{}] {}", p.games_done, p.games_total, p.message);
                        last = p.message.clone();
                    }
                },
            )?;
            if opts.json {
                print_json(&summary)?;
            } else {
                println!("{}", summary.status_line());
                println!(
                    "  games considered {} | scanned now {} (analyzed {}) | already scanned {} | user side unknown {}",
                    summary.games_considered,
                    summary.games_scanned,
                    summary.games_analyzed,
                    summary.games_already_scanned,
                    summary.games_no_side
                );
                println!(
                    "  candidates {} | new puzzles {} | own puzzles total {}",
                    summary.candidates, summary.new_puzzles, summary.total_own_puzzles
                );
            }
            Ok(())
        }
        "puzzles" => {
            let subcmd = positional(sub, 0).unwrap_or("next");
            match subcmd {
                "status" => {
                    let st = svc.puzzle_stats()?;
                    if opts.json {
                        print_json(&st)?;
                    } else {
                        println!("Puzzle queue (FSRS)");
                        println!("  Total puzzles:  {}", st.total_puzzles);
                        println!("  Attempted:      {}", st.attempted);
                        println!("  Due today:      {}", st.due_today);
                        println!("  New available:  {}", st.new_available);
                        println!("  Learning:       {}", st.learning);
                        println!("  Mature:         {}", st.mature);
                        println!("  Lapsed:         {}", st.lapsed);
                        println!(
                            "  Next due:       {}",
                            st.next_due_date.as_deref().unwrap_or("-")
                        );
                        println!("  Puzzle rating:  {}", st.puzzle_rating);
                        println!(
                            "  Top motif:      {}",
                            st.top_motif.as_deref().unwrap_or("-")
                        );
                    }
                    Ok(())
                }
                "next" => {
                    let max_diff = parse_flag::<i32>(sub, "--max-difficulty")?;
                    if has_flag(sub, "--weakness-matched") {
                        let p = svc.next_weakness_matched_puzzle(max_diff)?;
                        if opts.json {
                            print_json(&p)?;
                        } else {
                            print_puzzle_view(&p);
                        }
                        return Ok(());
                    }
                    let exclude = parse_exclude(sub);
                    let sp = svc.next_scheduled_puzzle(max_diff, &exclude)?;
                    if opts.json {
                        print_json(&sp)?;
                    } else {
                        print_puzzle_view(&sp.puzzle);
                        println!(
                            "  Reason: {} | due: {} | stability: {} | reps: {}",
                            sp.reason,
                            sp.due_date.as_deref().unwrap_or("-"),
                            sp.stability
                                .map(|s| format!("{s:.1}d"))
                                .unwrap_or_else(|| "-".to_string()),
                            sp.reps
                        );
                    }
                    Ok(())
                }
                "check" => {
                    const USAGE: &str =
                        "usage: forge puzzles check <PUZZLE_ID> <UCI_MOVES...> [--elapsed SECS]";
                    let puzzle_id = positional(sub, 1).ok_or_else(|| USAGE.to_string())?;
                    let moves = positionals(sub, 2);
                    if moves.is_empty() {
                        return Err("provide at least one UCI move".to_string());
                    }
                    let elapsed = parse_flag::<u64>(sub, "--elapsed")?;
                    let res = mcp::check_puzzle_value(svc, puzzle_id, &moves, elapsed)?;
                    if opts.json {
                        print_json(&res)?;
                    } else {
                        let solved = res["solved"].as_bool().unwrap_or(false);
                        let solution = res["expected_solution_san"]
                            .as_str()
                            .or_else(|| res["expected_solution_uci"].as_str())
                            .unwrap_or("-");
                        println!(
                            "{}: {} | solution: {} | new rating: {}",
                            puzzle_id,
                            if solved { "SOLVED" } else { "INCORRECT" },
                            solution,
                            res["new_rating"]
                        );
                        println!(
                            "  FSRS: rated {} | next due: {} | stability: {} | reps: {}",
                            res["fsrs_rating"].as_str().unwrap_or("-"),
                            res["next_due_date"].as_str().unwrap_or("-"),
                            res["stability"]
                                .as_f64()
                                .map(|s| format!("{s:.1}d"))
                                .unwrap_or_else(|| "-".to_string()),
                            res["reps"]
                        );
                    }
                    Ok(())
                }
                other => Err(format!(
                    "unknown puzzles subcommand '{other}' (expected status|next|check)"
                )),
            }
        }
        "gaps" => {
            use forge_core::{insights, insights_net as net};
            let side = flag_value(sub, "--side").unwrap_or_else(|| "White".to_string());
            let token = std::env::var("LICHESS_API_KEY").unwrap_or_default();
            let user = std::env::var("LICHESS_USERNAME").unwrap_or_default();
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let manual = flag_value(sub, "--rating").and_then(|v| v.parse().ok());
            let info = net::resolve_rating(&svc.db, &token, &user, manual, &cancel);
            let opts = net::GapOptions {
                side: side.clone(),
                course_id: flag_value(sub, "--course"),
                min_move_pct: flag_value(sub, "--min-pct")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(insights::DEFAULT_MIN_MOVE_PCT),
                max_requests: flag_value(sub, "--max-requests")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(insights::DEFAULT_MAX_REQUESTS),
                ratings: insights::rating_buckets(info.rating),
                token,
            };
            let top: usize = flag_value(sub, "--top")
                .and_then(|v| v.parse().ok())
                .unwrap_or(10);
            let run = net::run_gap_finder(&svc.db, &opts, &cancel, &mut |_| true)?;
            println!(
                "{side}: rating {} ({}), range {}, {} gaps, {} network requests, {} positions{}",
                info.rating,
                info.source,
                run.range_label,
                run.report.gaps.len(),
                run.report.requests,
                run.report.positions_queried,
                run.report
                    .error
                    .as_ref()
                    .map(|e| format!(", error: {e}"))
                    .unwrap_or_default()
            );
            for g in run.report.gaps.iter().take(top) {
                println!("  {}", g.describe(&run.range_label));
            }
            Ok(())
        }
        "explore" => {
            // An unquoted FEN arrives as several positionals; rejoin them so the side to
            // move, castling and en-passant fields are never silently dropped.
            let joined = positionals(sub, 0).join(" ");
            let fen = mcp::resolve_fen_arg((!joined.is_empty()).then_some(joined.as_str()));
            let side = flag_value(sub, "--side").unwrap_or_else(|| "White".to_string());
            let report = svc.explore_position(&fen, &side)?;
            if opts.json {
                print_json(&report)?;
            } else {
                println!(
                    "Position: {}  ({} repertoire: {})",
                    report.fen,
                    report.side,
                    report.opening_name.as_deref().unwrap_or("unnamed")
                );
                if !report.tree_available {
                    println!("  (no opening tree imported; showing repertoire moves only)");
                }
                println!(
                    "  {:<8} {:>9}  {:>5} {:>5} {:>5}  {:<4} OPENING",
                    "MOVE", "GAMES", "W%", "D%", "B%", "REP"
                );
                for m in &report.moves {
                    println!(
                        "  {:<8} {:>9}  {:>5.1} {:>5.1} {:>5.1}  {:<4} {}",
                        m.san,
                        m.master_games,
                        m.white_pct,
                        m.draw_pct,
                        m.black_pct,
                        if m.in_repertoire { "[*]" } else { "" },
                        m.opening_name.as_deref().unwrap_or("")
                    );
                }
                if report.moves.is_empty() {
                    println!("  (no moves)");
                }
            }
            Ok(())
        }
        "adopt" => {
            const USAGE: &str =
                "usage: forge adopt --side White|Black --move UCI [--chapter ID] [UCI_PATH...]";
            let side = flag_value(sub, "--side").ok_or_else(|| USAGE.to_string())?;
            let uci = flag_value(sub, "--move").ok_or_else(|| USAGE.to_string())?;
            let chapter = flag_value(sub, "--chapter");
            let path = positionals(sub, 0);
            let res = svc.adopt_explorer_move(&path, &uci, &side, chapter.as_deref())?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!(
                    "Adopted {} (move #{}) -> {} | {} new edge(s){}",
                    res.san,
                    res.move_id,
                    res.child_fen,
                    res.new_edges,
                    res.course_line_id
                        .as_deref()
                        .map(|l| format!(" | course line {l}"))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        "engine" => {
            let report = mcp::engine_report(svc);
            if opts.json {
                print_json(&report)?;
            } else {
                println!(
                    "Configured engine: {} ({})",
                    report["configured_path"].as_str().unwrap_or("-"),
                    if report["configured_exists"].as_bool().unwrap_or(false) {
                        "exists"
                    } else {
                        "not found on disk"
                    }
                );
                if report["probe"]["ok"].as_bool().unwrap_or(false) {
                    println!(
                        "  Probe: {} ({})",
                        report["probe"]["name"].as_str().unwrap_or("-"),
                        if report["probe"]["is_mock"].as_bool().unwrap_or(false) {
                            "mock"
                        } else {
                            "real"
                        }
                    );
                } else {
                    println!(
                        "  Probe failed: {}",
                        report["probe"]["error"].as_str().unwrap_or("unknown error")
                    );
                }
                println!(
                    "  Discovered Stockfish: {}",
                    report["discovered_stockfish"].as_str().unwrap_or("none")
                );
                println!("  Candidate paths:");
                for c in report["candidates"].as_array().into_iter().flatten() {
                    println!(
                        "    [{}] {}",
                        if c["exists"].as_bool().unwrap_or(false) {
                            "x"
                        } else {
                            " "
                        },
                        c["path"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        other => Err(format!("unknown command '{other}' (run `forge --help`)")),
    }
}

fn read_pgn_source(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed reading stdin: {e}"))?;
        Ok(buf)
    } else {
        forge_core::textfix::read_text_file(std::path::Path::new(path))
    }
}

fn print_puzzle_view(p: &forge_core::service::PuzzleView) {
    println!("Puzzle {} (rating {}, {})", p.id, p.difficulty, p.theme);
    println!("  FEN: {}", p.fen);
    println!(
        "  {} to move ({} move(s) to find)",
        p.side_to_move, p.solver_moves_count
    );
}

/// Parse an optional numeric flag; a present-but-invalid value is an error.
fn parse_flag<T: std::str::FromStr>(args: &[String], flag: &str) -> Result<Option<T>, String> {
    match flag_value(args, flag) {
        None => Ok(None),
        Some(v) => v
            .parse::<T>()
            .map(Some)
            .map_err(|_| format!("invalid value '{v}' for {flag}")),
    }
}

/// `--exclude id1,id2` -> list of IDs.
fn parse_exclude(args: &[String]) -> Vec<String> {
    flag_value(args, "--exclude")
        .map(|v| {
            v.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// All positional arguments from index `start` onward.
fn positionals(args: &[String], start: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut n = start;
    while let Some(p) = positional(args, n) {
        out.push(p.to_string());
        n += 1;
    }
    out
}

fn print_json<T: Serialize>(value: &T) -> Result<(), String> {
    let s = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    println!("{s}");
    Ok(())
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let mut i = 0usize;
    while let Some(arg) = args.get(i) {
        if arg == flag {
            return args.get(i + 1).cloned();
        }
        i += 1;
    }
    None
}

fn positional(args: &[String], n: usize) -> Option<&str> {
    let mut seen = 0usize;
    let mut i = 0usize;
    while let Some(arg) = args.get(i) {
        if matches!(
            arg.as_str(),
            "--side"
                | "--search"
                | "--limit"
                | "--limit-games"
                | "--mode"
                | "--description"
                | "--tags"
                | "--out"
                | "--rating"
                | "--source"
                | "--course-id"
                | "--line-id"
                | "--chapter-id"
                | "--depth"
                | "--multipv"
                | "--max-difficulty"
                | "--file"
                | "--max"
                | "--per-bucket"
                | "--min-rating"
                | "--max-rating"
                | "--themes"
                | "--elapsed"
                | "--exclude"
                | "--move"
                | "--chapter"
                | "--title"
                | "--index"
                | "--pgn-dir"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with("--") {
            i += 1;
            continue;
        }
        if seen == n {
            return Some(arg.as_str());
        }
        seen += 1;
        i += 1;
    }
    None
}

fn print_help() {
    println!(
        "forge — Grandmaster Forge CLI & MCP Server\n\n\
         GLOBAL OPTIONS:\n\
           --db <PATH>         SQLite database path (default: $FORGE_DB or ./forge.db)\n\
           --stockfish <PATH>  Stockfish UCI binary path (default: $STOCKFISH_PATH or auto-detect)\n\
           --json              Emit structured JSON output\n\n\
         COMMANDS:\n\
           status                                          Dashboard & weakness summary\n\
           doctor                                          DB integrity, FK, and engine diagnostics\n\
           courses [--side All|White|Black] [--search Q]   List courses with FSRS progress\n\
           course <COURSE_ID>                              Inspect chapters and lines in a course\n\
           create-course <TITLE> --side White|Black [--description DESC] [--tags TAGS]\n\
           rename-course <COURSE_ID> <NEW_TITLE>           Rename an existing course\n\
           delete-course <COURSE_ID>                       Delete a course\n\
           create-chapter <COURSE_ID> <TITLE>              Add a chapter to a course\n\
           export-course <COURSE_ID> [--out FILE]          Export course lines as PGN\n\
           smart-session [--course-id ID] [--mode review_due|learn_new|mistakes] [--limit N]\n\
           deviations [--limit-games N]                    Opening deviation & opponent novelty report\n\
           lookup <FEN> [--side White|Black]               Transposition-aware repertoire lookup\n\
           due [--side ...] [--mistakes-only] [--limit N]  List due FSRS moves\n\
           drill-grade <MOVE_ID> --rating again|hard|good|easy  Grade a move via FSRS\n\
           import-repertoire <PGN|-> --side White|Black [--chapter-id ID]\n\
           import-study <ID|URL|FILE.pgn> [--side White|Black|auto] [--title T]  Lichess study -> one course\n\
           import-study-dir <DIR> [--index FILE.json]      Import every study PGN in a folder\n\
           repair-text [--pgn-dir DIR]... [--dry-run]      Fix damaged accents/dashes in course text\n\
           curate-report [--out FILE]                      Write docs/content/course-reconciliation.md\n\
           curate-apply [--dry-run|--undo]                 Fill gaps, add bulk-only courses, tag duplicates\n\
           games [--limit N]                               List stored games\n\
           import-game <PGN|-> [--analyze] [--depth N]     Import (and optionally analyze) a game\n\
           analyze-game <GAME_ID> [--depth N]              Run Stockfish + Tactical Scrutinizer + Mistake Tree\n\
           review-game <GAME_ID>                           Show per-ply review & tactical motifs\n\
           evaluate <FEN> [--depth N] [--multipv N]        Stockfish MultiPV evaluation\n\
           scrutinize <FEN> <PLAYED_UCI> <BEST_UCI>        Deterministic tactical motif diagnosis\n\
           import-puzzle-db [--file PATH] [--max N] [--per-bucket N] [--min-rating R] [--max-rating R] [--themes a,b]\n\
                                                           Import a stratified sample of the Lichess puzzle database (.csv/.csv.zst)\n\
           puzzles status                                  FSRS puzzle queue: due/new/learning/mature, next due\n\
           puzzles next [--max-difficulty N] [--exclude ID,ID] [--weakness-matched]\n\
                                                           Next puzzle by FSRS schedule (reason/due/stability/reps)\n\
           puzzles check <PUZZLE_ID> <UCI_MOVES...> [--elapsed SECS]\n\
                                                           Check & record an FSRS attempt (>30s = Hard)\n\
           gaps [--side White|Black] [--course ID] [--min-pct 5] [--max-requests 200] [--rating N] [--top 10]\n\
                                                           Opening Insights: unprepared frequent opponent moves (Lichess explorer)\n\
            }
            Ok(())
        }
           make-game-puzzles [--limit N]                   Turn your own blunders into puzzles (analyzes new games; N = newest games)
           explore [<FEN>|startpos] [--side White|Black]   Opening explorer: master stats merged with repertoire\n\
           adopt --side White|Black --move UCI [--chapter ID] [UCI_PATH...]\n\
                                                           Adopt an explored move; UCI_PATH = moves from the start\n\
                                                           position to the explored position (omit for start)\n\
           engine                                          Stockfish discovery: configured path, probe, candidates\n\
           mcp                                             Start MCP JSON-RPC 2.0 server over stdio"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positional_skips_flags_and_flag_values() {
        let args: Vec<String> = [
            "--side",
            "White",
            "pos0",
            "--mistakes-only",
            "--limit",
            "10",
            "--mode",
            "learn_new",
            "--description",
            "My course",
            "--tags",
            "e4,italian",
            "--out",
            "out.pgn",
            "--limit-games",
            "25",
            "--weakness-matched",
            "pos1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(positional(&args, 0), Some("pos0"));
        assert_eq!(positional(&args, 1), Some("pos1"));
        assert_eq!(positional(&args, 2), None);
        assert_eq!(flag_value(&args, "--side").as_deref(), Some("White"));
        assert_eq!(flag_value(&args, "--mode").as_deref(), Some("learn_new"));
        assert_eq!(
            flag_value(&args, "--description").as_deref(),
            Some("My course")
        );
        assert_eq!(flag_value(&args, "--tags").as_deref(), Some("e4,italian"));
        assert_eq!(flag_value(&args, "--out").as_deref(), Some("out.pgn"));
        assert_eq!(flag_value(&args, "--limit-games").as_deref(), Some("25"));
        assert!(has_flag(&args, "--mistakes-only"));
        assert!(has_flag(&args, "--weakness-matched"));
    }

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_puzzle_flags() {
        let a = v(&["next", "--max-difficulty", "1500", "--exclude", "a, b,,c"]);
        assert_eq!(parse_flag::<i32>(&a, "--max-difficulty"), Ok(Some(1500)));
        assert_eq!(parse_exclude(&a), vec!["a", "b", "c"]);
        assert_eq!(positional(&a, 0), Some("next"));
        assert_eq!(positional(&a, 1), None);
        let c = v(&["check", "pz1", "e2e4", "e7e5", "--elapsed", "45"]);
        assert_eq!(positional(&c, 1), Some("pz1"));
        assert_eq!(positionals(&c, 2), vec!["e2e4", "e7e5"]);
        assert_eq!(parse_flag::<u64>(&c, "--elapsed"), Ok(Some(45)));
        assert!(parse_flag::<u64>(&v(&["--elapsed", "x"]), "--elapsed").is_err());
        assert_eq!(parse_flag::<u64>(&v(&[]), "--elapsed"), Ok(None));
        assert!(parse_exclude(&v(&["next"])).is_empty());
    }

    #[test]
    fn parses_explore_and_adopt_args() {
        let e = v(&[
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "--side",
            "Black",
        ]);
        assert_eq!(
            positional(&e, 0),
            Some("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1")
        );
        assert_eq!(flag_value(&e, "--side").as_deref(), Some("Black"));
        assert!(mcp::resolve_fen_arg(None).starts_with("rnbqkbnr/pppppppp"));
        assert!(mcp::resolve_fen_arg(Some("StartPos")).starts_with("rnbqkbnr/pppppppp"));
        assert_eq!(
            mcp::resolve_fen_arg(Some("8/8/8/8/8/8/8/K6k w - - 0 1")),
            "8/8/8/8/8/8/8/K6k w - - 0 1"
        );

        let a = v(&[
            "--side",
            "White",
            "--chapter",
            "ch1",
            "e2e4",
            "e7e5",
            "--move",
            "g1f3",
        ]);
        assert_eq!(flag_value(&a, "--move").as_deref(), Some("g1f3"));
        assert_eq!(flag_value(&a, "--chapter").as_deref(), Some("ch1"));
        assert_eq!(positionals(&a, 0), vec!["e2e4", "e7e5"]);
    }

    fn test_svc() -> ForgeService {
        use db_manager::{SqliteStore, TrainingStore};
        let mut db = SqliteStore::new_in_memory().unwrap();
        db.bootstrap().unwrap();
        db.run_migrations().unwrap();
        ForgeService::from_store(db, ":memory:", "mock-stockfish")
    }

    #[test]
    fn dispatch_new_commands_roundtrip() {
        let mut svc = test_svc();
        let opts = GlobalOpts {
            db_path: ":memory:".into(),
            stockfish: None,
            json: true,
        };
        let run = |svc: &mut ForgeService, cmd: &str, a: &[&str]| dispatch(svc, &opts, cmd, &v(a));
        assert!(run(&mut svc, "puzzles", &["status"]).is_ok());
        assert!(
            run(&mut svc, "puzzles", &["next"]).is_err(),
            "no puzzles -> error"
        );
        assert!(run(&mut svc, "puzzles", &["check", "nope", "e2e4"]).is_err());
        assert!(
            run(&mut svc, "puzzles", &["check", "pz"]).is_err(),
            "needs a move"
        );
        assert!(run(
            &mut svc,
            "puzzles",
            &["check", "pz", "e2e4", "--elapsed", "x"]
        )
        .is_err());
        assert!(run(&mut svc, "puzzles", &["bogus"]).is_err());
        assert!(run(&mut svc, "make-game-puzzles", &["--limit", "5"]).is_ok());
        assert!(run(&mut svc, "make-game-puzzles", &["--limit", "x"]).is_err());
        assert!(run(&mut svc, "explore", &["startpos", "--side", "White"]).is_ok());
        assert!(run(&mut svc, "explore", &["startpos", "--side", "Purple"]).is_err());
        assert!(
            run(&mut svc, "adopt", &["--side", "White"]).is_err(),
            "needs --move"
        );
        assert!(run(&mut svc, "adopt", &["--side", "White", "--move", "e2e4"]).is_ok());
        assert!(run(
            &mut svc,
            "adopt",
            &["--side", "White", "--move", "e2e4", "e2e4"]
        )
        .is_err());
        assert!(run(&mut svc, "engine", &[]).is_ok());
    }
}
