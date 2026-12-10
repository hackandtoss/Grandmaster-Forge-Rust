//! Model Context Protocol (MCP) JSON-RPC 2.0 stdio server for Grandmaster Forge.
//!
//! Speaks newline-delimited JSON-RPC 2.0 over stdin/stdout (never writes logs to stdout).
//! Exposes read/write repertoire, FSRS drill grading, Stockfish evaluation, deterministic
//! Tactical Scrutinizer, game review, puzzle checking, and health diagnostics as MCP tools
//! and resources.

use forge_core::service::ForgeService;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// FEN for an explorer argument: empty / `startpos` mean the standard start position.
pub(crate) fn resolve_fen_arg(fen: Option<&str>) -> String {
    match fen.map(str::trim) {
        None | Some("") => START_FEN.to_string(),
        Some(f) if f.eq_ignore_ascii_case("startpos") => START_FEN.to_string(),
        Some(f) => f.to_string(),
    }
}

/// Engine discovery report: the service's configured engine, a UCI probe of it, and
/// every candidate path with an `exists` flag.
pub(crate) fn engine_report(service: &ForgeService) -> Value {
    let configured = service.stockfish_path.clone();
    let probe = match engine_controller::probe_engine(&configured) {
        Ok(info) => json!({
            "ok": true, "path": info.path, "name": info.name, "is_mock": info.is_mock
        }),
        Err(e) => json!({ "ok": false, "error": e }),
    };
    let candidates: Vec<Value> = engine_controller::stockfish_candidate_paths()
        .iter()
        .map(|p| json!({ "path": p.to_string_lossy(), "exists": p.is_file() }))
        .collect();
    let discovered =
        engine_controller::discover_stockfish().map(|p| p.to_string_lossy().to_string());
    json!({
        "configured_path": configured,
        "configured_exists": std::path::Path::new(&configured).is_file(),
        "probe": probe,
        "discovered_stockfish": discovered,
        "candidates": candidates
    })
}

/// Check a puzzle (recording the FSRS attempt) and return the check result enriched with
/// the puzzle's replayed card state (next due date, stability, reps, last FSRS rating).
pub(crate) fn check_puzzle_value(
    service: &mut ForgeService,
    puzzle_id: &str,
    moves: &[String],
    elapsed_secs: Option<u64>,
) -> Result<Value, String> {
    let res = service.check_puzzle_timed(puzzle_id, moves, elapsed_secs)?;
    let mut value = serde_json::to_value(&res).map_err(|e| e.to_string())?;
    let events = service
        .db
        .get_review_events_for_target("puzzle", puzzle_id)?;
    let fsrs_rating = events.first().map(|e| match e.rating {
        1 => "again",
        2 => "hard",
        3 => "good",
        _ => "easy",
    });
    let history: Vec<(String, forge_core::fsrs::Rating)> = events
        .iter()
        .rev()
        .filter_map(|e| {
            let r = match e.rating {
                1 => forge_core::fsrs::Rating::Again,
                2 => forge_core::fsrs::Rating::Hard,
                3 => forge_core::fsrs::Rating::Good,
                4 => forge_core::fsrs::Rating::Easy,
                _ => return None,
            };
            Some((e.created_at.clone(), r))
        })
        .collect();
    let card = forge_core::fsrs::replay_reviews(&history);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("fsrs_rating".into(), json!(fsrs_rating));
        obj.insert(
            "next_due_date".into(),
            json!(card.as_ref().map(|c| c.due_date.clone())),
        );
        obj.insert(
            "stability".into(),
            json!(card.as_ref().map(|c| c.stability)),
        );
        obj.insert("reps".into(), json!(card.as_ref().map(|c| c.reps)));
    }
    Ok(value)
}

pub fn serve_stdio(service: &mut ForgeService) -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve_reader_writer(service, stdin.lock(), stdout.lock())
}

pub fn serve_reader_writer<R: BufRead, W: Write>(
    service: &mut ForgeService,
    reader: R,
    mut writer: W,
) -> Result<(), String> {
    for line_res in reader.lines() {
        let line = line_res.map_err(|e| format!("stdin read error: {e}"))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                write_json_line(&mut writer, &err_resp)?;
                continue;
            }
        };
        if let Some(resp) = handle_request(service, &req) {
            write_json_line(&mut writer, &resp)?;
        }
    }
    Ok(())
}

