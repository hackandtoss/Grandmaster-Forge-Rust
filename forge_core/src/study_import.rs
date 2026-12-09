//! Import a Lichess study (or any multi-chapter PGN with comments and nested
//! variations) as one course: one chapter per study chapter, one named line per
//! variation path (every leaf of the chapter's move tree).

use crate::tree;
use db_manager::{CourseChapterRecord, CourseRecord, SqliteStore};
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Position};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
/// Upper bound of lines per chapter (a runaway study must not flood the DB).
const MAX_LINES_PER_CHAPTER: usize = 400;
const MAX_DESCRIPTION_CHARS: usize = 1500;

// ------------------------------------------------------------ move tree

struct Node {
    parent: Option<usize>,
    san: String,
    uci: String,
    comment: String,
    children: Vec<usize>,
    pos: Chess,
}

/// Parsed chapter: a tree of moves from `start_fen`.
pub struct ChapterTree {
    pub name: String,
    pub study_name: Option<String>,
    pub orientation: Option<String>,
    pub start_fen: String,
    pub variant: Option<String>,
    pub site: Option<String>,
    pub root_comment: String,
    nodes: Vec<Node>, // nodes[0] is the root (no move)
}

/// A single root-to-leaf path through a chapter.
pub struct VariationPath {
    pub title: String,
    pub ucis: Vec<String>,
    pub description: String,
    pub pgn: String,
}

