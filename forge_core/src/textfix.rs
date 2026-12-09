//! Text decoding and repair helpers for imported course content.
//!
//! PGN exports from some sites are Windows-1252 rather than UTF-8. Reading
//! them with a lossy UTF-8 decoder turns every accented letter and en dash
//! into U+FFFD. `decode_text_bytes` avoids that at import time, and
//! `repair_database_text` fixes titles that were already damaged.

use db_manager::SqliteStore;
use std::collections::BTreeMap;
use std::path::Path;

const REPLACEMENT: char = '\u{FFFD}';

/// Windows-1252 code points for bytes 0x80..=0x9F (0 = undefined in cp1252).
const CP1252_HIGH: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC,
    0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

fn cp1252_char(b: u8) -> char {
    match b {
        0x80..=0x9F => match CP1252_HIGH[(b - 0x80) as usize] {
            0 => b as char,
            cp => char::from_u32(cp as u32).unwrap_or(REPLACEMENT),
        },
        _ => b as char, // ASCII and Latin-1 range map 1:1
    }
}

fn cp1252_byte(c: char) -> Option<u8> {
    let cp = c as u32;
    if cp < 0x80 || (0xA0..=0xFF).contains(&cp) {
        return Some(cp as u8);
    }
    if cp <= 0xFFFF {
        if let Some(i) = CP1252_HIGH.iter().position(|&x| x as u32 == cp && x != 0) {
            return Some(0x80 + i as u8);
        }
    }
    None
}

/// Decode file bytes: UTF-8 (BOM stripped) when valid, Windows-1252 otherwise.
/// Never produces U+FFFD for well-formed input of either encoding.
pub fn decode_text_bytes(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| cp1252_char(b)).collect(),
    }
}

/// Read a text file with `decode_text_bytes`.
pub fn read_text_file(path: &Path) -> Result<String, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("failed reading '{}': {e}", path.display()))?;
    Ok(decode_text_bytes(&bytes))
}

/// Undo "UTF-8 bytes decoded as Windows-1252" mojibake (e.g. `GÃ¶ring`).
/// Returns `None` when the text does not look like mojibake.
pub fn repair_mojibake(s: &str) -> Option<String> {
    if !s.chars().any(|c| matches!(c, 'Ã' | 'Â' | 'â')) {
        return None;
    }
    let bytes: Option<Vec<u8>> = s.chars().map(cp1252_byte).collect();
    let fixed = String::from_utf8(bytes?).ok()?;
    (fixed != s).then_some(fixed)
}

/// Fallback fixes for the replacement characters seen in known titles.
fn known_replacement_fix(s: &str) -> Option<String> {
    if !s.contains(REPLACEMENT) {
        return None;
    }
    let mut out = s.to_string();
    for (bad, good) in [
        ("G\u{FFFD}ring", "Göring"),
        ("R\u{FFFD}ti", "Réti"),
        (" \u{FFFD} ", " – "),
        ("Nimzowitsch\u{FFFD}", "Nimzowitsch–"),
        ("Gr\u{FFFD}nfeld", "Grünfeld"),
        ("\u{FFFD}\u{FFFD}", "\u{FFFD}"),
    ] {
        out = out.replace(bad, good);
    }
    (out != s).then_some(out)
}

/// `pattern` may contain U+FFFD; each one stands for exactly one character
/// of `candidate`. All other characters must match exactly.
fn wildcard_match(pattern: &str, candidate: &str) -> bool {
    let mut p = pattern.chars();
    let mut c = candidate.chars();
    loop {
        match (p.next(), c.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a == REPLACEMENT || a == b => {}
            _ => return false,
        }
    }
}

/// Repair one string using clean candidate texts (from the source PGNs) and
/// the known-replacement table. Returns `None` when nothing changes.
pub fn repair_text(s: &str, candidates: &[String]) -> Option<String> {
    if let Some(fixed) = repair_mojibake(s) {
        return Some(fixed);
    }
    if !s.contains(REPLACEMENT) {
        return None;
    }
    let collapsed = s.replace("\u{FFFD}\u{FFFD}", "\u{FFFD}");
    for pattern in [s, collapsed.as_str()] {
        let mut hits = candidates
            .iter()
            .filter(|c| !c.contains(REPLACEMENT) && wildcard_match(pattern, c));
        if let (Some(first), None) = (hits.next(), hits.next()) {
            return Some(first.clone());
        }
    }
    known_replacement_fix(s)
}

