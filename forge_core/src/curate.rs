//! Course reconciliation: compare imported ChessReps courses by move sequence,
//! report overlaps and gaps, and (reversibly) fill them.
//!
//! Nothing here edits a bulk course. Additions are copies of existing course
//! lines (same graph path, same pgn/comments) placed in other courses, and every
//! addition is recorded in `curation_log` so `undo` removes only those.

use crate::opening_names::opening_name;
use db_manager::{CourseChapterRecord, CourseLineRecord, CourseRecord, SqliteStore};
use std::collections::{BTreeMap, HashMap, HashSet};

const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// Titles of the bulk repertoires; they are never a gap-fill target or a duplicate.
const BULK_TITLES: &[&str] = &[
    "black prep",
    "full white repertoire with the vienna and common responses",
    "1.d4",
    "1.e4 e5",
    "responding to weird moves",
    "how to crush the early queen attacks",
    "counter 1.e4 with 1...e5",
];

/// A course whose smaller side is covered at least this much by a larger one is a duplicate.
pub const DUPLICATE_THRESHOLD: f64 = 0.95;
/// ...provided the smaller course has at least this share of the larger one's lines.
pub const DUPLICATE_MIN_SIZE_RATIO: f64 = 0.5;
/// Minimum lines for a bulk-only opening group to become a new course.
pub const MIN_GROUP_LINES: usize = 5;
const MIN_GROUP_DEPTH: usize = 4;
const MAX_GROUP_LINES: usize = 30;

#[derive(Debug, Clone)]
pub struct LineData {
    pub id: String,
    pub course: usize,
    pub chapter_id: String,
    pub title: String,
    pub sort_order: i32,
    pub ucis: Vec<String>,
    pub sans: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CourseData {
    pub id: String,
    pub title: String,
    pub side: String,
    pub tags: String,
    pub lines: Vec<usize>,
    pub prefix: Vec<String>,
    pub bulk: bool,
}

#[derive(Debug, Default)]
pub struct Data {
    pub courses: Vec<CourseData>,
    pub lines: Vec<LineData>,
    /// Previously curated lines per course index (for idempotence only).
    pub curated_lines: Vec<(usize, Vec<String>)>,
    pub skipped_custom_start: usize,
}

#[derive(Debug, Clone)]
pub struct Duplicate {
    pub small: usize,
    pub large: usize,
    pub coverage: f64,
}

#[derive(Debug, Clone)]
pub struct Family {
    pub name: String,
    pub side: String,
    pub courses: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct NewCourse {
    pub id: String,
    pub title: String,
    pub description: String,
    pub side: String,
    pub name: String,
    pub prefix_ucis: Vec<String>,
    pub prefix_sans: Vec<String>,
    pub lines: Vec<usize>,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub data: Data,
    pub families: Vec<Family>,
    pub duplicates: Vec<Duplicate>,
    /// (target course, bulk course) -> bulk lines missing from the target
    pub gaps: BTreeMap<(usize, usize), Vec<usize>>,
    /// bulk line -> target course (every bulk line a specific course covers)
    pub assigned: HashMap<usize, usize>,
    pub new_courses: Vec<NewCourse>,
    pub leftover: Vec<usize>,
}

fn is_bulk_title(title: &str) -> bool {
    let t = title.trim().to_lowercase();
    BULK_TITLES.contains(&t.as_str())
}

fn common_prefix(seqs: &[&Vec<String>]) -> Vec<String> {
    let Some(first) = seqs.first() else {
        return Vec::new();
    };
    let mut n = first.len();
    for s in &seqs[1..] {
        n = n.min(
            first
                .iter()
                .zip(s.iter())
                .take_while(|(a, b)| a == b)
                .count(),
        );
    }
    first[..n].to_vec()
}

fn has_tag(tags: &str, tag: &str) -> bool {
    tags.split(',').any(|t| t.trim().eq_ignore_ascii_case(tag))
}

fn slug(s: &str) -> String {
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
    let parts: Vec<&str> = raw.split('-').filter(|p| !p.is_empty()).collect();
    parts.join("-")
}

fn fnv(s: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

/// "1.e4 e5 2.Nf3" style text from SAN moves.
pub fn move_text(sans: &[String]) -> String {
    let mut out = String::new();
    for (i, san) in sans.iter().enumerate() {
        if i % 2 == 0 {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&format!("{}.{san}", i / 2 + 1));
        } else {
            out.push(' ');
            out.push_str(san);
        }
    }
    out
}

/// Load every non-curated ChessReps line with its UCI/SAN path from the standard start.
pub fn load_data(db: &SqliteStore) -> Result<Data, String> {
    db.ensure_curation_schema()?;
    let curated_courses: HashSet<String> = db
        .curation_log_entries("course")?
        .into_iter()
        .map(|e| e.ref_id)
        .collect();
    let curated_lines: HashSet<String> = db
        .curation_log_entries("line")?
        .into_iter()
        .map(|e| e.ref_id)
        .collect();

    let mut data = Data::default();
    let mut course_index: HashMap<String, usize> = HashMap::new();
    {
        let mut stmt = db
            .conn
            .prepare(
                "SELECT id, title, side, tags FROM courses WHERE source = 'chessreps' ORDER BY id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, title, side, tags) = row.map_err(|e| e.to_string())?;
            if curated_courses.contains(&id) {
                continue;
            }
            course_index.insert(id.clone(), data.courses.len());
            data.courses.push(CourseData {
                id,
                title,
                side,
                tags,
                lines: Vec::new(),
                prefix: Vec::new(),
                bulk: false,
            });
        }
    }

    // line id -> (course index, chapter, title, sort, standard root?)
    struct Meta {
        course: usize,
        chapter_id: String,
        title: String,
        sort_order: i32,
        standard: bool,
    }
    let mut meta: Vec<(String, Meta)> = Vec::new();
    {
        let mut stmt = db
            .conn
            .prepare(
                "SELECT l.id, ch.course_id, ch.id, l.title, l.sort_order, n.fen
                 FROM course_lines l
                 JOIN course_chapters ch ON ch.id = l.chapter_id
                 JOIN repertoire_nodes n ON n.id = l.root_node_id
                 ORDER BY ch.course_id, ch.sort_order, l.sort_order, l.id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i32>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, course_id, chapter_id, title, sort_order, fen) =
                row.map_err(|e| e.to_string())?;
            let Some(&course) = course_index.get(&course_id) else {
                continue;
            };
            meta.push((
                id,
                Meta {
                    course,
                    chapter_id,
                    title,
                    sort_order,
                    standard: fen == START_FEN,
                },
            ));
        }
    }