fn strip_commands(comment: &str) -> String {
    // drop [%eval ..] [%clk ..] [%cal ..] [%csl ..] blocks
    let mut out = String::with_capacity(comment.len());
    let mut chars = comment.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '[' && chars.peek() == Some(&'%') {
            for d in chars.by_ref() {
                if d == ']' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_move_token(raw: &str) -> Option<String> {
    let mut t = raw.trim();
    if t.is_empty() || t.starts_with('$') || matches!(t, "*" | "1-0" | "0-1" | "1/2-1/2") {
        return None;
    }
    // strip a leading move number such as "12." / "12..." / "12...."
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && t[digits..].starts_with('.') {
        t = t[digits..].trim_start_matches('.');
    } else if t.starts_with('.') {
        t = t.trim_start_matches('.');
    }
    let t = t.trim_end_matches(['!', '?']);
    if t.is_empty() || t == "--" || t == "Z0" {
        return None;
    }
    Some(if t.starts_with("0-0") {
        t.replace('0', "O")
    } else {
        t.to_string()
    })
}

fn movetext(game: &str) -> String {
    // everything after the leading header block
    let mut offset = 0usize;
    for line in game.split_inclusive('\n') {
        let t = line.trim();
        if t.is_empty() || (t.starts_with('[') && t.ends_with(']')) {
            offset += line.len();
        } else {
            break;
        }
    }
    game[offset..].to_string()
}

/// Parse one chapter (one game) into a move tree. Illegal moves cut only their branch.
pub fn parse_chapter(game: &str, fallback_name: &str) -> Result<ChapterTree, String> {
    let headers = pgn_processor::parse_pgn(game).headers;
    let start_fen = headers
        .get("FEN")
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| START_FEN.to_string());
    let start: Chess = start_fen
        .parse::<Fen>()
        .map_err(|e| format!("bad FEN '{start_fen}': {e}"))?
        .into_position(CastlingMode::Standard)
        .map_err(|e| format!("illegal start position '{start_fen}': {e}"))?;
    let name = headers
        .get("ChapterName")
        .cloned()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| {
            headers.get("Event").map(|e| {
                // Lichess Event is "Study name: Chapter name"
                e.split_once(':')
                    .map(|(_, c)| c.trim().to_string())
                    .unwrap_or_else(|| e.clone())
            })
        })
        .filter(|n| !n.trim().is_empty() && n != "?")
        .unwrap_or_else(|| fallback_name.to_string());

    let mut tree = ChapterTree {
        name,
        study_name: headers.get("StudyName").cloned(),
        orientation: headers.get("Orientation").map(|o| o.to_lowercase()),
        start_fen,
        variant: headers.get("Variant").cloned(),
        site: headers
            .get("ChapterURL")
            .or_else(|| headers.get("Site"))
            .cloned(),
        root_comment: String::new(),
        nodes: vec![Node {
            parent: None,
            san: String::new(),
            uci: String::new(),
            comment: String::new(),
            children: Vec::new(),
            pos: start,
        }],
    };

    let text = movetext(game);
    let mut cur = 0usize;
    let mut stack: Vec<usize> = Vec::new();
    let mut dead_depth: Option<usize> = None;
    let mut token = String::new();
    let mut chars = text.chars().peekable();

    fn flush(
        tree: &mut ChapterTree,
        token: &mut String,
        cur: &mut usize,
        dead: &mut Option<usize>,
        depth: usize,
    ) {
        if token.is_empty() {
            return;
        }
        let raw = std::mem::take(token);
        if dead.is_some() {
            return;
        }
        let Some(cleaned) = clean_move_token(&raw) else {
            return;
        };
        let Ok(san) = cleaned.parse::<San>() else {
            *dead = Some(depth);
            return;
        };
        let pos = tree.nodes[*cur].pos.clone();
        let Ok(m) = san.to_move(&pos) else {
            *dead = Some(depth);
            return;
        };
        let uci = Uci::from_move(&m, CastlingMode::Standard).to_string();
        if let Some(&existing) = tree.nodes[*cur]
            .children
            .iter()
            .find(|&&c| tree.nodes[c].uci == uci)
        {
            *cur = existing;
            return;
        }
        let san_str = San::from_move(&pos, &m).to_string();
        let Ok(next) = pos.play(&m) else {
            *dead = Some(depth);
            return;
        };
        let idx = tree.nodes.len();
        tree.nodes.push(Node {
            parent: Some(*cur),
            san: san_str,
            uci,
            comment: String::new(),
            children: Vec::new(),
            pos: next,
        });
        tree.nodes[*cur].children.push(idx);
        *cur = idx;
    }

    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                flush(
                    &mut tree,
                    &mut token,
                    &mut cur,
                    &mut dead_depth,
                    stack.len(),
                );
                let mut c = String::new();
                for d in chars.by_ref() {
                    if d == '}' {
                        break;
                    }
                    c.push(d);
                }
                if dead_depth.is_none() {
                    let c = strip_commands(&c);
                    if !c.is_empty() {
                        let target = if cur == 0 {
                            &mut tree.root_comment
                        } else {
                            &mut tree.nodes[cur].comment
                        };
                        if !target.is_empty() {
                            target.push(' ');
                        }
                        target.push_str(&c);
                    }
                }
            }
            ';' => {
                flush(
                    &mut tree,
                    &mut token,
                    &mut cur,
                    &mut dead_depth,
                    stack.len(),
                );
                for d in chars.by_ref() {
                    if d == '\n' {
                        break;
                    }
                }
            }
            '(' => {
                flush(
                    &mut tree,
                    &mut token,
                    &mut cur,
                    &mut dead_depth,
                    stack.len(),
                );
                stack.push(cur);
                if dead_depth.is_none() {
                    match tree.nodes[cur].parent {
                        Some(p) => cur = p,
                        None => dead_depth = Some(stack.len()),
                    }
                }
            }
            ')' => {
                flush(
                    &mut tree,
                    &mut token,
                    &mut cur,
                    &mut dead_depth,
                    stack.len(),
                );
                if let Some(back) = stack.pop() {
                    cur = back;
                    if let Some(d) = dead_depth {
                        if stack.len() < d {
                            dead_depth = None;
                        }
                    }
                }
            }
            c if c.is_whitespace() => {
                flush(
                    &mut tree,
                    &mut token,
                    &mut cur,
                    &mut dead_depth,
                    stack.len(),
                );
            }
            c => token.push(c),
        }
    }
    flush(
        &mut tree,
        &mut token,
        &mut cur,
        &mut dead_depth,
        stack.len(),
    );
    Ok(tree)
}

impl ChapterTree {
    pub fn is_empty(&self) -> bool {
        self.nodes[0].children.is_empty()
    }

    pub fn is_custom_start(&self) -> bool {
        self.start_fen
            .split_whitespace()
            .take(4)
            .collect::<Vec<_>>()
            .join(" ")
            != START_FEN
                .split_whitespace()
                .take(4)
                .collect::<Vec<_>>()
                .join(" ")
    }