fn write_json_line<W: Write>(writer: &mut W, value: &Value) -> Result<(), String> {
    let serialized = serde_json::to_string(value).map_err(|e| e.to_string())?;
    writeln!(writer, "{serialized}").map_err(|e| format!("stdout write error: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("stdout flush error: {e}"))
}

pub fn handle_request(service: &mut ForgeService, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // JSON-RPC notifications have no `id` and must NOT produce a response.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap_or(Value::Null);

    let response = match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            ok_response(
                id,
                json!({
                    "protocolVersion": client_ver,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "grandmaster-forge",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Grandmaster Forge chess repertoire, FSRS spaced repetition, Stockfish game analysis, and deterministic tactical scrutinizer. Always use forge_evaluate_fen or forge_analyze_game for chess evaluation truth (never invent engine evaluations)."
                }),
            )
        }
        "ping" => ok_response(id, json!({})),
        "tools/list" => ok_response(id, json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match dispatch_tool(service, name, &args) {
                Ok(payload) => {
                    let text = serde_json::to_string_pretty(&payload)
                        .unwrap_or_else(|_| payload.to_string());
                    ok_response(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": payload,
                            "isError": false
                        }),
                    )
                }
                Err(err_msg) => ok_response(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": err_msg }],
                        "isError": true
                    }),
                ),
            }
        }
        "resources/list" => ok_response(id, json!({ "resources": resource_definitions() })),
        "resources/read" => {
            let uri = params
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match read_resource(service, uri) {
                Ok(payload) => {
                    let text = serde_json::to_string_pretty(&payload)
                        .unwrap_or_else(|_| payload.to_string());
                    ok_response(
                        id,
                        json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": "application/json",
                                "text": text
                            }]
                        }),
                    )
                }
                Err(msg) => err_response(id, -32602, msg),
            }
        }
        _ => err_response(id, -32601, format!("Method not found: {method}")),
    };

    Some(response)
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn err_response(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn resource_definitions() -> Value {
    json!([
        {
            "uri": "forge://dashboard",
            "name": "Training Dashboard",
            "description": "Live FSRS due queue counts, recommended next training mode, puzzle rating, and weakness profile.",
            "mimeType": "application/json"
        },
        {
            "uri": "forge://courses",
            "name": "Opening Course Catalog",
            "description": "All opening courses with FSRS mastered, learned, due, and weak line counts.",
            "mimeType": "application/json"
        },
        {
            "uri": "forge://doctor",
            "name": "Database & Engine Health",
            "description": "SQLite integrity_check, foreign_key_check, table counts, and detected Stockfish binary.",
            "mimeType": "application/json"
        },
        {
            "uri": "forge://puzzles/stats",
            "name": "Puzzle Scheduling Stats",
            "description": "FSRS puzzle queue: total, attempted, due today, new available, learning/mature/lapsed counts, next due date, puzzle rating, top weakness motif.",
            "mimeType": "application/json"
        },
        {
            "uri": "forge://deviations",
            "name": "Opening Deviation & Novelty Report",
            "description": "Most frequent user repertoire deviations and opponent opening novelties across recent games.",
            "mimeType": "application/json"
        }
    ])
}

fn read_resource(service: &ForgeService, uri: &str) -> Result<Value, String> {
    match uri {
        "forge://dashboard" => serde_json::to_value(service.status()?).map_err(|e| e.to_string()),
        "forge://courses" => {
            serde_json::to_value(service.list_courses(None, None)?).map_err(|e| e.to_string())
        }
        "forge://doctor" => serde_json::to_value(service.doctor()?).map_err(|e| e.to_string()),
        "forge://puzzles/stats" => {
            serde_json::to_value(service.puzzle_stats()?).map_err(|e| e.to_string())
        }
        "forge://deviations" => {
            serde_json::to_value(service.opening_deviation_report(50)?).map_err(|e| e.to_string())
        }
        _ => Err(format!("Unknown resource URI: {uri}")),
    }
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "forge_status",
            "description": "Get dashboard summary: due FSRS opening moves, due mistake-tree corrections, unreviewed games, puzzle rating, next recommended training mode, and weakness focus.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "forge_list_courses",
            "description": "List opening repertoire courses with FSRS mastery, due, and weak line counts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "side": { "type": "string", "enum": ["All", "White", "Black"], "description": "Filter by side (default All)." },
                    "search": { "type": "string", "description": "Optional case-insensitive title/tag substring filter." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "forge_get_course",
            "description": "Inspect a course's chapters, named lines, ply counts, and FSRS statuses (Undiscovered, Learning, Learned, Mastered, Review Due, Weak).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": { "type": "string", "description": "Course ID from forge_list_courses." }
                },
                "required": ["course_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_create_course",
            "description": "Create a new opening repertoire course with a default 'Main' chapter.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Course title." },
                    "side": { "type": "string", "enum": ["White", "Black", "Mixed"], "description": "Repertoire side." },
                    "description": { "type": "string", "description": "Optional course description." },
                    "tags": { "type": "string", "description": "Optional comma-separated tags." }
                },
                "required": ["title", "side"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_rename_course",
            "description": "Rename an existing opening course.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": { "type": "string", "description": "Course ID to rename." },
                    "new_title": { "type": "string", "description": "New course title." }
                },
                "required": ["course_id", "new_title"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_delete_course",
            "description": "Delete an opening course and its chapters/line links.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": { "type": "string", "description": "Course ID to delete." }
                },
                "required": ["course_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_create_chapter",
            "description": "Create a new chapter inside an existing opening course.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": { "type": "string", "description": "Target course ID." },
                    "title": { "type": "string", "description": "Chapter title." }
                },
                "required": ["course_id", "title"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_export_course_pgn",
            "description": "Export all lines in a course as standard PGN text (with SetUp/FEN headers for non-standard root positions).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": { "type": "string", "description": "Course ID to export." }
                },
                "required": ["course_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_smart_session",
            "description": "Build a prioritized smart training queue of course lines for review_due, learn_new, or mistakes mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": { "type": "string", "description": "Optional course ID filter." },
                    "mode": { "type": "string", "enum": ["review_due", "learn_new", "mistakes"], "description": "Smart session mode." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Maximum lines to return (default 10)." }
                },
                "required": ["mode"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_opening_deviations",
            "description": "Scan recent stored games against the repertoire to report top user opening deviations and opponent novelties.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit_games": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum recent games to scan (default 50)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "forge_lookup_position",
            "description": "Transposition-aware lookup of repertoire moves from a FEN position (normalized with legal en passant).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "fen": { "type": "string", "description": "Full or normalized FEN string." },
                    "side": { "type": "string", "enum": ["White", "Black"], "description": "Optional repertoire side filter." }
                },
                "required": ["fen"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_get_due_moves",
            "description": "Get user-owned repertoire or mistake-tree move edges currently due for FSRS spaced repetition.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "side": { "type": "string", "enum": ["All", "White", "Black"] },
                    "mistakes_only": { "type": "boolean", "description": "If true, return only mistake-tree correction moves." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Maximum rows to return (default 25)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "forge_grade_move",
            "description": "Grade a repertoire move edge via FSRS (Again/Hard/Good/Easy) and record a normalized review event atomically.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "move_id": { "type": "integer", "description": "repertoire_moves.id to grade." },
                    "rating": { "type": "string", "enum": ["again", "hard", "good", "easy"] },
                    "source": { "type": "string", "description": "Review source tag (default 'mcp_drill')." },
                    "course_id": { "type": "string" },
                    "line_id": { "type": "string" }
                },
                "required": ["move_id", "rating"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_import_repertoire_pgn",
            "description": "Import PGN repertoire lines (including nested variations) into the transposition-aware graph and attach named course lines.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pgn": { "type": "string", "description": "Raw PGN text (single or multi-game, variations supported)." },
                    "side": { "type": "string", "enum": ["White", "Black"] },
                    "chapter_id": { "type": "string", "description": "Optional target chapter ID (defaults to Uncategorized chapter for side)." },
                    "source": { "type": "string", "description": "Source label (default 'pgn')." }
                },
                "required": ["pgn", "side"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_list_games",
            "description": "List stored games with metadata, ply counts, analyzed ply counts, and overall accuracy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Max games to return (default 25)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "forge_import_game",
            "description": "Ingest a PGN game into the database and optionally run Stockfish + Tactical Scrutinizer + Mistake Tree analysis.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pgn": { "type": "string", "description": "Full game PGN text." },
                    "analyze": { "type": "boolean", "description": "Run Stockfish analysis immediately (default false)." },
                    "depth": { "type": "integer", "minimum": 1, "maximum": 24, "description": "Engine search depth when analyze=true (default 8)." }
                },
                "required": ["pgn"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_analyze_game",
            "description": "Analyze a stored game with Stockfish/UCI, persist centipawn loss, move classes, best moves, deterministic tactical motifs, phase accuracy, and drillable Mistake Tree course lines.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "game_id": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 1, "maximum": 24, "description": "Engine search depth (default 8)." }
                },
                "required": ["game_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_get_game_review",
            "description": "Get full per-ply game review including SAN, centipawn loss, move class, best move, deterministic tactical motif/note, and phase accuracy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "game_id": { "type": "string" }
                },
                "required": ["game_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_evaluate_fen",
            "description": "Evaluate any legal FEN using Stockfish/UCI (MultiPV) and return exact engine scores plus UCI and SAN principal variations.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "fen": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 1, "maximum": 24, "description": "Search depth (default 12)." },
                    "multipv": { "type": "integer", "minimum": 1, "maximum": 5, "description": "Number of principal variations (default 3)." }
                },
                "required": ["fen"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_scrutinize_mistake",
            "description": "Run the deterministic shakmaty Tactical Scrutinizer on a position (fen, played_uci, best_uci) to classify back-rank weakness, fork, skewer, pin, hanging piece, overloaded defender, or missed forcing move.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "fen": { "type": "string" },
                    "played_uci": { "type": "string" },
                    "best_uci": { "type": "string" }
                },
                "required": ["fen", "played_uci", "best_uci"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_next_puzzle",
            "description": "Fetch a tactical puzzle from the local database (without revealing the solution), optionally matched to the user's top tactical weakness.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "max_difficulty": { "type": "integer", "minimum": 400, "maximum": 3200 },
                    "weakness_matched": { "type": "boolean", "description": "If true, prefer puzzles matching the user's top tactical weakness motif (default false)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "forge_check_puzzle",
            "description": "Validate a sequence of solver UCI moves against a stored puzzle, update puzzle rating, record an FSRS attempt, and return the next due date, stability and reps.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "puzzle_id": { "type": "string" },
                    "moves_uci": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Solver UCI moves only (excluding opponent replies)."
                    },
                    "elapsed_secs": { "type": "integer", "minimum": 0, "description": "Optional solve time in seconds; slower than the puzzle_hesitation_secs setting (30s by default) grades Hard instead of Good in FSRS." }
                },
                "required": ["puzzle_id", "moves_uci"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_puzzle_stats",
            "description": "FSRS puzzle queue statistics: total, attempted, due today, new available, learning/mature/lapsed counts, next due date, puzzle rating, top weakness motif.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "forge_next_scheduled_puzzle",
            "description": "Pick the next puzzle by FSRS policy (due first, weakness-motif first; then new puzzles near the rating; then earliest future due). Solution is not revealed. Returns the puzzle plus reason (due|weakness|new), due_date, stability, reps.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "max_difficulty": { "type": "integer", "minimum": 400, "maximum": 3200 },
                    "exclude_ids": { "type": "array", "items": { "type": "string" }, "description": "Puzzle IDs to skip (e.g. already shown this session)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "forge_explore_position",
            "description": "Opening explorer: master-game move statistics (games, white/draw/black %) from the local opening tree for a position, merged with the user's repertoire moves for a side.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "fen": { "type": "string", "description": "FEN to explore; omit or 'startpos' for the initial position." },
                    "side": { "type": "string", "enum": ["White", "Black"], "description": "Repertoire side to merge in (default White)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "forge_adopt_explorer_move",
            "description": "Adopt an explored move into the repertoire graph for a side (validated with shakmaty); with chapter_id also records a named course line.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path_uci": { "type": "array", "items": { "type": "string" }, "description": "UCI moves from the standard start position to the explored position (empty for the start position)." },
                    "uci": { "type": "string", "description": "The UCI move to adopt (e.g. e2e4)." },
                    "side": { "type": "string", "enum": ["White", "Black"] },
                    "chapter_id": { "type": "string", "description": "Optional chapter ID (from forge_create_chapter / forge_get_course) to also record a named line." }
                },
                "required": ["uci", "side"],
                "additionalProperties": false
            }
        },
        {
            "name": "forge_engine_info",
            "description": "Stockfish discovery report: the configured engine path, a UCI probe (name, is_mock), the auto-discovered real engine, and all candidate paths with an exists flag.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "forge_doctor",
            "description": "Run database integrity_check, foreign_key_check, table counts, and engine availability diagnostics.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }
    ])
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("missing required string argument '{key}'"))
}