/// Clean titles and whole games collected from source PGN files.
#[derive(Default)]
pub struct SourceTexts {
    /// Header values (Event, ChapterName, Opening, White, Black) that contain no U+FFFD.
    pub titles: Vec<String>,
    /// (Event header, full game text) for games without U+FFFD.
    pub games: Vec<(String, String)>,
}

impl SourceTexts {
    /// Collect every `.pgn` file under `dir` (recursively).
    pub fn collect_dir(&mut self, dir: &Path) -> Result<usize, String> {
        let mut files = 0usize;
        let entries = std::fs::read_dir(dir)
            .map_err(|e| format!("cannot read directory '{}': {e}", dir.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files += self.collect_dir(&path)?;
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pgn"))
            {
                let text = read_text_file(&path)?;
                self.add_pgn(&text);
                files += 1;
            }
        }
        Ok(files)
    }

    pub fn add_pgn(&mut self, text: &str) {
        for game in pgn_processor::split_games(text) {
            let parsed = pgn_processor::parse_pgn(&game);
            for key in ["Event", "ChapterName", "Opening", "White", "Black"] {
                if let Some(v) = parsed.headers.get(key) {
                    if !v.is_empty() && !v.contains(REPLACEMENT) && !self.titles.contains(v) {
                        self.titles.push(v.clone());
                    }
                }
            }
            if let Some(event) = parsed.headers.get("Event") {
                self.games.push((event.clone(), game.trim().to_string()));
            }
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RepairReport {
    /// column label -> number of values changed
    pub changed: BTreeMap<String, usize>,
    /// (column, id, before, after) samples for display
    pub samples: Vec<(String, String, String, String)>,
    pub scanned: usize,
}

impl RepairReport {
    pub fn total(&self) -> usize {
        self.changed.values().sum()
    }
}

/// Fix damaged text in course titles, descriptions, chapter and line names and
/// line PGNs (which carry the comments). `dry_run` reports without writing.
pub fn repair_database_text(
    db: &mut SqliteStore,
    sources: &SourceTexts,
    dry_run: bool,
) -> Result<RepairReport, String> {
    // One transaction: a failure part-way leaves the database untouched.
    db.run_in_savepoint(|db| repair_database_text_inner(db, sources, dry_run))
}

fn repair_database_text_inner(
    db: &mut SqliteStore,
    sources: &SourceTexts,
    dry_run: bool,
) -> Result<RepairReport, String> {
    let mut report = RepairReport::default();
    let specs: [(&str, &str, &str); 8] = [
        ("courses", "title", "id"),
        ("courses", "description", "id"),
        ("courses", "tags", "id"),
        ("course_chapters", "title", "id"),
        ("course_chapters", "description", "id"),
        ("course_lines", "title", "id"),
        ("course_lines", "description", "id"),
        ("course_lines", "pgn", "id"),
    ];
    for (table, col, key) in specs {
        let sql = format!("SELECT {key}, {col} FROM {table} WHERE {col} IS NOT NULL");
        let rows: Vec<(String, String)> = {
            let mut stmt = db.conn.prepare(&sql).map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?;
            mapped
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        report.scanned += rows.len();
        for (id, value) in rows {
            let fixed = if col == "pgn" {
                repair_pgn_text(&value, sources)
            } else {
                repair_text(&value, &sources.titles)
            };
            let Some(fixed) = fixed else { continue };
            let label = format!("{table}.{col}");
            *report.changed.entry(label.clone()).or_default() += 1;
            if report.samples.len() < 20 {
                report
                    .samples
                    .push((label, id.clone(), preview(&value), preview(&fixed)));
            }
            if !dry_run {
                db.conn
                    .execute(
                        &format!("UPDATE {table} SET {col} = ?1 WHERE {key} = ?2"),
                        rusqlite::params![fixed, id],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(report)
}

fn preview(s: &str) -> String {
    let one_line: String = s.chars().take(80).collect::<String>().replace('\n', " ");
    one_line
}

fn repair_pgn_text(pgn: &str, sources: &SourceTexts) -> Option<String> {
    if let Some(fixed) = repair_mojibake(pgn) {
        return Some(fixed);
    }
    if !pgn.contains(REPLACEMENT) {
        return None;
    }
    // Prefer the clean source game with the same Event header and moves.
    let parsed = pgn_processor::parse_pgn(pgn);
    if let Some(event) = parsed.headers.get("Event") {
        let mut hits = sources.games.iter().filter(|(e, g)| {
            wildcard_match(event, e) && pgn_processor::parse_pgn(g).moves == parsed.moves
        });
        if let (Some((_, game)), None) = (hits.next(), hits.next()) {
            return Some(game.clone());
        }
    }
    let collapsed = pgn.replace("\u{FFFD}\u{FFFD}", "\u{FFFD}");
    repair_text(&collapsed, &sources.titles).or_else(|| known_replacement_fix(pgn))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_cp1252_when_not_utf8() {
        // "Göring – Réti" in Windows-1252
        let bytes = b"G\xF6ring \x96 R\xE9ti";
        assert_eq!(decode_text_bytes(bytes), "Göring – Réti");
        assert!(!decode_text_bytes(bytes).contains(REPLACEMENT));
    }

    #[test]
    fn keeps_valid_utf8_and_strips_bom() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("Göring – Réti".as_bytes());
        assert_eq!(decode_text_bytes(&bytes), "Göring – Réti");
    }

    #[test]
    fn repairs_mojibake_round_trip() {
        assert_eq!(repair_mojibake("GÃ¶ring").as_deref(), Some("Göring"));
        assert_eq!(repair_mojibake("A â€“ B").as_deref(), Some("A – B"));
        assert_eq!(repair_mojibake("Göring"), None);
    }

    #[test]
    fn repairs_replacement_chars_from_sources_then_known_table() {
        let sources = vec!["Göring Gambit".to_string(), "Réti".to_string()];
        assert_eq!(
            repair_text("G\u{FFFD}ring Gambit", &sources).as_deref(),
            Some("Göring Gambit")
        );
        // no source: falls back to the known table
        assert_eq!(
            repair_text("King's Indian Defence \u{FFFD} A Practical", &[]).as_deref(),
            Some("King's Indian Defence – A Practical")
        );
        assert_eq!(repair_text("R\u{FFFD}ti", &[]).as_deref(), Some("Réti"));
        assert_eq!(repair_text("clean", &sources), None);
    }

    #[test]
    fn repairs_database_titles_and_respects_dry_run() {
        let mut db = SqliteStore::new_in_memory().unwrap();
        for stmt in db_manager::schema_bootstrap_statements() {
            db.conn.execute_batch(stmt).unwrap();
        }
        db.conn
            .execute(
                "INSERT INTO courses (id, title, side, source) VALUES ('c1', 'G\u{FFFD}ring Gambit', 'White', 'chessreps')",
                [],
            )
            .unwrap();
        let sources = SourceTexts::default();
        let dry = repair_database_text(&mut db, &sources, true).unwrap();
        assert_eq!(dry.total(), 1);
        let still: String = db
            .conn
            .query_row("SELECT title FROM courses WHERE id='c1'", [], |r| r.get(0))
            .unwrap();
        assert!(still.contains(REPLACEMENT));
        let real = repair_database_text(&mut db, &sources, false).unwrap();
        assert_eq!(real.total(), 1);
        let title: String = db
            .conn
            .query_row("SELECT title FROM courses WHERE id='c1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Göring Gambit");
        assert_eq!(
            repair_database_text(&mut db, &sources, false)
                .unwrap()
                .total(),
            0
        );
    }

    #[test]
    fn repair_is_all_or_nothing() {
        let mut db = SqliteStore::new_in_memory().unwrap();
        for stmt in db_manager::schema_bootstrap_statements() {
            db.conn.execute_batch(stmt).unwrap();
        }
        db.conn
            .execute(
                "INSERT INTO courses (id, title, description, side, source) VALUES ('c1', 'G\u{FFFD}ring', 'R\u{FFFD}ti', 'White', 'chessreps')",
                [],
            )
            .unwrap();
        // the description update (second step) fails
        db.conn
            .execute_batch(
                "CREATE TRIGGER boom BEFORE UPDATE OF description ON courses
                 BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )
            .unwrap();
        assert!(repair_database_text(&mut db, &SourceTexts::default(), false).is_err());
        let title: String = db
            .conn
            .query_row("SELECT title FROM courses WHERE id='c1'", [], |r| r.get(0))
            .unwrap();
        assert!(title.contains(REPLACEMENT), "title must be rolled back");
    }
}