    pub fn leaf_count(&self) -> usize {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, n)| *i != 0 && n.children.is_empty())
            .count()
    }

    fn move_label(&self, node: usize) -> String {
        // ply number from the parent chain and the start position
        let mut depth = 0usize;
        let mut cur = node;
        while let Some(p) = self.nodes[cur].parent {
            depth += 1;
            cur = p;
        }
        let start = &self.nodes[0].pos;
        let start_black = start.turn() == Color::Black;
        let ply0 = depth - 1; // 0-based index of this move
        let full = start.fullmoves().get() as usize + (ply0 + start_black as usize) / 2;
        let white_move = (ply0 + start_black as usize).is_multiple_of(2);
        if white_move {
            format!("{full}.{}", self.nodes[node].san)
        } else {
            format!("{full}...{}", self.nodes[node].san)
        }
    }

    /// One path per leaf, mainline first. Truncated at MAX_LINES_PER_CHAPTER.
    pub fn paths(&self) -> Vec<VariationPath> {
        let mut leaves: Vec<usize> = Vec::new();
        let mut stack = vec![0usize];
        // depth-first, mainline (first child) first
        while let Some(n) = stack.pop() {
            let node = &self.nodes[n];
            if node.children.is_empty() {
                if n != 0 {
                    leaves.push(n);
                }
            } else {
                for &c in node.children.iter().rev() {
                    stack.push(c);
                }
            }
        }
        leaves.truncate(MAX_LINES_PER_CHAPTER);
        let single = leaves.len() == 1;
        leaves
            .into_iter()
            .map(|leaf| {
                let mut path: Vec<usize> = Vec::new();
                let mut cur = leaf;
                while cur != 0 {
                    path.push(cur);
                    cur = self.nodes[cur].parent.unwrap_or(0);
                }
                path.reverse();
                let mut deviations: Vec<String> = Vec::new();
                for &n in &path {
                    let p = self.nodes[n].parent.unwrap_or(0);
                    if self.nodes[p].children.first() != Some(&n) {
                        deviations.push(self.move_label(n));
                    }
                }
                let title = if single {
                    self.name.clone()
                } else if deviations.is_empty() {
                    format!("{}: main line", self.name)
                } else {
                    format!("{}: {}", self.name, deviations.join(" / "))
                };
                VariationPath {
                    title,
                    ucis: path.iter().map(|&n| self.nodes[n].uci.clone()).collect(),
                    description: self.path_description(&path),
                    pgn: self.path_pgn(&path),
                }
            })
            .collect()
    }

    fn path_description(&self, path: &[usize]) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.root_comment.is_empty() {
            parts.push(self.root_comment.clone());
        }
        for &n in path {
            let c = &self.nodes[n].comment;
            if !c.is_empty() {
                parts.push(format!("{}: {c}", self.move_label(n)));
            }
        }
        let text = parts.join("\n");
        if text.chars().count() > MAX_DESCRIPTION_CHARS {
            let cut: String = text.chars().take(MAX_DESCRIPTION_CHARS).collect();
            format!("{cut}…")
        } else {
            text
        }
    }

    fn path_pgn(&self, path: &[usize]) -> String {
        let mut out = String::new();
        let event = self.name.replace('"', "'");
        out.push_str(&format!("[Event \"{event}\"]\n[ChapterName \"{event}\"]\n"));
        if let Some(site) = &self.site {
            out.push_str(&format!("[Site \"{site}\"]\n"));
        }
        if self.is_custom_start() {
            out.push_str(&format!("[SetUp \"1\"]\n[FEN \"{}\"]\n", self.start_fen));
        }
        out.push_str("[Result \"*\"]\n\n");
        let start = &self.nodes[0].pos;
        let mut black_to_move = start.turn() == Color::Black;
        let mut number = start.fullmoves().get();
        let mut first = true;
        let mut body = String::new();
        if !self.root_comment.is_empty() {
            body.push_str(&format!("{{ {} }} ", self.root_comment));
        }
        for &n in path {
            if !black_to_move {
                body.push_str(&format!("{number}. "));
            } else if first {
                body.push_str(&format!("{number}... "));
            }
            body.push_str(&self.nodes[n].san);
            body.push(' ');
            let c = self.nodes[n].comment.replace('}', ")");
            if !c.is_empty() {
                body.push_str(&format!("{{ {c} }} "));
            }
            if black_to_move {
                number += 1;
            }
            black_to_move = !black_to_move;
            first = false;
        }
        body.push('*');
        out.push_str(&body);
        out.push('\n');
        out
    }
}

// ---------------------------------------------------------------- import