/// Optional array of strings; any non-string element is an error (never silently dropped).
fn opt_str_array(args: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("'{key}' must contain only strings"))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(format!("'{key}' must be an array of strings")),
    }
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn dispatch_tool(service: &mut ForgeService, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "forge_status" => serde_json::to_value(service.status()?).map_err(|e| e.to_string()),
        "forge_list_courses" => {
            let side = opt_str(args, "side");
            let search = opt_str(args, "search");
            serde_json::to_value(service.list_courses(side, search)?).map_err(|e| e.to_string())
        }
        "forge_get_course" => {
            let cid = req_str(args, "course_id")?;
            serde_json::to_value(service.get_course_detail(cid)?).map_err(|e| e.to_string())
        }
        "forge_create_course" => {
            let title = req_str(args, "title")?;
            let side = req_str(args, "side")?;
            let description = opt_str(args, "description").unwrap_or("");
            let tags = opt_str(args, "tags").unwrap_or("");
            serde_json::to_value(service.create_course(title, side, description, tags)?)
                .map_err(|e| e.to_string())
        }
        "forge_rename_course" => {
            let cid = req_str(args, "course_id")?;
            let new_title = req_str(args, "new_title")?;
            let renamed = service.rename_course(cid, new_title)?;
            Ok(json!({
                "course_id": cid,
                "new_title": new_title,
                "renamed": renamed
            }))
        }
        "forge_delete_course" => {
            let cid = req_str(args, "course_id")?;
            let deleted = service.delete_course(cid)?;
            Ok(json!({
                "course_id": cid,
                "deleted": deleted
            }))
        }
        "forge_create_chapter" => {
            let cid = req_str(args, "course_id")?;
            let title = req_str(args, "title")?;
            let chapter_id = service.create_chapter(cid, title)?;
            Ok(json!({
                "course_id": cid,
                "chapter_id": chapter_id,
                "title": title
            }))
        }
        "forge_export_course_pgn" => {
            let cid = req_str(args, "course_id")?;
            let pgn = service.export_course_pgn(cid)?;
            Ok(json!({
                "course_id": cid,
                "pgn": pgn
            }))
        }
        "forge_smart_session" => {
            let course_id = opt_str(args, "course_id");
            let mode = req_str(args, "mode")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(10)
                .clamp(1, 100) as usize;
            serde_json::to_value(service.get_smart_session(course_id, mode, limit)?)
                .map_err(|e| e.to_string())
        }
        "forge_opening_deviations" => {
            let limit_games = args
                .get("limit_games")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 500) as usize;
            serde_json::to_value(service.opening_deviation_report(limit_games)?)
                .map_err(|e| e.to_string())
        }
        "forge_lookup_position" => {
            let fen = req_str(args, "fen")?;
            let side = opt_str(args, "side");
            serde_json::to_value(service.lookup_position(fen, side)?).map_err(|e| e.to_string())
        }
        "forge_get_due_moves" => {
            let side = opt_str(args, "side");
            let mistakes_only = args
                .get("mistakes_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(25)
                .clamp(1, 200) as usize;
            serde_json::to_value(service.get_due_moves(side, mistakes_only, limit)?)
                .map_err(|e| e.to_string())
        }
        "forge_grade_move" => {
            let move_id = args
                .get("move_id")
                .and_then(Value::as_i64)
                .ok_or_else(|| "missing required integer argument 'move_id'".to_string())?;
            let rating = req_str(args, "rating")?;
            let source = opt_str(args, "source").unwrap_or("mcp_drill");
            let course_id = opt_str(args, "course_id");
            let line_id = opt_str(args, "line_id");
            serde_json::to_value(service.grade_move(move_id, rating, source, course_id, line_id)?)
                .map_err(|e| e.to_string())
        }
        "forge_import_repertoire_pgn" => {
            let pgn = req_str(args, "pgn")?;
            let side = req_str(args, "side")?;
            let chapter_id = opt_str(args, "chapter_id");
            let source = opt_str(args, "source").unwrap_or("pgn");
            serde_json::to_value(service.import_repertoire_pgn(pgn, side, chapter_id, source)?)
                .map_err(|e| e.to_string())
        }
        "forge_list_games" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(25)
                .clamp(1, 200) as usize;
            serde_json::to_value(service.list_games(limit)?).map_err(|e| e.to_string())
        }
        "forge_import_game" => {
            let pgn = req_str(args, "pgn")?;
            let analyze = args
                .get("analyze")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let depth = args
                .get("depth")
                .and_then(Value::as_u64)
                .unwrap_or(8)
                .clamp(1, 24) as u32;
            let game_id = service.ingest_pgn_game(pgn, "MCP Import")?;
            if analyze {
                let summary = service.analyze_game(&game_id, depth)?;
                serde_json::to_value(summary).map_err(|e| e.to_string())
            } else {
                Ok(json!({ "game_id": game_id, "analyzed": false }))
            }
        }
        "forge_analyze_game" => {
            let game_id = req_str(args, "game_id")?;
            let depth = args
                .get("depth")
                .and_then(Value::as_u64)
                .unwrap_or(8)
                .clamp(1, 24) as u32;
            serde_json::to_value(service.analyze_game(game_id, depth)?).map_err(|e| e.to_string())
        }
        "forge_get_game_review" => {
            let game_id = req_str(args, "game_id")?;
            serde_json::to_value(service.get_game_review(game_id)?).map_err(|e| e.to_string())
        }
        "forge_evaluate_fen" => {
            let fen = req_str(args, "fen")?;
            let depth = args
                .get("depth")
                .and_then(Value::as_u64)
                .unwrap_or(12)
                .clamp(1, 24) as u32;
            let multipv = args
                .get("multipv")
                .and_then(Value::as_u64)
                .unwrap_or(3)
                .clamp(1, 5) as u32;
            serde_json::to_value(service.evaluate_fen(fen, depth, multipv)?)
                .map_err(|e| e.to_string())
        }
        "forge_scrutinize_mistake" => {
            let fen = req_str(args, "fen")?;
            let played_uci = req_str(args, "played_uci")?;
            let best_uci = req_str(args, "best_uci")?;
            serde_json::to_value(service.scrutinize(fen, played_uci, best_uci)?)
                .map_err(|e| e.to_string())
        }
        "forge_next_puzzle" => {
            let max_diff = args
                .get("max_difficulty")
                .and_then(Value::as_i64)
                .map(|v| v as i32);
            let weakness_matched = args
                .get("weakness_matched")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let puzzle = if weakness_matched {
                service.next_weakness_matched_puzzle(max_diff)?
            } else {
                service.next_puzzle(max_diff)?
            };
            serde_json::to_value(puzzle).map_err(|e| e.to_string())
        }
        "forge_check_puzzle" => {
            let puzzle_id = req_str(args, "puzzle_id")?;
            let moves = opt_str_array(args, "moves_uci")?
                .ok_or_else(|| "missing required array argument 'moves_uci'".to_string())?;
            if moves.is_empty() {
                return Err("'moves_uci' must contain at least one UCI move".to_string());
            }
            let elapsed =
                match args.get("elapsed_secs") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(v.as_u64().ok_or_else(|| {
                        "'elapsed_secs' must be a non-negative integer".to_string()
                    })?),
                };
            check_puzzle_value(service, puzzle_id, &moves, elapsed)
        }
        "forge_puzzle_stats" => {
            serde_json::to_value(service.puzzle_stats()?).map_err(|e| e.to_string())
        }
        "forge_next_scheduled_puzzle" => {
            let max_diff = args
                .get("max_difficulty")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok());
            let exclude = opt_str_array(args, "exclude_ids")?.unwrap_or_default();
            serde_json::to_value(service.next_scheduled_puzzle(max_diff, &exclude)?)
                .map_err(|e| e.to_string())
        }
        "forge_explore_position" => {
            let fen = resolve_fen_arg(opt_str(args, "fen"));
            let side = opt_str(args, "side").unwrap_or("White");
            serde_json::to_value(service.explore_position(&fen, side)?).map_err(|e| e.to_string())
        }
        "forge_adopt_explorer_move" => {
            let uci = req_str(args, "uci")?;
            let side = req_str(args, "side")?;
            let path = opt_str_array(args, "path_uci")?.unwrap_or_default();
            let chapter = opt_str(args, "chapter_id").filter(|s| !s.trim().is_empty());
            serde_json::to_value(service.adopt_explorer_move(&path, uci, side, chapter)?)
                .map_err(|e| e.to_string())
        }
        "forge_engine_info" => Ok(engine_report(service)),
        "forge_doctor" => serde_json::to_value(service.doctor()?).map_err(|e| e.to_string()),
        other => Err(format!("unknown tool '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_manager::{SqliteStore, TrainingStore};

    fn test_service() -> ForgeService {
        let mut db = SqliteStore::new_in_memory().unwrap();
        db.bootstrap().unwrap();
        db.run_migrations().unwrap();
        ForgeService::from_store(db, ":memory:", "mock-stockfish")
    }

    #[test]
    fn mcp_lifecycle_tools_and_resources_roundtrip() {
        let mut svc = test_service();
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"forge_scrutinize_mistake","arguments":{"fen":"6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1","played_uci":"h2h3","best_uci":"d1d8"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"resources/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"forge://doctor"}}"#,
            "\n"
        );
        let mut out = Vec::new();
        serve_reader_writer(&mut svc, input.as_bytes(), &mut out).unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // Notification produced NO response, so 5 responses total.
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(
            lines[0]["result"]["serverInfo"]["name"],
            "grandmaster-forge"
        );
        assert!(lines[1]["result"]["tools"].as_array().unwrap().len() >= 22);
        assert_eq!(lines[2]["result"]["isError"], false);
        assert_eq!(
            lines[2]["result"]["structuredContent"]["primary_motif"],
            "back_rank_weakness"
        );
        assert_eq!(lines[3]["result"]["resources"].as_array().unwrap().len(), 5);
        let doctor_text = lines[4]["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(doctor_text.contains("\"integrity_check\": \"ok\""));
    }

    #[test]
    fn mcp_import_lookup_and_grade_repertoire_flow() {
        let mut svc = test_service();
        let import_req = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "forge_import_repertoire_pgn",
                "arguments": {
                    "pgn": "[Event \"Italian\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bc4 *",
                    "side": "White"
                }
            }
        });
        let resp = handle_request(&mut svc, &import_req).unwrap();
        assert_eq!(resp["result"]["isError"], false);
        assert_eq!(resp["result"]["structuredContent"]["new_edges"], 5);

        let lookup_req = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "forge_lookup_position",
                "arguments": {
                    "fen": "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
                    "side": "White"
                }
            }
        });
        let lookup = handle_request(&mut svc, &lookup_req).unwrap();
        let move_id = lookup["result"]["structuredContent"][0]["id"]
            .as_i64()
            .unwrap();

        let grade_req = json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "forge_grade_move",
                "arguments": {
                    "move_id": move_id,
                    "rating": "good"
                }
            }
        });
        let graded = handle_request(&mut svc, &grade_req).unwrap();
        assert_eq!(graded["result"]["isError"], false);
        assert_eq!(graded["result"]["structuredContent"]["new_reps"], 1);
    }

    #[test]
    fn mcp_course_crud_export_and_smart_session_flow() {
        let mut svc = test_service();

        let create_req = json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "forge_create_course",
                "arguments": {
                    "title": "Italian Game",
                    "side": "White",
                    "description": "Classical e4 lines",
                    "tags": "e4,italian"
                }
            }
        });
        let created = handle_request(&mut svc, &create_req).unwrap();
        assert_eq!(created["result"]["isError"], false);
        let course_id = created["result"]["structuredContent"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            created["result"]["structuredContent"]["title"],
            "Italian Game"
        );
        assert_eq!(created["result"]["structuredContent"]["side"], "White");

        let ch_req = json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "tools/call",
            "params": {
                "name": "forge_create_chapter",
                "arguments": {
                    "course_id": course_id,
                    "title": "Giuoco Piano"
                }
            }
        });
        let ch_resp = handle_request(&mut svc, &ch_req).unwrap();
        assert_eq!(ch_resp["result"]["isError"], false);
        let chapter_id = ch_resp["result"]["structuredContent"]["chapter_id"]
            .as_str()
            .unwrap()
            .to_string();

        let import_req = json!({
            "jsonrpc": "2.0",
            "id": 22,
            "method": "tools/call",
            "params": {
                "name": "forge_import_repertoire_pgn",
                "arguments": {
                    "pgn": "[Event \"Giuoco Piano Main\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 *",
                    "side": "White",
                    "chapter_id": chapter_id
                }
            }
        });
        let imp_resp = handle_request(&mut svc, &import_req).unwrap();
        assert_eq!(imp_resp["result"]["isError"], false);
        assert_eq!(imp_resp["result"]["structuredContent"]["named_lines"], 1);

        let export_req = json!({
            "jsonrpc": "2.0",
            "id": 23,
            "method": "tools/call",
            "params": {
                "name": "forge_export_course_pgn",
                "arguments": {
                    "course_id": course_id
                }
            }
        });
        let exp_resp = handle_request(&mut svc, &export_req).unwrap();
        assert_eq!(exp_resp["result"]["isError"], false);
        let pgn_out = exp_resp["result"]["structuredContent"]["pgn"]
            .as_str()
            .unwrap();
        assert!(pgn_out.contains("[Event \"Giuoco Piano Main\"]"));
        assert!(pgn_out.contains("[ChapterName \"Giuoco Piano\"]"));
        assert!(pgn_out.contains("1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 *"));

        let session_req = json!({
            "jsonrpc": "2.0",
            "id": 24,
            "method": "tools/call",
            "params": {
                "name": "forge_smart_session",
                "arguments": {
                    "course_id": course_id,
                    "mode": "learn_new",
                    "limit": 5
                }
            }
        });
        let session_resp = handle_request(&mut svc, &session_req).unwrap();
        assert_eq!(session_resp["result"]["isError"], false);
        let lines = session_resp["result"]["structuredContent"]
            .as_array()
            .unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["title"], "Giuoco Piano Main");
        assert_eq!(lines[0]["status"], "Undiscovered");

        let rename_req = json!({
            "jsonrpc": "2.0",
            "id": 25,
            "method": "tools/call",
            "params": {
                "name": "forge_rename_course",
                "arguments": {
                    "course_id": course_id,
                    "new_title": "Italian Repertoire"
                }
            }
        });
        let rename_resp = handle_request(&mut svc, &rename_req).unwrap();
        assert_eq!(rename_resp["result"]["isError"], false);
        assert_eq!(rename_resp["result"]["structuredContent"]["renamed"], true);

        let delete_req = json!({
            "jsonrpc": "2.0",
            "id": 26,
            "method": "tools/call",
            "params": {
                "name": "forge_delete_course",
                "arguments": {
                    "course_id": course_id
                }
            }
        });
        let delete_resp = handle_request(&mut svc, &delete_req).unwrap();
        assert_eq!(delete_resp["result"]["isError"], false);
        assert_eq!(delete_resp["result"]["structuredContent"]["deleted"], true);
    }

    #[test]
    fn mcp_opening_deviations_tool_and_resource() {
        let mut svc = test_service();
        let course = svc
            .create_course("Ruy Lopez", "White", "Mainline", "e4")
            .unwrap();
        let chapter_id = svc.db.get_course_chapters(&course.id).unwrap()[0]
            .id
            .clone();
        svc.import_repertoire_pgn(
            "[Event \"Ruy Main\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bb5 *",
            "White",
            Some(&chapter_id),
            "pgn",
        )
        .unwrap();
        svc.ingest_pgn_game(
            "[White \"You\"]\n[Black \"Opp1\"]\n[Date \"2026.07.01\"]\n\n1. e4 e5 2. Bc4 Nc6 *",
            "pgn",
        )
        .unwrap();
        svc.ingest_pgn_game(
            "[White \"You\"]\n[Black \"Opp2\"]\n[Date \"2026.07.02\"]\n\n1. e4 c5 2. Nf3 d6 *",
            "pgn",
        )
        .unwrap();

        let tool_req = json!({
            "jsonrpc": "2.0",
            "id": 30,
            "method": "tools/call",
            "params": {
                "name": "forge_opening_deviations",
                "arguments": {
                    "limit_games": 10
                }
            }
        });
        let tool_resp = handle_request(&mut svc, &tool_req).unwrap();
        assert_eq!(tool_resp["result"]["isError"], false);
        let sc = &tool_resp["result"]["structuredContent"];
        assert_eq!(sc["games_scanned"], 2);
        assert_eq!(sc["top_user_deviations"][0]["played_san"], "Bc4");
        assert_eq!(sc["top_opponent_novelties"][0]["played_san"], "c5");

        let res_req = json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "resources/read",
            "params": {
                "uri": "forge://deviations"
            }
        });
        let res_resp = handle_request(&mut svc, &res_req).unwrap();
        let res_text = res_resp["result"]["contents"][0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(res_text).unwrap();
        assert_eq!(parsed["games_scanned"], 2);
        assert_eq!(parsed["top_user_deviations"][0]["played_san"], "Bc4");
        assert_eq!(parsed["top_opponent_novelties"][0]["played_san"], "c5");
    }

    #[test]
    fn mcp_next_puzzle_weakness_matched() {
        let mut svc = test_service();
        let game_id = svc
            .ingest_pgn_game("[White \"You\"]\n[Black \"Opponent\"]\n\n1. e4 e5 *", "pgn")
            .unwrap();
        let mut positions = svc.db.get_positions_for_game(&game_id).unwrap();
        positions[0].centipawn_loss = Some(250);
        positions[0].mistake_class = Some("Blunder".to_string());
        positions[0].tactical_theme = Some("back_rank_weakness".to_string());
        svc.db.insert_position(&positions[0]).unwrap();

        svc.db
            .insert_puzzle(&db_manager::PuzzleRecord {
                id: "pz_backrank".to_string(),
                fen: "6k1/5ppp/8/8/8/8/5PPP/4R1K1 w - - 0 1".to_string(),
                solution_uci: "e1e8".to_string(),
                theme: "backRankMate".to_string(),
                difficulty: 1200,
            })
            .unwrap();
        svc.db
            .insert_puzzle(&db_manager::PuzzleRecord {
                id: "pz_fork".to_string(),
                fen: "r1bqkb1r/pppp1ppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3"
                    .to_string(),
                solution_uci: "d8f6".to_string(),
                theme: "fork".to_string(),
                difficulty: 1200,
            })
            .unwrap();

        let req = json!({
            "jsonrpc": "2.0",
            "id": 40,
            "method": "tools/call",
            "params": {
                "name": "forge_next_puzzle",
                "arguments": {
                    "max_difficulty": 1800,
                    "weakness_matched": true
                }
            }
        });
        let resp = handle_request(&mut svc, &req).unwrap();
        assert_eq!(resp["result"]["isError"], false);
        assert_eq!(resp["result"]["structuredContent"]["id"], "pz_backrank");
    }

    fn call(svc: &mut ForgeService, id: u64, name: &str, args: Value) -> Value {
        let req = json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":args}});
        handle_request(svc, &req).unwrap()
    }

    #[test]
    fn tools_list_includes_new_tools_with_valid_schemas() {
        let resp = handle_request(
            &mut test_service(),
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        )
        .unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        for name in [
            "forge_puzzle_stats",
            "forge_next_scheduled_puzzle",
            "forge_next_puzzle",
            "forge_check_puzzle",
            "forge_explore_position",
            "forge_adopt_explorer_move",
            "forge_engine_info",
        ] {
            let t = tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("missing tool {name}"));
            assert!(t["description"].as_str().is_some_and(|d| !d.is_empty()));
            assert_eq!(t["inputSchema"]["type"], "object", "{name}");
            assert!(t["inputSchema"]["properties"].is_object(), "{name}");
            assert_eq!(t["inputSchema"]["additionalProperties"], false, "{name}");
        }
        let check = tools
            .iter()
            .find(|t| t["name"] == "forge_check_puzzle")
            .unwrap();
        assert_eq!(
            check["inputSchema"]["properties"]["elapsed_secs"]["type"],
            "integer"
        );
        let adopt = tools
            .iter()
            .find(|t| t["name"] == "forge_adopt_explorer_move")
            .unwrap();
        assert_eq!(adopt["inputSchema"]["required"], json!(["uci", "side"]));
        // every tool name is unique
        let mut names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n);
    }

    #[test]
    fn mcp_puzzle_stats_next_check_roundtrip() {
        let mut svc = test_service();
        svc.db
            .insert_puzzle(&db_manager::PuzzleRecord {
                id: "pz_one".to_string(),
                fen: "6k1/5ppp/8/8/8/8/5PPP/4R1K1 w - - 0 1".to_string(),
                solution_uci: "e1e8".to_string(),
                theme: "backRankMate".to_string(),
                difficulty: 1200,
            })
            .unwrap();

        let r = call(&mut svc, 1, "forge_puzzle_stats", json!({}));
        assert_eq!(r["result"]["isError"], false);
        assert_eq!(r["result"]["structuredContent"]["total_puzzles"], 1);
        assert_eq!(r["result"]["structuredContent"]["attempted"], 0);

        let r = call(&mut svc, 2, "forge_next_scheduled_puzzle", json!({}));
        assert_eq!(r["result"]["isError"], false);
        assert_eq!(r["result"]["structuredContent"]["puzzle"]["id"], "pz_one");
        assert_eq!(r["result"]["structuredContent"]["reason"], "new");

        let r = call(
            &mut svc,
            3,
            "forge_check_puzzle",
            json!({"puzzle_id":"pz_one","moves_uci":["e1e8"],"elapsed_secs":5}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        let sc = &r["result"]["structuredContent"];
        assert_eq!(sc["solved"], true);
        assert_eq!(sc["fsrs_rating"], "good");
        assert_eq!(sc["reps"], 1);
        assert!(sc["next_due_date"].as_str().is_some_and(|d| d.len() == 10));

        let r = call(&mut svc, 4, "forge_puzzle_stats", json!({}));
        assert_eq!(r["result"]["structuredContent"]["attempted"], 1);

        // slow solve is graded hard; bad elapsed type is an error
        let r = call(
            &mut svc,
            5,
            "forge_check_puzzle",
            json!({"puzzle_id":"pz_one","moves_uci":["e1e8"],"elapsed_secs":99}),
        );
        assert_eq!(r["result"]["structuredContent"]["fsrs_rating"], "hard");
        let r = call(
            &mut svc,
            6,
            "forge_check_puzzle",
            json!({"puzzle_id":"pz_one","moves_uci":["e1e8"],"elapsed_secs":"x"}),
        );
        assert_eq!(r["result"]["isError"], true);

        let res = handle_request(
            &mut svc,
            &json!({"jsonrpc":"2.0","id":7,"method":"resources/read","params":{"uri":"forge://puzzles/stats"}}),
        )
        .unwrap();
        let text = res["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(text.contains("\"attempted\": 1"));
    }

    #[test]
    fn mcp_explore_empty_tree_and_adopt() {
        let mut svc = test_service();
        let r = call(
            &mut svc,
            1,
            "forge_explore_position",
            json!({"fen":"startpos","side":"White"}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        let sc = &r["result"]["structuredContent"];
        assert_eq!(sc["tree_available"], false);
        assert_eq!(sc["moves"], json!([]));

        let r = call(
            &mut svc,
            2,
            "forge_adopt_explorer_move",
            json!({"uci":"e2e4","side":"White"}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert_eq!(r["result"]["structuredContent"]["san"], "e4");

        let r = call(&mut svc, 3, "forge_explore_position", json!({}));
        let moves = r["result"]["structuredContent"]["moves"]
            .as_array()
            .unwrap();
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0]["uci"], "e2e4");
        assert_eq!(moves[0]["in_repertoire"], true);

        let r = call(
            &mut svc,
            4,
            "forge_adopt_explorer_move",
            json!({"uci":"e2e5","side":"White"}),
        );
        assert_eq!(r["result"]["isError"], true);
        let r = call(
            &mut svc,
            5,
            "forge_explore_position",
            json!({"side":"Green"}),
        );
        assert_eq!(r["result"]["isError"], true);
    }

    #[test]
    fn mcp_engine_info_reports_configured_path_and_candidates() {
        let mut svc = test_service();
        let r = call(&mut svc, 1, "forge_engine_info", json!({}));
        assert_eq!(r["result"]["isError"], false);
        let sc = &r["result"]["structuredContent"];
        assert_eq!(sc["configured_path"], "mock-stockfish");
        assert!(sc["probe"]["ok"].is_boolean());
        assert!(sc["candidates"].is_array());
    }
}