    let mut moves: HashMap<String, (Vec<String>, Vec<String>)> = HashMap::new();
    {
        let mut stmt = db
            .conn
            .prepare(
                "SELECT lm.line_id, rm.uci, rm.san
                 FROM course_line_moves lm JOIN repertoire_moves rm ON rm.id = lm.move_id
                 ORDER BY lm.line_id, lm.ply_index",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (line, uci, san) = row.map_err(|e| e.to_string())?;
            let e = moves.entry(line).or_default();
            e.0.push(uci);
            e.1.push(san);
        }
    }

    let mut curated_by_course: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (id, m) in meta {
        let Some((ucis, sans)) = moves.remove(&id) else {
            continue;
        };
        if curated_lines.contains(&id) {
            curated_by_course
                .entry(m.course)
                .or_default()
                .push(ucis.join(" "));
            continue;
        }
        if !m.standard {
            data.skipped_custom_start += 1;
            continue;
        }
        let idx = data.lines.len();
        data.courses[m.course].lines.push(idx);
        data.lines.push(LineData {
            id,
            course: m.course,
            chapter_id: m.chapter_id,
            title: m.title,
            sort_order: m.sort_order,
            ucis,
            sans,
        });
    }
    // Lines copied into other courses by an earlier apply that live in a course we
    // also analyse: only needed to recognise "already present".
    data.curated_lines = curated_by_course.into_iter().collect();