#[derive(Debug, Clone, Default)]
pub struct StudyImportOptions {
    /// "White", "Black" or "auto" (from each chapter's Orientation header)
    pub side: String,
    pub title: Option<String>,
    /// Course id to use; defaults to a slug of the title
    pub course_id: Option<String>,
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct StudyImportResult {
    pub course_id: String,
    pub title: String,
    pub side: String,
    pub chapters: usize,
    pub lines: usize,
    pub new_lines: usize,
    pub new_edges: u32,
    pub skipped: Vec<String>,
    /// Chapters / lines of this study course that vanished from the study.
    pub removed_chapters: usize,
    pub removed_lines: usize,
}

/// Tag recording which study a course was imported from, so a re-import can
/// tell its own course apart from an unrelated course with the same id.
fn import_key_tag(key: &str) -> String {
    format!("import-key:{key}")
}

/// True when `course` was created by an earlier import of the study `key`.
fn owned_by_import(course: &CourseRecord, key: &str) -> bool {
    course.source == "lichess_study"
        && (course.tags.split(',').any(|t| t.trim() == import_key_tag(key))
            // courses imported before the marker existed
            || (course.id == key
                && course.description.starts_with("Imported study with ")
                && !course.tags.contains("import-key:")))
}

fn slug(s: &str, max: usize) -> String {
    let raw: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let joined = raw
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    joined
        .chars()
        .take(max)
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

fn canonical_side(side: &str) -> Option<&'static str> {
    if side.eq_ignore_ascii_case("white") {
        Some("White")
    } else if side.eq_ignore_ascii_case("black") {
        Some("Black")
    } else {
        None
    }
}

/// Import a (possibly multi-chapter) study PGN as one course.
pub fn import_study_pgn(
    db: &mut SqliteStore,
    pgn: &str,
    opts: &StudyImportOptions,
    default_title: &str,
) -> Result<StudyImportResult, String> {
    let games = pgn_processor::split_games(pgn.strip_prefix('\u{feff}').unwrap_or(pgn));
    if games.is_empty() {
        return Err("no chapters found in the PGN".to_string());
    }
    let forced_side = canonical_side(&opts.side);
    if forced_side.is_none() && !opts.side.eq_ignore_ascii_case("auto") && !opts.side.is_empty() {
        return Err(format!(
            "invalid side '{}' (expected White, Black or auto)",
            opts.side
        ));
    }

    let mut chapters: Vec<ChapterTree> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for (i, game) in games.iter().enumerate() {
        match parse_chapter(game, &format!("Chapter {}", i + 1)) {
            Ok(ch) => {
                if let Some(v) = &ch.variant {
                    if !v.eq_ignore_ascii_case("standard") && !v.is_empty() {
                        skipped.push(format!("{} (variant {v})", ch.name));
                        continue;
                    }
                }
                if ch.is_empty() {
                    skipped.push(format!("{} (no moves)", ch.name));
                    continue;
                }
                chapters.push(ch);
            }
            Err(e) => skipped.push(format!("chapter {} ({e})", i + 1)),
        }
    }
    if chapters.is_empty() {
        return Err(format!(
            "no importable chapters ({})",
            if skipped.is_empty() {
                "empty".to_string()
            } else {
                skipped.join("; ")
            }
        ));
    }

    let chapter_side = |ch: &ChapterTree| -> &'static str {
        forced_side.unwrap_or(match ch.orientation.as_deref() {
            Some("black") => "Black",
            _ => "White",
        })
    };
    let first_side = chapter_side(&chapters[0]);
    let course_side = if chapters.iter().all(|c| chapter_side(c) == first_side) {
        first_side
    } else {
        "Mixed"
    };

    let title = opts
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .or_else(|| chapters.iter().find_map(|c| c.study_name.clone()))
        .unwrap_or_else(|| default_title.to_string());
    let import_key = opts
        .course_id
        .clone()
        .unwrap_or_else(|| format!("study-{}", slug(&title, 40)));
    // Reuse only a course this study created; never overwrite anything else.
    let mut course_id = import_key.clone();
    let mut existing: Option<CourseRecord> = None;
    for n in 1.. {
        if n > 1 {
            course_id = format!("{import_key}-{n}");
        }
        match db.get_course(&course_id)? {
            None => break,
            Some(c) if owned_by_import(&c, &import_key) => {
                existing = Some(c);
                break;
            }
            Some(_) => {}
        }
    }
    let line_total: usize = chapters
        .iter()
        .map(|c| c.leaf_count().min(MAX_LINES_PER_CHAPTER))
        .sum();
    let mut description = format!(
        "Imported study with {} chapters and {} lines.",
        chapters.len(),
        line_total
    );
    if let Some(url) = &opts.source_url {
        description.push_str(&format!(" Source: {url}"));
    }

    let mut result = StudyImportResult {
        course_id: course_id.clone(),
        title: title.clone(),
        side: course_side.to_string(),
        chapters: chapters.len(),
        skipped,
        ..Default::default()
    };

    let mut tags = existing
        .map(|c| c.tags)
        .unwrap_or_else(|| "lichess-study".to_string());
    if !tags
        .split(',')
        .any(|t| t.trim() == import_key_tag(&import_key))
    {
        tags = format!("{tags},{}", import_key_tag(&import_key));
    }
    let mut kept_chapters: HashSet<String> = HashSet::new();
    let mut kept_lines: HashSet<String> = HashSet::new();
    db.run_in_savepoint(|db| {
        db.insert_course(&CourseRecord {
            id: course_id.clone(),
            title: title.clone(),
            description: description.clone(),
            side: course_side.to_string(),
            source: "lichess_study".to_string(),
            tags: tags.clone(),
            thumbnail_fen: START_FEN.to_string(),
        })?;
        for (ci, ch) in chapters.iter().enumerate() {
            let chapter_id = format!("{course_id}-ch{:02}-{}", ci + 1, slug(&ch.name, 30));
            let mut chapter_description = ch.root_comment.clone();
            if ch.is_custom_start() {
                let note = "Starts from a custom position (not an opening line).";
                chapter_description = if chapter_description.is_empty() {
                    note.to_string()
                } else {
                    format!("{note} {chapter_description}")
                };
            }
            kept_chapters.insert(chapter_id.clone());
            db.insert_course_chapter(&CourseChapterRecord {
                id: chapter_id.clone(),
                course_id: course_id.clone(),
                title: ch.name.clone(),
                description: chapter_description,
                sort_order: ci as i32,
            })?;
            let side = chapter_side(ch);
            for (li, path) in ch.paths().into_iter().enumerate() {
                let edges_before = db.repertoire_move_count()?;
                let line_id_probe = format!(
                    "{chapter_id}:study:{li}-{}:{}",
                    path.title,
                    path.ucis.join("-")
                );
                let existed = db.get_course_line(&line_id_probe)?.is_some();
                let line_id = tree::import_course_line_detailed(
                    db,
                    &ch.start_fen,
                    &path.ucis,
                    side,
                    "study",
                    &chapter_id,
                    &path.title,
                    &path.description,
                    li as i32,
                    Some(path.pgn),
                )?;
                kept_lines.insert(line_id);
                result.lines += 1;
                if !existed {
                    result.new_lines += 1;
                }
                result.new_edges += db.repertoire_move_count()?.saturating_sub(edges_before);
            }
        }
        // Reconcile: drop rows of this course that the study no longer has.
        for old in db.get_course_chapters(&course_id)? {
            if !kept_chapters.contains(&old.id) {
                result.removed_lines += db.get_course_lines(&old.id)?.len();
                db.delete_course_chapter(&old.id)?;
                result.removed_chapters += 1;
                continue;
            }
            for line in db.get_course_lines(&old.id)? {
                if !kept_lines.contains(&line.id) {
                    db.delete_course_line(&line.id)?;
                    result.removed_lines += 1;
                }
            }
        }
        Ok(())
    })?;
    Ok(result)
}

// ------------------------------------------------------------- input forms

/// Extract a Lichess study id from a bare id or a study URL.
pub fn parse_study_id(input: &str) -> Option<String> {
    let s = input.trim().trim_end_matches('/');
    let s = s.strip_suffix(".pgn").unwrap_or(s);
    let candidate = if let Some(rest) = s.split("/study/").nth(1) {
        rest.split(['/', '?', '#']).next().unwrap_or("")
    } else if s.contains('/') || s.contains('.') {
        return None;
    } else {
        s
    };
    (candidate.len() == 8 && candidate.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| candidate.to_string())
}

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

fn throttle() {
    let mut last = LAST_REQUEST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *last {
        let wait = Duration::from_millis(1100).saturating_sub(t.elapsed());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    *last = Some(Instant::now());
}

/// Fetch a study PGN from Lichess: one request at a time, >= 1 s apart,
/// waiting 60 s once on HTTP 429. `token` may be empty (public studies).
pub fn fetch_study_pgn_blocking(study_id: &str, token: &str) -> Result<String, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let client = lichess_client::LichessClient::new(token);
    for attempt in 0..2 {
        throttle();
        match rt.block_on(client.fetch_study_pgn(study_id)) {
            Err(e) if e.contains("429") && attempt == 0 => {
                std::thread::sleep(Duration::from_secs(60));
            }
            other => return other,
        }
    }
    Err("Lichess kept answering 429 Too Many Requests".to_string())
}