    for c in 0..data.courses.len() {
        let seqs: Vec<&Vec<String>> = data.courses[c]
            .lines
            .iter()
            .map(|&l| &data.lines[l].ucis)
            .collect();
        let prefix = common_prefix(&seqs);
        data.courses[c].prefix = prefix;
        data.courses[c].bulk = is_bulk_title(&data.courses[c].title);
    }
    Ok(data)
}

/// A specific course can anchor a match when its starting moves identify an opening.
fn usable_prefix(prefix: &[String]) -> bool {
    match prefix.len() {
        0 => false,
        1 => !matches!(prefix[0].as_str(), "e2e4" | "d2d4"),
        _ => true,
    }
}

/// Every prefix (length >= 1) of every line of a course, space-joined.
fn prefix_set(data: &Data, course: usize) -> HashSet<String> {
    let mut set = HashSet::new();
    for &l in &data.courses[course].lines {
        let ucis = &data.lines[l].ucis;
        let mut acc = String::new();
        for (i, m) in ucis.iter().enumerate() {
            if i > 0 {
                acc.push(' ');
            }
            acc.push_str(m);
            set.insert(acc.clone());
        }
    }
    for (c, lines) in &data.curated_lines {
        if *c == course {
            for joined in lines {
                let mut acc = String::new();
                for (i, m) in joined.split(' ').enumerate() {
                    if i > 0 {
                        acc.push(' ');
                    }
                    acc.push_str(m);
                    set.insert(acc.clone());
                }
            }
        }
    }
    set
}

fn coverage(data: &Data, small: usize, large_set: &HashSet<String>) -> f64 {
    let lines = &data.courses[small].lines;
    if lines.is_empty() {
        return 0.0;
    }
    let hit = lines
        .iter()
        .filter(|&&l| large_set.contains(&data.lines[l].ucis.join(" ")))
        .count();
    hit as f64 / lines.len() as f64
}

/// Compute the full reconciliation plan from the stored (original) data.
pub fn build_plan(data: Data) -> Plan {
    let n = data.courses.len();
    let sets: Vec<HashSet<String>> = (0..n).map(|c| prefix_set(&data, c)).collect();
    let specific: Vec<usize> = (0..n).filter(|&c| !data.courses[c].bulk).collect();

    // --- duplicates among specific courses of the same side
    let mut duplicates: Vec<Duplicate> = Vec::new();
    let mut tagged: HashSet<usize> = HashSet::new();
    let mut order = specific.clone();
    // larger first; ties by id so the result is deterministic
    order.sort_by(|&a, &b| {
        data.courses[b]
            .lines
            .len()
            .cmp(&data.courses[a].lines.len())
            .then_with(|| data.courses[a].id.cmp(&data.courses[b].id))
    });
    for (i, &large) in order.iter().enumerate() {
        for &small in &order[i + 1..] {
            if tagged.contains(&small) || data.courses[small].side != data.courses[large].side {
                continue;
            }
            if data.courses[small].lines.is_empty() {
                continue;
            }
            let ratio =
                data.courses[small].lines.len() as f64 / data.courses[large].lines.len() as f64;
            if ratio < DUPLICATE_MIN_SIZE_RATIO {
                continue;
            }
            let cov = coverage(&data, small, &sets[large]);
            if cov >= DUPLICATE_THRESHOLD {
                tagged.insert(small);
                duplicates.push(Duplicate {
                    small,
                    large,
                    coverage: cov,
                });
            }
        }
    }

    // --- assignment of bulk lines to the most specific matching course
    let mut candidates: Vec<usize> = specific
        .iter()
        .copied()
        .filter(|&c| usable_prefix(&data.courses[c].prefix) && !tagged.contains(&c))
        .collect();
    candidates.sort_by(|&a, &b| {
        data.courses[b]
            .prefix
            .len()
            .cmp(&data.courses[a].prefix.len())
            .then_with(|| {
                data.courses[b]
                    .lines
                    .len()
                    .cmp(&data.courses[a].lines.len())
            })
            .then_with(|| data.courses[a].id.cmp(&data.courses[b].id))
    });
    let mut assigned: HashMap<usize, usize> = HashMap::new();
    let mut gaps: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    let mut seen_in_target: HashMap<usize, HashSet<String>> = HashMap::new();
    let mut unassigned: Vec<usize> = Vec::new();
    let mut bulk_courses: Vec<usize> = (0..n).filter(|&c| data.courses[c].bulk).collect();
    bulk_courses.sort_by(|&a, &b| data.courses[a].id.cmp(&data.courses[b].id));
    for &b in &bulk_courses {
        for &l in &data.courses[b].lines {
            let line = &data.lines[l];
            let target = candidates.iter().copied().find(|&c| {
                let course = &data.courses[c];
                (course.side == data.courses[b].side || course.side == "Mixed")
                    && line.ucis.len() >= course.prefix.len()
                    && line.ucis[..course.prefix.len()] == course.prefix[..]
            });
            let Some(t) = target else {
                unassigned.push(l);
                continue;
            };
            assigned.insert(l, t);
            let joined = line.ucis.join(" ");
            if sets[t].contains(&joined) {
                continue;
            }
            if !seen_in_target.entry(t).or_default().insert(joined) {
                continue; // another bulk course already contributes this exact line
            }
            gaps.entry((t, b)).or_default().push(l);
        }
    }

    // --- bulk-only groups
    let (new_courses, leftover) = group_uncovered(&data, &unassigned);

    // --- families (nesting of starting moves among usable specific courses)
    let usable: Vec<usize> = specific
        .iter()
        .copied()
        .filter(|&c| usable_prefix(&data.courses[c].prefix))
        .collect();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        let mut r = x;
        while p[r] != r {
            r = p[r];
        }
        let mut c = x;
        while p[c] != r {
            let next = p[c];
            p[c] = r;
            c = next;
        }
        r
    }
    for (i, &a) in usable.iter().enumerate() {
        for &b in &usable[i + 1..] {
            let (pa, pb) = (&data.courses[a].prefix, &data.courses[b].prefix);
            let nested = pa.starts_with(pb) || pb.starts_with(pa);
            if nested && data.courses[a].side == data.courses[b].side {
                let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                parent[ra] = rb;
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &c in &usable {
        let r = find(&mut parent, c);
        groups.entry(r).or_default().push(c);
    }
    let mut families: Vec<Family> = groups
        .into_values()
        .map(|mut members| {
            members.sort_by(|&a, &b| {
                data.courses[a]
                    .prefix
                    .len()
                    .cmp(&data.courses[b].prefix.len())
                    .then_with(|| data.courses[a].id.cmp(&data.courses[b].id))
            });
            let shortest = &data.courses[members[0]];
            let sans = prefix_sans(&data, members[0]);
            let name = name_for(&sans, &shortest.title);
            Family {
                name,
                side: shortest.side.clone(),
                courses: members,
            }
        })
        .collect();
    families.sort_by(|a, b| a.side.cmp(&b.side).then_with(|| a.name.cmp(&b.name)));

    Plan {
        data,
        families,
        duplicates,
        gaps,
        assigned,
        new_courses,
        leftover,
    }
}

fn prefix_sans(data: &Data, course: usize) -> Vec<String> {
    let c = &data.courses[course];
    c.lines
        .first()
        .map(|&l| data.lines[l].sans[..c.prefix.len().min(data.lines[l].sans.len())].to_vec())
        .unwrap_or_default()
}

fn name_for(sans: &[String], fallback: &str) -> String {
    let refs: Vec<&str> = sans.iter().map(String::as_str).collect();
    match opening_name(&refs) {
        Some((name, plies)) if plies >= 3 => name.to_string(),
        _ => fallback.to_string(),
    }
}

fn group_uncovered(data: &Data, unassigned: &[usize]) -> (Vec<NewCourse>, Vec<usize>) {
    let mut leftover: Vec<usize> = Vec::new();
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new(); // (side, lines)
    for side in ["White", "Black"] {
        let mut lines: Vec<usize> = unassigned
            .iter()
            .copied()
            .filter(|&l| data.courses[data.lines[l].course].side == side)
            .collect();
        lines.sort_by(|&a, &b| data.lines[a].ucis.cmp(&data.lines[b].ucis));
        let mut out: Vec<Vec<usize>> = Vec::new();
        split_group(data, lines, MIN_GROUP_DEPTH, &mut out, &mut leftover);
        for g in out {
            groups.push((side.to_string(), g));
        }
    }
    let mut result: Vec<NewCourse> = Vec::new();
    let mut used_titles: HashSet<String> = HashSet::new();
    for (side, lines) in groups {
        let seqs: Vec<&Vec<String>> = lines.iter().map(|&l| &data.lines[l].ucis).collect();
        let prefix_ucis = common_prefix(&seqs);
        let first = &data.lines[lines[0]];
        let prefix_sans: Vec<String> = first.sans[..prefix_ucis.len()].to_vec();
        let name = name_for(&prefix_sans, &move_text(&prefix_sans));
        let mut bulk_titles: Vec<String> = lines
            .iter()
            .map(|&l| data.courses[data.lines[l].course].title.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        bulk_titles.sort();
        let source_text = bulk_titles
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let mut title = format!("{name} ({side})");
        if !used_titles.insert(title.clone()) {
            title = format!("{name} ({side}, {})", move_text(&prefix_sans));
            used_titles.insert(title.clone());
        }
        let description = format!(
            "Curated course: {} lines that start {} ({}), taken from the bulk course {}. \
             They exist only inside that repertoire; the source course is unchanged.",
            lines.len(),
            move_text(&prefix_sans),
            name,
            source_text
        );
        let id = format!(
            "curated-{}-{}-{:08x}",
            slug(&name),
            side.to_lowercase(),
            fnv(&prefix_ucis.join(" "))
        );
        result.push(NewCourse {
            id,
            title,
            description,
            side,
            name,
            prefix_ucis,
            prefix_sans,
            lines,
        });
    }
    (result, leftover)
}

/// Split uncovered lines into coherent groups: each shares >= `depth` starting
/// moves and has at least MIN_GROUP_LINES lines; large buckets split further.
fn split_group(
    data: &Data,
    lines: Vec<usize>,
    depth: usize,
    out: &mut Vec<Vec<usize>>,
    leftover: &mut Vec<usize>,
) {
    let mut buckets: BTreeMap<Vec<String>, Vec<usize>> = BTreeMap::new();
    for l in lines {
        let ucis = &data.lines[l].ucis;
        if ucis.len() < depth {
            leftover.push(l);
        } else {
            buckets.entry(ucis[..depth].to_vec()).or_default().push(l);
        }
    }
    for (_, bucket) in buckets {
        refine(data, bucket, depth, out, leftover);
    }
}

fn refine(
    data: &Data,
    bucket: Vec<usize>,
    depth: usize,
    out: &mut Vec<Vec<usize>>,
    leftover: &mut Vec<usize>,
) {
    if bucket.len() < MIN_GROUP_LINES {
        leftover.extend(bucket);
        return;
    }
    if bucket.len() <= MAX_GROUP_LINES {
        out.push(bucket);
        return;
    }
    let mut children: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut stay: Vec<usize> = Vec::new();
    for l in bucket.iter().copied() {
        match data.lines[l].ucis.get(depth) {
            Some(m) => children.entry(m.clone()).or_default().push(l),
            None => stay.push(l),
        }
    }
    let big = children
        .values()
        .filter(|v| v.len() >= MIN_GROUP_LINES)
        .count();
    if big == 0 {
        out.push(bucket);
        return;
    }
    leftover.extend(stay);
    for (_, child) in children {
        refine(data, child, depth + 1, out, leftover);
    }
}

// ---------------------------------------------------------------- reporting

fn pct(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

fn md_cell(s: &str) -> String {
    s.replace('|', "/")
}

/// Markdown reconciliation report. `applied` describes what is already in the DB.
pub fn render_report(plan: &Plan, applied: &AppliedSummary) -> String {
    let d = &plan.data;
    let mut o = String::new();
    let bulk: Vec<usize> = (0..d.courses.len())
        .filter(|&c| d.courses[c].bulk)
        .collect();
    let specific_count = d.courses.len() - bulk.len();
    let gap_lines: usize = plan.gaps.values().map(Vec::len).sum();
    let bulk_lines: usize = bulk.iter().map(|&c| d.courses[c].lines.len()).sum();

    o.push_str("# Course reconciliation\n\n");
    o.push_str(
        "Generated by `forge_cli curate-report`. Courses are compared by move sequence \
         (UCI paths from the start position), never by title. A specific course \"covers\" a \
         bulk line when the bulk line's moves pass through that course's starting moves \
         (the longest prefix shared by all of the course's lines) and the sides agree. \
         A bulk line is \"present\" in a course when the course has a line with the same \
         moves or a longer line that begins with them. Bulk courses are never modified.\n\n",
    );
    o.push_str("## Summary\n\n");
    o.push_str(&format!(
        "- {} ChessReps courses analysed: {} bulk, {} specific ({} lines skipped for a custom start position).\n",
        d.courses.len(),
        bulk.len(),
        specific_count,
        d.skipped_custom_start
    ));
    o.push_str(&format!(
        "- {} bulk lines in total: {} are covered by a specific course, {} of those are missing there, {} belong to {} bulk-only opening groups, {} are left over (fewer than {} lines per opening).\n",
        bulk_lines,
        plan.assigned.len(),
        gap_lines,
        plan.new_courses.iter().map(|c| c.lines.len()).sum::<usize>(),
        plan.new_courses.len(),
        plan.leftover.len(),
        MIN_GROUP_LINES
    ));
    o.push_str(&format!(
        "- {} duplicate courses (>= {} overlap with a larger course of similar size).\n",
        plan.duplicates.len(),
        pct(DUPLICATE_THRESHOLD)
    ));
    o.push_str(&format!(
        "- Curation status in this database: {}\n\n",
        applied.describe()
    ));

    o.push_str("## Bulk courses\n\n");
    o.push_str("| Bulk course | Side | Lines | Covered by a specific course | Missing there | In new curated courses | Left over |\n|---|---|---|---|---|---|---|\n");
    for &b in &bulk {
        let lines = &d.courses[b].lines;
        let assigned = lines
            .iter()
            .filter(|l| plan.assigned.contains_key(l))
            .count();
        let missing: usize = plan
            .gaps
            .iter()
            .filter(|((_, bb), _)| *bb == b)
            .map(|(_, v)| v.len())
            .sum();
        let newc: usize = plan
            .new_courses
            .iter()
            .map(|nc| nc.lines.iter().filter(|&&l| d.lines[l].course == b).count())
            .sum();
        let left = plan
            .leftover
            .iter()
            .filter(|&&l| d.lines[l].course == b)
            .count();
        o.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            md_cell(&d.courses[b].title),
            d.courses[b].side,
            lines.len(),
            assigned,
            missing,
            newc,
            left
        ));
    }

    o.push_str("\n## Opening families\n\n");
    o.push_str("Specific courses whose starting moves nest inside each other form a family. \"A in B\" is the share of A's lines that B also contains (same moves, or B has a longer line beginning with them).\n\n");
    for fam in &plan.families {
        o.push_str(&format!("### {} ({})\n\n", md_cell(&fam.name), fam.side));
        o.push_str("| Course | Lines | Starting moves | Status |\n|---|---|---|---|\n");
        for &c in &fam.courses {
            let status = plan
                .duplicates
                .iter()
                .find(|dup| dup.small == c)
                .map(|dup| {
                    format!(
                        "duplicate of {} ({})",
                        md_cell(&d.courses[dup.large].title),
                        pct(dup.coverage)
                    )
                })
                .unwrap_or_default();
            o.push_str(&format!(
                "| {} (`{}`) | {} | {} | {} |\n",
                md_cell(&d.courses[c].title),
                d.courses[c].id,
                d.courses[c].lines.len(),
                move_text(&prefix_sans(d, c)),
                status
            ));
        }
        if fam.courses.len() > 1 {
            let sets: HashMap<usize, HashSet<String>> =
                fam.courses.iter().map(|&c| (c, prefix_set(d, c))).collect();
            o.push_str("\n| A | B | A in B | B in A |\n|---|---|---|---|\n");
            for (i, &a) in fam.courses.iter().enumerate() {
                for &b in &fam.courses[i + 1..] {
                    let ab = coverage(d, a, &sets[&b]);
                    let ba = coverage(d, b, &sets[&a]);
                    o.push_str(&format!(
                        "| {} (`{}`) | {} (`{}`) | {} | {} |\n",
                        md_cell(&d.courses[a].title),
                        short_id(&d.courses[a].id),
                        md_cell(&d.courses[b].title),
                        short_id(&d.courses[b].id),
                        pct(ab),
                        pct(ba)
                    ));
                }
            }
        }
        o.push('\n');
    }

    o.push_str("## Lines in a bulk course but missing from the matching specific course\n\n");
    if plan.gaps.is_empty() {
        o.push_str("None.\n\n");
    }
    let mut per_target: BTreeMap<usize, Vec<(usize, &Vec<usize>)>> = BTreeMap::new();
    for ((t, b), v) in &plan.gaps {
        per_target.entry(*t).or_default().push((*b, v));
    }
    for (t, list) in &per_target {
        let total: usize = list.iter().map(|(_, v)| v.len()).sum();
        o.push_str(&format!(
            "### {} (`{}`): {} missing lines\n\n",
            md_cell(&d.courses[*t].title),
            d.courses[*t].id,
            total
        ));
        for (b, v) in list {
            o.push_str(&format!(
                "From \"{}\": {} lines. Examples:\n\n",
                md_cell(&d.courses[*b].title),
                v.len()
            ));
            for &l in v.iter().take(5) {
                o.push_str(&format!(
                    "- {} — {}\n",
                    md_cell(&d.lines[l].title),
                    move_text(&d.lines[l].sans[..d.lines[l].sans.len().min(14)])
                ));
            }
            o.push('\n');
        }
    }

    o.push_str("## Openings covered only inside bulk courses\n\n");
    if plan.new_courses.is_empty() {
        o.push_str("None.\n\n");
    } else {
        o.push_str("Each group has at least ");
        o.push_str(&format!(
            "{MIN_GROUP_LINES} lines that no specific course of the same side covers; `curate-apply` turns each into a new course.\n\n"
        ));
        o.push_str("| New course | Side | Lines | Starting moves | Source bulk course |\n|---|---|---|---|---|\n");
        for nc in &plan.new_courses {
            let mut sources: Vec<String> = nc
                .lines
                .iter()
                .map(|&l| d.courses[d.lines[l].course].title.clone())
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            sources.sort();
            o.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                md_cell(&nc.title),
                nc.side,
                nc.lines.len(),
                move_text(&nc.prefix_sans),
                md_cell(&sources.join(", "))
            ));
        }
        o.push('\n');
    }
    if !plan.leftover.is_empty() {
        o.push_str(&format!(
            "{} bulk lines are in groups smaller than {} lines (or too short to group) and stay only in their bulk course.\n\n",
            plan.leftover.len(),
            MIN_GROUP_LINES
        ));
    }

    o.push_str("## Duplicates\n\n");
    if plan.duplicates.is_empty() {
        o.push_str("No two specific courses overlap by 95% or more.\n");
    } else {
        o.push_str("The smaller course is tagged `duplicate` (nothing is deleted).\n\n| Smaller course | Larger course | Share of smaller contained in larger |\n|---|---|---|\n");
        for dup in &plan.duplicates {
            o.push_str(&format!(
                "| {} (`{}`, {} lines) | {} (`{}`, {} lines) | {} |\n",
                md_cell(&d.courses[dup.small].title),
                d.courses[dup.small].id,
                d.courses[dup.small].lines.len(),
                md_cell(&d.courses[dup.large].title),
                d.courses[dup.large].id,
                d.courses[dup.large].lines.len(),
                pct(dup.coverage)
            ));
        }
    }
    o
}

fn short_id(id: &str) -> String {
    let id = id.strip_prefix("chessreps-").unwrap_or(id);
    id.chars()
        .rev()
        .take(7)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

#[derive(Debug, Default, Clone)]
pub struct AppliedSummary {
    pub lines: usize,
    pub chapters: usize,
    pub courses: usize,
    pub tags: usize,
}

impl AppliedSummary {
    pub fn load(db: &SqliteStore) -> Result<Self, String> {
        db.ensure_curation_schema()?;
        Ok(Self {
            lines: db.curation_log_entries("line")?.len(),
            chapters: db.curation_log_entries("chapter")?.len(),
            courses: db.curation_log_entries("course")?.len(),
            tags: db.curation_log_entries("tag")?.len(),
        })
    }

    fn describe(&self) -> String {
        if self.lines + self.courses + self.tags == 0 {
            "not applied (report shows the plan).".to_string()
        } else {
            format!(
                "applied: {} copied lines in {} chapters, {} new courses, {} duplicate tags. This report always describes the original data, excluding those additions.",
                self.lines, self.chapters, self.courses, self.tags
            )
        }
    }
}

// -------------------------------------------------------------------- apply

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    /// (course id, course title, lines added, chapters added)
    pub filled: Vec<(String, String, usize, usize)>,
    /// (course id, title, lines)
    pub new_courses: Vec<(String, String, usize)>,
    /// (small course title, large course title)
    pub duplicates_tagged: Vec<(String, String)>,
    pub lines_already_present: usize,
}

impl ApplyReport {
    pub fn lines_added(&self) -> usize {
        self.filled.iter().map(|f| f.2).sum::<usize>()
            + self.new_courses.iter().map(|c| c.2).sum::<usize>()
    }
}

fn copy_line(
    db: &mut SqliteStore,
    src_line_id: &str,
    new_line_id: &str,
    chapter_id: &str,
    title: &str,
    sort_order: i32,
) -> Result<bool, String> {
    if db.get_course_line(new_line_id)?.is_some() {
        // Already there: not created by this run, so never logged for undo.
        return Ok(false);
    }
    let src = db
        .get_course_line(src_line_id)?
        .ok_or_else(|| format!("source line vanished: {src_line_id}"))?;
    let moves = db.get_course_line_moves(src_line_id)?;
    db.insert_course_line(&CourseLineRecord {
        id: new_line_id.to_string(),
        chapter_id: chapter_id.to_string(),
        title: title.to_string(),
        description: src.description,
        root_node_id: src.root_node_id,
        sort_order,
        pgn: src.pgn,
    })?;
    db.set_course_line_moves(new_line_id, &moves)?;
    db.curation_log_add("line", new_line_id, "")?;
    Ok(true)
}

fn ensure_chapter(
    db: &mut SqliteStore,
    id: &str,
    course_id: &str,
    title: &str,
    description: &str,
) -> Result<bool, String> {
    if db.get_course_chapter(id)?.is_some() {
        return Ok(false);
    }
    let sort_order = db
        .get_course_chapters(course_id)?
        .iter()
        .map(|c| c.sort_order)
        .max()
        .map(|m| m + 1)
        .unwrap_or(0);
    db.insert_course_chapter(&CourseChapterRecord {
        id: id.to_string(),
        course_id: course_id.to_string(),
        title: title.to_string(),
        description: description.to_string(),
        sort_order,
    })?;
    db.curation_log_add("chapter", id, "")?;
    Ok(true)
}

/// Apply the plan. Safe to run repeatedly: existing curated rows are skipped.
pub fn apply_plan(db: &mut SqliteStore, plan: &Plan) -> Result<ApplyReport, String> {
    db.ensure_curation_schema()?;
    db.run_in_savepoint(|db| {
        let d = &plan.data;
        let mut report = ApplyReport::default();

        // (c) duplicates: tag only
        for dup in &plan.duplicates {
            let c = &d.courses[dup.small];
            if has_tag(&c.tags, "duplicate") {
                continue;
            }
            let new_tags = if c.tags.trim().is_empty() {
                "duplicate".to_string()
            } else {
                format!("{},duplicate", c.tags.trim())
            };
            db.conn
                .execute(
                    "UPDATE courses SET tags = ?1 WHERE id = ?2",
                    rusqlite::params![new_tags, c.id],
                )
                .map_err(|e| e.to_string())?;
            db.curation_log_add("tag", &c.id, "duplicate")?;
            report
                .duplicates_tagged
                .push((c.title.clone(), d.courses[dup.large].title.clone()));
        }

        // (a) fill gaps
        let mut filled: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
        for ((target, bulk), lines) in &plan.gaps {
            let tc = &d.courses[*target];
            let bc = &d.courses[*bulk];
            let chapter_id = format!("cur-ch:{}:{}", tc.id, bc.id);
            let chapter_title = format!("From {}", bc.title);
            let chapter_desc = format!(
                "Lines from the bulk course \"{}\" that pass through this course's starting moves and were not in it. Copied by curation; the original course is unchanged.",
                bc.title
            );
            let mut added = 0usize;
            let new_chapter = ensure_chapter(db, &chapter_id, &tc.id, &chapter_title, &chapter_desc)?;
            for &l in lines {
                let line = &d.lines[l];
                let new_id = format!("cur:{chapter_id}:{}", line.id);
                if copy_line(db, &line.id, &new_id, &chapter_id, &line.title, line.sort_order)? {
                    added += 1;
                } else {
                    report.lines_already_present += 1;
                }
            }
            let e = filled.entry(*target).or_default();
            e.0 += added;
            e.1 += new_chapter as usize;
        }
        for (t, (lines, chapters)) in filled {
            if lines > 0 || chapters > 0 {
                report
                    .filled
                    .push((d.courses[t].id.clone(), d.courses[t].title.clone(), lines, chapters));
            }
        }

        // (b) new courses from bulk-only groups
        for nc in &plan.new_courses {
            let fresh = db.get_course(&nc.id)?.is_none();
            let thumbnail = thumbnail_for(d, nc);
            // Only a course created here is logged (and so removable by undo);
            // an existing course is never overwritten.
            if fresh {
                db.insert_course(&CourseRecord {
                    id: nc.id.clone(),
                    title: nc.title.clone(),
                    description: nc.description.clone(),
                    side: nc.side.clone(),
                    source: "curated".to_string(),
                    tags: "curated".to_string(),
                    thumbnail_fen: thumbnail,
                })?;
                db.curation_log_add("course", &nc.id, "")?;
            }
            let mut by_bulk: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for &l in &nc.lines {
                by_bulk.entry(d.lines[l].course).or_default().push(l);
            }
            let mut added = 0usize;
            for (b, lines) in by_bulk {
                let bc = &d.courses[b];
                let chapter_id = format!("{}-ch:{}", nc.id, bc.id);
                ensure_chapter(
                    db,
                    &chapter_id,
                    &nc.id,
                    &format!("From {}", bc.title),
                    &format!("Lines taken from the bulk course \"{}\".", bc.title),
                )?;
                for l in lines {
                    let line = &d.lines[l];
                    let new_id = format!("cur:{chapter_id}:{}", line.id);
                    if copy_line(db, &line.id, &new_id, &chapter_id, &line.title, line.sort_order)? {
                        added += 1;
                    } else {
                        report.lines_already_present += 1;
                    }
                }
            }
            if fresh || added > 0 {
                report.new_courses.push((nc.id.clone(), nc.title.clone(), added));
            }
        }
        Ok(report)
    })
}

fn thumbnail_for(d: &Data, nc: &NewCourse) -> String {
    let first = &d.lines[nc.lines[0]];
    let sans: Vec<String> = first
        .sans
        .iter()
        .take(nc.prefix_ucis.len())
        .cloned()
        .collect();
    // position after the shared starting moves; fall back to the start position
    pgn_processor::game_to_fen_and_uci(&first.sans)
        .ok()
        .and_then(|v| v.get(sans.len()).map(|(fen, _)| fen.clone()))
        .unwrap_or_else(|| START_FEN.to_string())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UndoReport {
    pub lines: usize,
    pub chapters: usize,
    pub courses: usize,
    pub tags_restored: usize,
}

/// Remove exactly what `apply_plan` recorded.
pub fn undo_curation(db: &mut SqliteStore) -> Result<UndoReport, String> {
    db.ensure_curation_schema()?;
    db.run_in_savepoint(|db| {
        let mut r = UndoReport::default();
        for e in db.curation_log_entries("line")? {
            if db.delete_course_line(&e.ref_id)? {
                r.lines += 1;
            }
            db.curation_log_remove("line", &e.ref_id)?;
        }
        for e in db.curation_log_entries("chapter")? {
            if db.delete_course_chapter(&e.ref_id)? {
                r.chapters += 1;
            }
            db.curation_log_remove("chapter", &e.ref_id)?;
        }
        for e in db.curation_log_entries("course")? {
            if db.delete_course(&e.ref_id)? {
                r.courses += 1;
            }
            db.curation_log_remove("course", &e.ref_id)?;
        }
        for e in db.curation_log_entries("tag")? {
            // Remove only the tag curation added; later tag edits stay.
            if let Some(c) = db.get_course(&e.ref_id)? {
                let kept: Vec<&str> = c
                    .tags
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("duplicate"))
                    .collect();
                let new_tags = kept.join(",");
                if new_tags != c.tags {
                    db.conn
                        .execute(
                            "UPDATE courses SET tags = ?1 WHERE id = ?2",
                            rusqlite::params![new_tags, e.ref_id],
                        )
                        .map_err(|e| e.to_string())?;
                    r.tags_restored += 1;
                }
            }
            db.curation_log_remove("tag", &e.ref_id)?;
        }
        Ok(r)
    })
}

/// Convenience: load, plan.
pub fn plan_from_db(db: &SqliteStore) -> Result<Plan, String> {
    Ok(build_plan(load_data(db)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::import_pgn_as_course_lines;

    fn course(db: &mut SqliteStore, id: &str, title: &str, side: &str, pgn: &str) {
        db.insert_course(&CourseRecord {
            id: id.to_string(),
            title: title.to_string(),
            description: String::new(),
            side: side.to_string(),
            source: "chessreps".to_string(),
            tags: "chessreps".to_string(),
            thumbnail_fen: START_FEN.to_string(),
        })
        .unwrap();
        let ch = format!("{id}-ch");
        db.insert_course_chapter(&CourseChapterRecord {
            id: ch.clone(),
            course_id: id.to_string(),
            title: "Course Lines".to_string(),
            description: String::new(),
            sort_order: 0,
        })
        .unwrap();
        import_pgn_as_course_lines(db, pgn, side, "chessreps", &ch).unwrap();
    }

    fn game(name: &str, moves: &str) -> String {
        format!("[Event \"{name}\"]\n\n{moves} *\n\n")
    }

    fn store() -> SqliteStore {
        let db = SqliteStore::new_in_memory().unwrap();
        for stmt in db_manager::schema_bootstrap_statements() {
            db.conn.execute_batch(stmt).unwrap();
        }
        db.ensure_curation_schema().unwrap();
        db
    }

    fn fixture() -> SqliteStore {
        let mut db = store();
        // specific: Vienna (White) with 2 lines
        course(
            &mut db,
            "vienna",
            "Vienna Game",
            "White",
            &(game("V1", "1. e4 e5 2. Nc3 Nf6 3. f4 d5")
                + &game("V2", "1. e4 e5 2. Nc3 Nc6 3. Bc4 Nf6")),
        );
        // bulk: has V1 exactly, one new Vienna line, and 5 Scotch lines (bulk-only)
        let scotch: String = [
            "4. Nxd4 Nf6",
            "4. Nxd4 Bc5",
            "4. Nxd4 Qh4",
            "4. Bc4 Nf6",
            "4. Bc4 Bc5",
        ]
        .iter()
        .enumerate()
        .map(|(i, tail)| {
            game(
                &format!("S{i}"),
                &format!("1. e4 e5 2. Nf3 Nc6 3. d4 exd4 {tail}"),
            )
        })
        .collect();
        course(
            &mut db,
            "bulk",
            "Full White Repertoire with The Vienna and Common Responses",
            "White",
            &(game("B1", "1. e4 e5 2. Nc3 Nf6 3. f4 d5")
                + &game("B2", "1. e4 e5 2. Nc3 Nf6 3. f4 exf4")
                + &scotch),
        );
        db
    }

    #[test]
    fn plan_finds_gap_and_bulk_only_group() {
        let db = fixture();
        let plan = plan_from_db(&db).unwrap();
        assert_eq!(plan.data.courses.iter().filter(|c| c.bulk).count(), 1);
        let gap_lines: usize = plan.gaps.values().map(Vec::len).sum();
        assert_eq!(gap_lines, 1, "only B2 is missing from Vienna");
        assert_eq!(plan.new_courses.len(), 1);
        assert_eq!(plan.new_courses[0].lines.len(), 5);
        assert!(plan.duplicates.is_empty());
        let report = render_report(&plan, &AppliedSummary::default());
        assert!(report.contains("Vienna Game"));
    }

    #[test]
    fn apply_is_idempotent_and_undo_restores_everything() {
        let mut db = fixture();
        let count = |db: &SqliteStore, sql: &str| -> i64 {
            db.conn.query_row(sql, [], |r| r.get(0)).unwrap()
        };
        let lines_before = count(&db, "SELECT COUNT(*) FROM course_lines");
        let courses_before = count(&db, "SELECT COUNT(*) FROM courses");
        let plan = plan_from_db(&db).unwrap();
        let first = apply_plan(&mut db, &plan).unwrap();
        assert_eq!(first.lines_added(), 6);
        assert_eq!(first.new_courses.len(), 1);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM courses"),
            courses_before + 1
        );
        let lines_after = count(&db, "SELECT COUNT(*) FROM course_lines");
        assert_eq!(lines_after, lines_before + 6);

        // second run: plan from original data again, nothing new
        let plan2 = plan_from_db(&db).unwrap();
        let second = apply_plan(&mut db, &plan2).unwrap();
        assert_eq!(second.lines_added(), 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM course_lines"), lines_after);

        let new_course_source: String = db
            .conn
            .query_row(
                "SELECT source FROM courses WHERE tags = 'curated'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(new_course_source, "curated");

        let undo = undo_curation(&mut db).unwrap();
        assert_eq!(undo.lines, 6);
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM course_lines"),
            lines_before
        );
        assert_eq!(count(&db, "SELECT COUNT(*) FROM courses"), courses_before);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM curation_log"), 0);
    }

    #[test]
    fn near_identical_courses_are_tagged_duplicate_and_reversible() {
        let mut db = store();
        let pgn = game("A", "1. e4 e5 2. Nc3 Nf6 3. f4 d5")
            + &game("B", "1. e4 e5 2. Nc3 Nc6 3. Bc4 Nf6");
        course(
            &mut db,
            "big",
            "Vienna Game",
            "White",
            &(pgn.clone() + &game("C", "1. e4 e5 2. Nc3 Bc5")),
        );
        course(&mut db, "small", "Vienna Game Copy", "White", &pgn);
        let plan = plan_from_db(&db).unwrap();
        assert_eq!(plan.duplicates.len(), 1);
        apply_plan(&mut db, &plan).unwrap();
        let tags: String = db
            .conn
            .query_row("SELECT tags FROM courses WHERE id='small'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(tags, "chessreps,duplicate");
        undo_curation(&mut db).unwrap();
        let tags: String = db
            .conn
            .query_row("SELECT tags FROM courses WHERE id='small'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(tags, "chessreps");
    }

    #[test]
    fn undo_never_deletes_rows_it_did_not_create() {
        let mut db = fixture();
        let plan = plan_from_db(&db).unwrap();
        apply_plan(&mut db, &plan).unwrap();
        let lines: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM course_lines", [], |r| r.get(0))
            .unwrap();
        // the rows now exist but were not created by the next run
        db.conn.execute("DELETE FROM curation_log", []).unwrap();
        let plan3 = plan_from_db(&db).unwrap();
        let again = apply_plan(&mut db, &plan3).unwrap();
        assert_eq!(again.lines_added(), 0);
        assert!(db.curation_log_entries("line").unwrap().is_empty());
        assert!(db.curation_log_entries("course").unwrap().is_empty());
        let undo = undo_curation(&mut db).unwrap();
        assert_eq!(undo.lines, 0);
        let after: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM course_lines", [], |r| r.get(0))
            .unwrap();
        assert_eq!(after, lines);
    }

    #[test]
    fn undo_keeps_tags_edited_after_apply() {
        let mut db = store();
        let pgn = game("A", "1. e4 e5 2. Nc3 Nf6 3. f4 d5")
            + &game("B", "1. e4 e5 2. Nc3 Nc6 3. Bc4 Nf6");
        course(
            &mut db,
            "big",
            "Vienna Game",
            "White",
            &(pgn.clone() + &game("C", "1. e4 e5 2. Nc3 Bc5")),
        );
        course(&mut db, "small", "Vienna Game Copy", "White", &pgn);
        let plan4 = plan_from_db(&db).unwrap();
        apply_plan(&mut db, &plan4).unwrap();
        db.conn
            .execute(
                "UPDATE courses SET tags = tags || ',favourite' WHERE id='small'",
                [],
            )
            .unwrap();
        undo_curation(&mut db).unwrap();
        let tags: String = db
            .conn
            .query_row("SELECT tags FROM courses WHERE id='small'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(tags, "chessreps,favourite");
    }
}