/// Import from a local `.pgn` path, a study URL or a study id.
pub fn import_study_input(
    db: &mut SqliteStore,
    input: &str,
    side: &str,
    title: Option<&str>,
) -> Result<StudyImportResult, String> {
    let trimmed = input.trim().trim_matches('"');
    let path = Path::new(trimmed);
    let mut opts = StudyImportOptions {
        side: side.to_string(),
        title: title.map(str::to_string),
        ..Default::default()
    };
    if path.is_file() {
        let text = crate::textfix::read_text_file(path)?;
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "study".to_string());
        if let Some(id) =
            parse_study_id(&stem).or_else(|| stem.split(['-', '_', ' ']).find_map(parse_study_id))
        {
            opts.course_id = Some(format!("lichess-study-{}", id.to_lowercase()));
            opts.source_url = Some(format!("https://lichess.org/study/{id}"));
        } else {
            opts.course_id = Some(format!("study-{}", slug(&stem, 40)));
        }
        return import_study_pgn(db, &text, &opts, &stem);
    }
    let id = parse_study_id(trimmed)
        .ok_or_else(|| format!("'{trimmed}' is neither a .pgn file nor a Lichess study id/URL"))?;
    let token = std::env::var("LICHESS_API_KEY").unwrap_or_default();
    let text = fetch_study_pgn_blocking(&id, &token)?;
    opts.course_id = Some(format!("lichess-study-{}", id.to_lowercase()));
    opts.source_url = Some(format!("https://lichess.org/study/{id}"));
    import_study_pgn(db, &text, &opts, &format!("Lichess study {id}"))
}

// ------------------------------------------------------------- directories

#[derive(Debug, Clone, Default)]
pub struct IndexEntry {
    pub id: String,
    pub side: Option<String>,
    pub title: Option<String>,
    pub file: Option<String>,
}

/// Read a research index: a JSON array of `{id, url, title, side, ...}`.
pub fn read_study_index(path: &Path) -> Result<Vec<IndexEntry>, String> {
    let text = crate::textfix::read_text_file(path)?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("bad index JSON '{}': {e}", path.display()))?;
    let items = value
        .as_array()
        .cloned()
        .or_else(|| value.get("studies").and_then(|v| v.as_array()).cloned())
        .ok_or_else(|| "index must be a JSON array of study objects".to_string())?;
    let get = |o: &serde_json::Value, k: &str| {
        o.get(k)
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .filter(|s| !s.is_empty())
    };
    Ok(items
        .iter()
        .filter_map(|o| {
            let id = get(o, "id").or_else(|| get(o, "url").and_then(|u| parse_study_id(&u)))?;
            Some(IndexEntry {
                id,
                side: get(o, "side"),
                title: get(o, "title"),
                file: get(o, "file"),
            })
        })
        .collect())
}

fn entry_for_file<'a>(index: &'a [IndexEntry], file: &Path) -> Option<&'a IndexEntry> {
    let name = file.file_name()?.to_string_lossy().to_lowercase();
    let stem = file.file_stem()?.to_string_lossy().to_lowercase();
    index.iter().find(|e| {
        e.file.as_deref().is_some_and(|f| {
            Path::new(f)
                .file_name()
                .is_some_and(|n| n.to_string_lossy().to_lowercase() == name)
        }) || stem.contains(&e.id.to_lowercase())
    })
}

/// (file name, import result) for one file of a directory import.
pub type DirImportOutcome = (String, Result<StudyImportResult, String>);

/// Import every `.pgn` in `dir` (non-recursive). The side comes from the index
/// entry, else from a `white`/`black` folder name, else from chapter orientation.
pub fn import_study_dir(
    db: &mut SqliteStore,
    dir: &Path,
    index: &[IndexEntry],
) -> Result<Vec<DirImportOutcome>, String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read '{}': {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pgn")))
        .collect();
    files.sort();
    let dir_side = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .and_then(|n| match n.as_str() {
            "white" => Some("White"),
            "black" => Some("Black"),
            _ => None,
        });
    let mut results = Vec::new();
    for file in files {
        let label = file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let entry = entry_for_file(index, &file);
        let side = entry
            .and_then(|e| e.side.as_deref())
            .and_then(canonical_side)
            .or(dir_side)
            .unwrap_or("auto");
        let outcome = (|| {
            let text = crate::textfix::read_text_file(&file)?;
            let stem = file
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut opts = StudyImportOptions {
                side: side.to_string(),
                title: entry.and_then(|e| e.title.clone()),
                ..Default::default()
            };
            match entry {
                Some(e) => {
                    opts.course_id = Some(format!("lichess-study-{}", e.id.to_lowercase()));
                    opts.source_url = Some(format!("https://lichess.org/study/{}", e.id));
                }
                None => opts.course_id = Some(format!("study-{}", slug(&stem, 40))),
            }
            import_study_pgn(db, &text, &opts, &stem)
        })();
        results.push((label, outcome));
    }
    Ok(results)
}

#[allow(dead_code)]
fn fen_of(pos: &Chess) -> String {
    Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STUDY: &str = r#"[Event "Test Study: Intro"]
[StudyName "Test Study"]
[ChapterName "Intro"]
[Orientation "white"]
[ChapterURL "https://lichess.org/study/abcd1234/xyz"]

{ Take the center. [%cal Ge2e4] } 1. e4 { Best by test. } e5 ( 1... c5 { Sicilian } 2. Nf3 ( 2. c3 { Alapin } ) 2... d6 ) 2. Nf3 Nc6 3. Bc4 *

[Event "Test Study: Endgame"]
[StudyName "Test Study"]
[ChapterName "Endgame"]
[Orientation "black"]
[FEN "8/8/4k3/8/8/4K3/4P3/8 w - - 0 1"]
[SetUp "1"]

1. Kd3 Kd5 *

[Event "Test Study: Notes"]
[StudyName "Test Study"]
[ChapterName "Notes"]

{ only text } *

[Event "Test Study: Chess960"]
[StudyName "Test Study"]
[ChapterName "960"]
[Variant "Chess960"]

1. e4 e5 *
"#;

    fn store() -> SqliteStore {
        let db = SqliteStore::new_in_memory().unwrap();
        for stmt in db_manager::schema_bootstrap_statements() {
            db.conn.execute_batch(stmt).unwrap();
        }
        db
    }

    #[test]
    fn nested_variations_become_one_path_per_leaf() {
        let games = pgn_processor::split_games(STUDY);
        let ch = parse_chapter(&games[0], "x").unwrap();
        assert_eq!(ch.name, "Intro");
        assert_eq!(ch.root_comment, "Take the center.");
        let paths = ch.paths();
        // leaves: main line (Bc4), 1...c5 2.Nf3 d6, 1...c5 2.c3
        assert_eq!(paths.len(), 3);
        assert_eq!(paths[0].title, "Intro: main line");
        assert_eq!(paths[0].ucis.len(), 5);
        assert!(paths[1].title.contains("1...c5"));
        assert!(paths[2].title.contains("2.c3") || paths[2].title.contains("1...c5"));
        assert!(paths[0].description.contains("Best by test."));
        assert!(paths[1].description.contains("Sicilian"));
        assert!(!paths[0].description.contains("%cal"));
        // the generated PGN parses back to the same moves
        let reparsed = pgn_processor::parse_pgn(&paths[0].pgn);
        assert_eq!(reparsed.moves, vec!["e4", "e5", "Nf3", "Nc6", "Bc4"]);
    }

    #[test]
    fn imports_course_with_chapters_custom_fen_and_skips() {
        let mut db = store();
        let opts = StudyImportOptions {
            side: "auto".into(),
            ..Default::default()
        };
        let res = import_study_pgn(&mut db, STUDY, &opts, "fallback").unwrap();
        assert_eq!(res.title, "Test Study");
        assert_eq!(res.side, "Mixed");
        assert_eq!(res.chapters, 2);
        assert_eq!(res.lines, 4);
        assert_eq!(res.skipped.len(), 2, "{:?}", res.skipped);
        let chapters = db.get_course_chapters(&res.course_id).unwrap();
        assert_eq!(chapters.len(), 2);
        assert!(chapters[1].description.contains("custom position"));
        let lines = db.get_course_lines(&chapters[1].id).unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].pgn.as_deref().unwrap().contains("[FEN"));

        // idempotent
        let again = import_study_pgn(&mut db, STUDY, &opts, "fallback").unwrap();
        assert_eq!(again.new_lines, 0);
        let total: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM course_lines", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 4);
    }

    #[test]
    fn forced_side_applies_to_all_chapters() {
        let mut db = store();
        let opts = StudyImportOptions {
            side: "Black".into(),
            title: Some("Mine".into()),
            ..Default::default()
        };
        let res = import_study_pgn(&mut db, STUDY, &opts, "fallback").unwrap();
        assert_eq!(res.side, "Black");
        assert_eq!(res.title, "Mine");
    }

    #[test]
    fn parses_study_ids_and_urls() {
        assert_eq!(parse_study_id("abcd1234").as_deref(), Some("abcd1234"));
        assert_eq!(
            parse_study_id("https://lichess.org/study/abcd1234/EfGh5678").as_deref(),
            Some("abcd1234")
        );
        assert_eq!(
            parse_study_id("https://lichess.org/api/study/abcd1234.pgn").as_deref(),
            Some("abcd1234")
        );
        assert_eq!(parse_study_id("C:\\x\\file.pgn"), None);
        assert_eq!(parse_study_id("short"), None);
    }

    #[test]
    fn illegal_move_cuts_only_its_branch() {
        let ch = parse_chapter(
            "[Event \"x\"]\n\n1. e4 e5 ( 1... Qh4 2. Nf3 ) 2. Nf3 *\n",
            "c",
        )
        .unwrap();
        // Qh4 is illegal for black on move 1 -> the branch (and 2.Nf3 inside it) is dropped
        let paths = ch.paths();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].ucis, vec!["e2e4", "e7e5", "g1f3"]);
    }

    #[test]
    fn index_and_directory_import() {
        let dir = std::env::temp_dir().join(format!("forge-study-test-{}", std::process::id()));
        let white = dir.join("white");
        std::fs::create_dir_all(&white).unwrap();
        std::fs::write(
            white.join("abcd1234.pgn"),
            "[Event \"S: C1\"]\n[ChapterName \"C1\"]\n\n1. d4 d5 2. c4 *\n",
        )
        .unwrap();
        let index_path = dir.join("white-studies.json");
        std::fs::write(
            &index_path,
            r#"[{"id":"abcd1234","url":"https://lichess.org/study/abcd1234","title":"Queen's Gambit Study","side":"White"}]"#,
        )
        .unwrap();
        let index = read_study_index(&index_path).unwrap();
        assert_eq!(index.len(), 1);
        let mut db = store();
        let results = import_study_dir(&mut db, &white, &index).unwrap();
        assert_eq!(results.len(), 1);
        let res = results[0].1.as_ref().unwrap();
        assert_eq!(res.course_id, "lichess-study-abcd1234");
        assert_eq!(res.title, "Queen's Gambit Study");
        assert_eq!(res.side, "White");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_never_overwrites_a_foreign_course_with_the_same_id() {
        let mut db = store();
        db.insert_course(&CourseRecord {
            id: "study-mine".into(),
            title: "My own course".into(),
            description: "hand made".into(),
            side: "White".into(),
            source: "user".into(),
            tags: "x".into(),
            thumbnail_fen: START_FEN.into(),
        })
        .unwrap();
        let opts = StudyImportOptions {
            side: "auto".into(),
            course_id: Some("study-mine".into()),
            ..Default::default()
        };
        let a = import_study_pgn(&mut db, STUDY, &opts, "f").unwrap();
        assert_eq!(a.course_id, "study-mine-2");
        let mine = db.get_course("study-mine").unwrap().unwrap();
        assert_eq!(mine.title, "My own course");
        assert_eq!(mine.source, "user");
        assert!(db.get_course_chapters("study-mine").unwrap().is_empty());
        // re-import reuses its own course
        let b = import_study_pgn(&mut db, STUDY, &opts, "f").unwrap();
        assert_eq!(b.course_id, "study-mine-2");
        assert_eq!(b.new_lines, 0);
    }

    #[test]
    fn reimport_removes_vanished_chapters_and_lines_only_in_its_course() {
        let mut db = store();
        let opts = StudyImportOptions {
            side: "auto".into(),
            ..Default::default()
        };
        let a = import_study_pgn(&mut db, STUDY, &opts, "f").unwrap();
        assert_eq!(a.lines, 4);
        let other = import_study_pgn(
            &mut db,
            STUDY,
            &StudyImportOptions {
                side: "auto".into(),
                course_id: Some("other".into()),
                ..Default::default()
            },
            "f",
        )
        .unwrap();
        // the study loses the endgame chapter and two variations
        let smaller = "[StudyName \"Test Study\"]
[ChapterName \"Intro\"]
[Orientation \"white\"]

1. e4 e5 2. Nf3 Nc6 3. Bc4 *
";
        let b = import_study_pgn(&mut db, smaller, &opts, "f").unwrap();
        assert_eq!(b.course_id, a.course_id);
        assert_eq!(b.removed_chapters, 1);
        assert!(b.removed_lines >= 3, "{}", b.removed_lines);
        assert_eq!(db.get_course_chapters(&a.course_id).unwrap().len(), 1);
        assert_eq!(db.get_course_chapters(&other.course_id).unwrap().len(), 2);
    }
}
