//! Opening Insights: pure logic (no I/O). Repertoire gap finding against
//! explorer statistics, path-frequency ranking, rating buckets, and mapping the
//! user's games onto the deepest matching repertoire line.
//!
//! Network/DB glue lives in `insights_net`; everything here is unit-tested.

use crate::tree;
use serde::{Deserialize, Serialize};
use shakmaty::san::San;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, Position};
use std::collections::{BinaryHeap, HashMap, HashSet};

pub const DEFAULT_MIN_MOVE_PCT: f64 = 5.0;
pub const DEFAULT_MAX_REQUESTS: u32 = 200;
/// Positions reached in fewer than this fraction of games are not queried.
pub const DEFAULT_MIN_REACH: f64 = 0.005;
pub const MAX_WALK_PLY: usize = 40;

/// Rating groups accepted by the Lichess explorer `ratings` parameter.
pub const RATING_GROUPS: [u32; 9] = [0, 1000, 1200, 1400, 1600, 1800, 2000, 2200, 2500];

// ---------------------------------------------------------------- ratings

/// Explorer rating groups around `rating`: the group containing it plus the
/// neighbouring group on the nearer side.
pub fn rating_buckets(rating: i32) -> Vec<u32> {
    let r = rating.max(0) as u32;
    let idx = RATING_GROUPS
        .iter()
        .rposition(|&g| g <= r)
        .unwrap_or_default();
    let mut out = vec![RATING_GROUPS[idx]];
    if idx + 1 < RATING_GROUPS.len() {
        let lo = RATING_GROUPS[idx];
        let hi = RATING_GROUPS[idx + 1];
        if r - lo >= (hi - lo) / 2 {
            out.push(hi);
        } else if idx > 0 {
            out.insert(0, RATING_GROUPS[idx - 1]);
        }
    } else if idx > 0 {
        out.insert(0, RATING_GROUPS[idx - 1]);
    }
    out
}

/// "1600-1999" style label for a set of explorer rating groups.
pub fn bucket_label(buckets: &[u32]) -> String {
    let (Some(&lo), Some(&hi)) = (buckets.iter().min(), buckets.iter().max()) else {
        return "all".to_string();
    };
    match RATING_GROUPS.iter().position(|&g| g == hi) {
        Some(i) if i + 1 < RATING_GROUPS.len() => {
            format!("{lo}-{}", RATING_GROUPS[i + 1] - 1)
        }
        _ => format!("{lo}+"),
    }
}

/// Mean rating over blitz/rapid/classical, preferring established (non
/// provisional) ratings. `perfs` = (name, rating, provisional).
pub fn blended_rating(perfs: &[(String, i32, bool)]) -> Option<i32> {
    let pick = |allow_prov: bool| -> Option<i32> {
        let v: Vec<i32> = perfs
            .iter()
            .filter(|(n, _, p)| {
                matches!(n.as_str(), "blitz" | "rapid" | "classical") && (allow_prov || !*p)
            })
            .map(|(_, r, _)| *r)
            .collect();
        (!v.is_empty()).then(|| (v.iter().sum::<i32>() as f64 / v.len() as f64).round() as i32)
    };
    pick(false).or_else(|| pick(true))
}

// --------------------------------------------------------- explorer stats

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatMove {
    pub uci: String,
    pub san: String,
    pub games: i64,
    pub avg_rating: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ExplorerStats {
    /// All games at the position (not only those of the listed moves).
    pub total: i64,
    pub moves: Vec<StatMove>,
}

impl ExplorerStats {
    pub fn from_response(r: &lichess_client::explorer::ExplorerResponse) -> Self {
        Self {
            total: r.white + r.draws + r.black,
            moves: r
                .moves
                .iter()
                .map(|m| StatMove {
                    uci: m.uci.clone(),
                    san: m.san.clone(),
                    games: m.white + m.draws + m.black,
                    avg_rating: m.average_rating,
                })
                .collect(),
        }
    }
}

/// Canonical UCI (castling as king-two-squares) and SAN of `uci` in `pos`.
pub fn canon_move(pos: &Chess, uci: &str) -> Option<(String, String)> {
    let m = uci.parse::<Uci>().ok()?.to_move(pos).ok()?;
    Some((
        Uci::from_move(&m, CastlingMode::Standard).to_string(),
        San::from_move(pos, &m).to_string(),
    ))
}

fn play_canon(pos: &Chess, uci: &str) -> Option<Chess> {
    let m = uci.parse::<Uci>().ok()?.to_move(pos).ok()?;
    pos.clone().play(&m).ok()
}

// ------------------------------------------------------------- gap finder

#[derive(Debug, Clone, PartialEq)]
pub struct Gap {
    /// Position before the unanswered opponent move (normalized FEN).
    pub fen: String,
    pub path_uci: Vec<String>,
    pub path_san: Vec<String>,
    pub uci: String,
    pub san: String,
    /// Percent of games at this position in which the move is played.
    pub move_pct: f64,
    pub move_games: i64,
    pub position_games: i64,
    /// Probability (0..1) of reaching `fen` by the opponent's choices alone.
    pub path_prob: f64,
    /// `path_prob * move_pct`, i.e. percent of all games reaching the gap move.
    pub likelihood_pct: f64,
    pub avg_rating: Option<i32>,
}

impl Gap {
    /// Label of the gap move, e.g. `5...a6` or `6.Nf3`.
    pub fn move_label(&self) -> String {
        move_label(self.path_uci.len(), &self.san)
    }

    pub fn path_text(&self) -> String {
        path_text(&self.path_san)
    }

    /// "After 1.e4 c5 2.Nf3 d6 ... 18% of 1600-1999 players play 5...a6 (reached in 3.1% of games)"
    pub fn describe(&self, range: &str) -> String {
        format!(
            "After {} ... {:.0}% of {} players play {} (reached in {:.1}% of games)",
            self.path_text(),
            self.move_pct,
            range,
            self.move_label(),
            self.likelihood_pct
        )
    }
}

/// `5...a6` for a black move at 0-based `ply`, `6.Nf3` for white.
pub fn move_label(ply: usize, san: &str) -> String {
    let n = ply / 2 + 1;
    if ply.is_multiple_of(2) {
        format!("{n}.{san}")
    } else {
        format!("{n}...{san}")
    }
}

/// `1.e4 c5 2.Nf3` (the path always starts at move 1 for White).
pub fn path_text(sans: &[String]) -> String {
    if sans.is_empty() {
        return "the starting position".to_string();
    }
    let mut out = String::new();
    for (i, san) in sans.iter().enumerate() {
        if !out.is_empty() {
            out.push(' ');
        }
        if i % 2 == 0 {
            out.push_str(&format!("{}.{san}", i / 2 + 1));
        } else {
            out.push_str(san);
        }
    }
    out
}

pub trait GapSource {
    /// Canonical UCIs of the repertoire moves from `fen` (for the chosen side/course).
    fn repertoire_uci(&mut self, fen: &str) -> Result<Vec<String>, String>;
    /// Explorer statistics for `fen`; `Ok(None)` when the request budget is spent
    /// or the run was cancelled.
    fn explorer(&mut self, fen: &str) -> Result<Option<ExplorerStats>, String>;
    /// Network requests made so far (cache hits excluded).
    fn requests_used(&self) -> u32 {
        0
    }
}

#[derive(Debug, Clone)]
pub struct GapParams {
    pub side: Color,
    pub min_move_pct: f64,
    pub min_reach: f64,
    pub max_ply: usize,
}

impl GapParams {
    pub fn new(side: Color) -> Self {
        Self {
            side,
            min_move_pct: DEFAULT_MIN_MOVE_PCT,
            min_reach: DEFAULT_MIN_REACH,
            max_ply: MAX_WALK_PLY,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GapProgress {
    pub positions_queried: u32,
    pub gaps_found: u32,
    pub requests: u32,
}

#[derive(Debug, Clone, Default)]
pub struct GapReport {
    pub gaps: Vec<Gap>,
    pub positions_queried: u32,
    pub requests: u32,
    /// Stopped early (budget spent, cancelled, or an error).
    pub truncated: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

struct Node {
    pos: Chess,
    prob: f64,
    path_uci: Vec<String>,
    path_san: Vec<String>,
}

/// Best-first walk of the repertoire from the start position. Opponent
/// positions are looked up in the explorer; frequent opponent moves with no
/// repertoire answer become gaps. Positions are expanded in order of how likely
/// they are to occur, so a limited request budget is spent where it matters.
pub fn find_gaps<S: GapSource>(
    src: &mut S,
    params: &GapParams,
    progress: &mut dyn FnMut(&GapProgress) -> bool,
) -> GapReport {
    let mut report = GapReport::default();
    let mut nodes: Vec<Node> = vec![Node {
        pos: Chess::default(),
        prob: 1.0,
        path_uci: Vec::new(),
        path_san: Vec::new(),
    }];
    // (probability bits, shallower first, index): positive f64 bits order like the value.
    let mut heap: BinaryHeap<(u64, std::cmp::Reverse<usize>, usize)> = BinaryHeap::new();
    heap.push((1.0f64.to_bits(), std::cmp::Reverse(0), 0));
    let mut visited: HashSet<String> = HashSet::new();

    while let Some((_, _, idx)) = heap.pop() {
        let key = tree::position_key(&nodes[idx].pos);
        if !visited.insert(key.clone()) || nodes[idx].path_uci.len() >= params.max_ply {
            continue;
        }
        let edges = match src.repertoire_uci(&key) {
            Ok(e) => e,
            Err(e) => {
                report.error = Some(e);
                report.truncated = true;
                break;
            }
        };
        let (pos, prob, path_uci, path_san) = {
            let n = &nodes[idx];
            (
                n.pos.clone(),
                n.prob,
                n.path_uci.clone(),
                n.path_san.clone(),
            )
        };
        let mut push_child = |nodes: &mut Vec<Node>, uci: &str, san: &str, p: f64| {
            if let Some(child) = play_canon(&pos, uci) {
                let mut pu = path_uci.clone();
                pu.push(uci.to_string());
                let mut ps = path_san.clone();
                ps.push(san.to_string());
                let depth = pu.len();
                nodes.push(Node {
                    pos: child,
                    prob: p,
                    path_uci: pu,
                    path_san: ps,
                });
                heap.push((p.to_bits(), std::cmp::Reverse(depth), nodes.len() - 1));
            }
        };

        if pos.turn() == params.side {
            for uci in &edges {
                if let Some((canon, san)) = canon_move(&pos, uci) {
                    push_child(&mut nodes, &canon, &san, prob);
                }
            }
            continue;
        }

        let stats = match src.explorer(&key) {
            Ok(Some(s)) => s,
            Ok(None) => {
                report.truncated = true;
                report.cancelled = src.requests_used() == 0 && report.positions_queried == 0;
                break;
            }
            Err(e) => {
                report.error = Some(e);
                report.truncated = true;
                break;
            }
        };
        report.positions_queried += 1;
        let edge_set: HashSet<&str> = edges.iter().map(String::as_str).collect();

        // Merge duplicate spellings of the same move (castling aliases).
        let mut merged: Vec<(String, String, i64, Option<i32>)> = Vec::new();
        for m in &stats.moves {
            let Some((canon, san)) = canon_move(&pos, &m.uci) else {
                continue;
            };
            if let Some(e) = merged.iter_mut().find(|e| e.0 == canon) {
                e.2 += m.games;
            } else {
                merged.push((canon, san, m.games, m.avg_rating));
            }
        }
        if stats.total > 0 {
            for (uci, san, games, avg) in &merged {
                let frac = *games as f64 / stats.total as f64;
                if edge_set.contains(uci.as_str()) {
                    if prob * frac >= params.min_reach {
                        push_child(&mut nodes, uci, san, prob * frac);
                    }
                } else if frac * 100.0 >= params.min_move_pct {
                    report.gaps.push(Gap {
                        fen: key.clone(),
                        path_uci: path_uci.clone(),
                        path_san: path_san.clone(),
                        uci: uci.clone(),
                        san: san.clone(),
                        move_pct: frac * 100.0,
                        move_games: *games,
                        position_games: stats.total,
                        path_prob: prob,
                        likelihood_pct: prob * frac * 100.0,
                        avg_rating: *avg,
                    });
                }
            }
        }
        let p = GapProgress {
            positions_queried: report.positions_queried,
            gaps_found: report.gaps.len() as u32,
            requests: src.requests_used(),
        };
        if !progress(&p) {
            report.truncated = true;
            report.cancelled = true;
            break;
        }
    }
    report.requests = src.requests_used();
    rank_gaps(&mut report.gaps);
    report
}

/// Most likely first (ties: shallower, then move text).
pub fn rank_gaps(gaps: &mut [Gap]) {
    gaps.sort_by(|a, b| {
        b.likelihood_pct
            .total_cmp(&a.likelihood_pct)
            .then_with(|| a.path_uci.len().cmp(&b.path_uci.len()))
            .then_with(|| a.uci.cmp(&b.uci))
    });
}

/// For every position, how many games passed through it (once per game).
pub fn position_game_counts(games: &[Vec<String>]) -> HashMap<String, u32> {
    let mut out: HashMap<String, u32> = HashMap::new();
    for g in games {
        let uniq: HashSet<String> = g.iter().map(|f| db_manager::normalize_fen(f)).collect();
        for f in uniq {
            *out.entry(f).or_default() += 1;
        }
    }
    out
}

// ---------------------------------------------------- results by line

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchEdge {
    pub uci: String,
    pub move_id: i64,
}

pub trait RepGraph {
    fn edges(&self, fen: &str, side: &str) -> Vec<MatchEdge>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deviator {
    /// The user played a move that is not in the repertoire.
    You,
    /// The opponent played a move that is not in the repertoire.
    Opponent,
    /// The repertoire has no moves at this position (lines end here).
    BookEnd,
    /// The game ended while still inside the repertoire.
    GameEnded,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GameMatch {
    pub matched_plies: usize,
    pub matched_edge_ids: Vec<i64>,
    pub deviator: Deviator,
    /// SAN of the first move outside the repertoire, e.g. `7...Nc6`.
    pub deviation_label: Option<String>,
}

/// Follow `ucis` through the repertoire graph of `side` while every move is a
/// repertoire edge.
pub fn match_game(graph: &dyn RepGraph, side: &str, ucis: &[String]) -> GameMatch {
    let side_color = if side.eq_ignore_ascii_case("white") {
        Color::White
    } else {
        Color::Black
    };
    let mut pos = Chess::default();
    let mut ids = Vec::new();
    for (i, u) in ucis.iter().enumerate() {
        let Some((canon, san)) = canon_move(&pos, u) else {
            break;
        };
        let edges = graph.edges(&tree::position_key(&pos), side);
        let result = |deviator| GameMatch {
            matched_plies: i,
            matched_edge_ids: ids.clone(),
            deviator,
            deviation_label: Some(move_label(i, &san)),
        };
        if edges.is_empty() {
            return result(Deviator::BookEnd);
        }
        match edges.iter().find(|e| e.uci == canon) {
            Some(e) => ids.push(e.move_id),
            None => {
                return result(if pos.turn() == side_color {
                    Deviator::You
                } else {
                    Deviator::Opponent
                });
            }
        }
        let Some(next) = play_canon(&pos, &canon) else {
            break;
        };
        pos = next;
    }
    GameMatch {
        matched_plies: ids.len(),
        matched_edge_ids: ids,
        deviator: Deviator::GameEnded,
        deviation_label: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LineRef {
    pub key: String,
    pub course_title: String,
    pub line_title: String,
}

/// The course line that best explains the matched path: among lines holding the
/// deepest matched edge that is in any line, the one covering most matched edges.
pub fn pick_line(
    matched_edge_ids: &[i64],
    edge_lines: &HashMap<i64, Vec<LineRef>>,
) -> Option<LineRef> {
    let deepest = matched_edge_ids
        .iter()
        .rev()
        .find(|id| edge_lines.get(id).is_some_and(|l| !l.is_empty()))?;
    let mut candidates: Vec<&LineRef> = edge_lines[deepest].iter().collect();
    candidates.sort();
    let cover = |l: &LineRef| {
        matched_edge_ids
            .iter()
            .filter(|id| {
                edge_lines
                    .get(id)
                    .is_some_and(|ls| ls.iter().any(|x| x.key == l.key))
            })
            .count()
    };
    candidates
        .into_iter()
        .max_by(|a, b| cover(a).cmp(&cover(b)).then_with(|| b.cmp(a)))
        .cloned()
}

/// Score for the user: 1 win, 0.5 draw, 0 loss. `None` for unfinished games.
pub fn user_score(result: &str, side: &str) -> Option<f64> {
    let white = side.eq_ignore_ascii_case("white");
    match result.trim() {
        "1-0" => Some(if white { 1.0 } else { 0.0 }),
        "0-1" => Some(if white { 0.0 } else { 1.0 }),
        "1/2-1/2" | "½-½" => Some(0.5),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct GameRow {
    pub game_id: String,
    pub opponent: String,
    pub side: String,
    pub result: String,
    pub score: Option<f64>,
    pub accuracy: Option<f32>,
    pub matched_plies: usize,
    pub deviator: Deviator,
    pub deviation_label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LineGroup {
    /// `None`: games that never entered a named course line.
    pub line: Option<LineRef>,
    pub side: String,
    pub games: Vec<GameRow>,
}

impl LineGroup {
    pub fn score_pct(&self) -> Option<f64> {
        let s: Vec<f64> = self.games.iter().filter_map(|g| g.score).collect();
        (!s.is_empty()).then(|| s.iter().sum::<f64>() * 100.0 / s.len() as f64)
    }

    pub fn avg_accuracy(&self) -> Option<f32> {
        let a: Vec<f32> = self.games.iter().filter_map(|g| g.accuracy).collect();
        (!a.is_empty()).then(|| a.iter().sum::<f32>() / a.len() as f32)
    }
}

/// Group matched games by line; biggest groups first, "outside" last.
pub fn group_by_line(rows: Vec<(GameRow, Option<LineRef>)>) -> Vec<LineGroup> {
    let mut groups: Vec<LineGroup> = Vec::new();
    for (row, line) in rows {
        let found = groups
            .iter_mut()
            .find(|g| g.line == line && g.side == row.side);
        match found {
            Some(g) => g.games.push(row),
            None => groups.push(LineGroup {
                line,
                side: row.side.clone(),
                games: vec![row],
            }),
        }
    }
    groups.sort_by(|a, b| {
        a.line
            .is_none()
            .cmp(&b.line.is_none())
            .then_with(|| b.games.len().cmp(&a.games.len()))
            .then_with(|| a.line.cmp(&b.line))
    });
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_buckets_pick_nearer_neighbour() {
        assert_eq!(rating_buckets(1650), vec![1400, 1600]);
        assert_eq!(rating_buckets(1750), vec![1600, 1800]);
        assert_eq!(rating_buckets(2600), vec![2200, 2500]);
        assert_eq!(rating_buckets(800), vec![0, 1000]);
        assert_eq!(bucket_label(&[1600, 1800]), "1600-1999");
        assert_eq!(bucket_label(&[2200, 2500]), "2200+");
    }

    #[test]
    fn blended_rating_prefers_established() {
        let perfs = vec![
            ("blitz".to_string(), 1500, true),
            ("rapid".to_string(), 1462, false),
            ("puzzle".to_string(), 2500, false),
        ];
        assert_eq!(blended_rating(&perfs), Some(1462));
        let prov = vec![("blitz".to_string(), 1500, true)];
        assert_eq!(blended_rating(&prov), Some(1500));
        assert_eq!(blended_rating(&[]), None);
    }

    #[test]
    fn labels_and_path_text() {
        assert_eq!(move_label(8, "a6"), "5.a6");
        assert_eq!(move_label(9, "a6"), "5...a6");
        let sans: Vec<String> = ["e4", "c5", "Nf3", "d6"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(path_text(&sans), "1.e4 c5 2.Nf3 d6");
        assert_eq!(path_text(&[]), "the starting position");
    }

    /// Scripted explorer keyed by normalized FEN.
    struct Mock {
        rep: HashMap<String, Vec<String>>,
        stats: HashMap<String, ExplorerStats>,
        budget: u32,
        used: u32,
        queried: Vec<String>,
    }

    impl GapSource for Mock {
        fn repertoire_uci(&mut self, fen: &str) -> Result<Vec<String>, String> {
            Ok(self.rep.get(fen).cloned().unwrap_or_default())
        }
        fn explorer(&mut self, fen: &str) -> Result<Option<ExplorerStats>, String> {
            if self.used >= self.budget {
                return Ok(None);
            }
            self.used += 1;
            self.queried.push(fen.to_string());
            Ok(Some(self.stats.get(fen).cloned().unwrap_or_default()))
        }
        fn requests_used(&self) -> u32 {
            self.used
        }
    }

    fn st(total: i64, mv: &[(&str, i64)]) -> ExplorerStats {
        ExplorerStats {
            total,
            moves: mv
                .iter()
                .map(|(u, g)| StatMove {
                    uci: u.to_string(),
                    san: u.to_string(),
                    games: *g,
                    avg_rating: None,
                })
                .collect(),
        }
    }

    fn key_after(ucis: &[&str]) -> String {
        let mut pos = Chess::default();
        for u in ucis {
            pos = play_canon(&pos, u).expect("legal");
        }
        tree::position_key(&pos)
    }

    fn mock(rep: &[(&[&str], &[&str])], stats: &[(&[&str], ExplorerStats)], budget: u32) -> Mock {
        Mock {
            rep: rep
                .iter()
                .map(|(p, e)| (key_after(p), e.iter().map(|s| s.to_string()).collect()))
                .collect(),
            stats: stats
                .iter()
                .map(|(p, s)| (key_after(p), s.clone()))
                .collect(),
            budget,
            used: 0,
            queried: vec![],
        }
    }

    /// White repertoire: 1.e4, vs 1...c5 2.Nf3 (answered). Black replies after 1.e4:
    /// c5 60%, e5 30%, e6 10%; after 2.Nf3: d6 50%, Nc6 33%, e6 11.7%, a6 5%.
    fn white_mock(budget: u32) -> Mock {
        mock(
            &[
                (&[], &["e2e4"]),
                (&["e2e4"], &["c7c5"]),
                (&["e2e4", "c7c5"], &["g1f3"]),
            ],
            &[
                (
                    &["e2e4"],
                    st(1000, &[("c7c5", 600), ("e7e5", 300), ("e7e6", 100)]),
                ),
                (
                    &["e2e4", "c7c5", "g1f3"],
                    st(
                        600,
                        &[("d7d6", 300), ("b8c6", 200), ("e7e6", 70), ("a7a6", 30)],
                    ),
                ),
            ],
            budget,
        )
    }

    #[test]
    fn finds_unprepared_replies_and_ranks_by_path_probability() {
        let mut m = white_mock(50);
        let r = find_gaps(&mut m, &GapParams::new(Color::White), &mut |_| true);
        let got: Vec<String> = r
            .gaps
            .iter()
            .map(|g| format!("{}:{}", g.path_uci.len(), g.uci))
            .collect();
        // after 2.Nf3 (reached 60%): d6 30%, Nc6 20%, e6 7%, a6 3% (5% of 60%);
        // after 1.e4: e5 30%, e6 10%.
        assert_eq!(
            got,
            ["1:e7e5", "3:d7d6", "3:b8c6", "1:e7e6", "3:e7e6", "3:a7a6"]
        );
        assert!((r.gaps[0].likelihood_pct - 30.0).abs() < 1e-6);
        assert!((r.gaps[1].path_prob - 0.6).abs() < 1e-9);
        assert!((r.gaps[1].move_pct - 50.0).abs() < 1e-9);
        assert_eq!(r.requests, 2);
        assert!(!r.truncated);
        let d = r.gaps[1].describe("1600-1999");
        assert_eq!(
            d,
            "After 1.e4 c5 2.Nf3 ... 50% of 1600-1999 players play 2...d6 (reached in 30.0% of games)"
        );
    }

    #[test]
    fn threshold_budget_and_cancel() {
        let mut m = white_mock(50);
        let mut p = GapParams::new(Color::White);
        p.min_move_pct = 8.0;
        let r = find_gaps(&mut m, &p, &mut |_| true);
        assert!(!r.gaps.iter().any(|g| g.uci == "a7a6"));

        // Budget of one request: only the most likely position (after 1.e4) is queried.
        let mut m = white_mock(1);
        let r = find_gaps(&mut m, &GapParams::new(Color::White), &mut |_| true);
        assert_eq!(r.requests, 1);
        assert!(r.truncated);
        assert_eq!(r.gaps.len(), 2);

        let mut m = white_mock(50);
        let r = find_gaps(&mut m, &GapParams::new(Color::White), &mut |_| false);
        assert!(r.cancelled);
        assert_eq!(r.positions_queried, 1);
    }

    #[test]
    fn black_side_starts_at_root_and_user_moves_keep_probability() {
        let mut m = mock(
            &[(&[], &["e2e4"]), (&["e2e4"], &["c7c5"])],
            &[
                (&[], st(1000, &[("e2e4", 500), ("d2d4", 400), ("g1f3", 40)])),
                (&["e2e4", "c7c5"], st(500, &[("g1f3", 300), ("b1c3", 200)])),
            ],
            10,
        );
        let r = find_gaps(&mut m, &GapParams::new(Color::Black), &mut |_| true);
        let ucis: Vec<&str> = r.gaps.iter().map(|g| g.uci.as_str()).collect();
        // d4 40%; after 1.e4 c5 (50%): Nf3 30%, Nc3 20%; 1.Nf3 is 4% < 5%.
        assert_eq!(ucis, ["d2d4", "g1f3", "b1c3"]);
        assert!((r.gaps[1].likelihood_pct - 30.0).abs() < 1e-6);
        assert!((r.gaps[1].path_prob - 0.5).abs() < 1e-9);
    }

    #[test]
    fn transposition_is_expanded_once() {
        let mut m = mock(
            &[
                (&[], &["g1f3", "b1c3"]),
                (&["g1f3"], &["g8f6"]),
                (&["b1c3"], &["g8f6"]),
                (&["g1f3", "g8f6"], &["b1c3"]),
                (&["b1c3", "g8f6"], &["g1f3"]),
            ],
            &[
                (&["g1f3"], st(100, &[("g8f6", 90)])),
                (&["b1c3"], st(100, &[("g8f6", 90)])),
                (&["g1f3", "g8f6", "b1c3"], st(100, &[("d7d5", 90)])),
                (&["b1c3", "g8f6", "g1f3"], st(100, &[("d7d5", 90)])),
            ],
            10,
        );
        let target = key_after(&["g1f3", "g8f6", "b1c3"]);
        let r = find_gaps(&mut m, &GapParams::new(Color::White), &mut |_| true);
        assert_eq!(m.queried.iter().filter(|f| **f == target).count(), 1);
        assert_eq!(r.gaps.len(), 1);
    }

    #[test]
    fn castling_alias_is_canonicalised() {
        let line = [
            "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6", "e1g1", "f8c5", "d2d3",
        ];
        let pos = line
            .iter()
            .fold(Chess::default(), |p, u| play_canon(&p, u).expect("legal"));
        let (canon, san) = canon_move(&pos, "e8h8").expect("castle");
        assert_eq!(canon, "e8g8");
        assert_eq!(san, "O-O");
    }

    #[test]
    fn game_counts_dedupe_per_game() {
        let f = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_string();
        let counts = position_game_counts(&[vec![f.clone(), f.clone()], vec![f.clone()]]);
        assert_eq!(counts[&db_manager::normalize_fen(&f)], 2);
    }

    // -------- line matching

    struct MapGraph(HashMap<(String, String), Vec<MatchEdge>>);
    impl RepGraph for MapGraph {
        fn edges(&self, fen: &str, side: &str) -> Vec<MatchEdge> {
            self.0
                .get(&(fen.to_string(), side.to_string()))
                .cloned()
                .unwrap_or_default()
        }
    }

    fn graph() -> MapGraph {
        let mut g = HashMap::new();
        let e = |u: &str, id| MatchEdge {
            uci: u.into(),
            move_id: id,
        };
        g.insert((key_after(&[]), "White".to_string()), vec![e("e2e4", 1)]);
        g.insert(
            (key_after(&["e2e4"]), "White".to_string()),
            vec![e("c7c5", 2), e("e7e5", 3)],
        );
        g.insert(
            (key_after(&["e2e4", "c7c5"]), "White".to_string()),
            vec![e("g1f3", 4)],
        );
        MapGraph(g)
    }

    fn v(u: &[&str]) -> Vec<String> {
        u.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn match_reports_who_left_the_repertoire() {
        let g = graph();
        let m = match_game(&g, "White", &v(&["e2e4", "e7e6", "d2d4"]));
        assert_eq!(m.deviator, Deviator::Opponent);
        assert_eq!(m.matched_plies, 1);
        assert_eq!(m.deviation_label.as_deref(), Some("1...e6"));

        let m = match_game(&g, "White", &v(&["e2e4", "c7c5", "b1c3"]));
        assert_eq!(m.deviator, Deviator::You);
        assert_eq!(m.deviation_label.as_deref(), Some("2.Nc3"));
        assert_eq!(m.matched_edge_ids, vec![1, 2]);

        let m = match_game(&g, "White", &v(&["e2e4", "c7c5", "g1f3", "d7d6"]));
        assert_eq!(m.deviator, Deviator::BookEnd);
        assert_eq!(m.matched_plies, 3);
        assert_eq!(m.matched_edge_ids, vec![1, 2, 4]);
        assert_eq!(m.deviation_label.as_deref(), Some("2...d6"));

        let m = match_game(&g, "White", &v(&["e2e4", "c7c5"]));
        assert_eq!(m.deviator, Deviator::GameEnded);

        let m = match_game(&g, "Black", &v(&["e2e4"]));
        assert_eq!(m.deviator, Deviator::BookEnd);
        assert_eq!(m.matched_plies, 0);
    }

    fn lr(k: &str) -> LineRef {
        LineRef {
            key: k.into(),
            course_title: "C".into(),
            line_title: k.into(),
        }
    }

    #[test]
    fn pick_line_prefers_deepest_edge_and_widest_cover() {
        let mut el: HashMap<i64, Vec<LineRef>> = HashMap::new();
        el.insert(1, vec![lr("a"), lr("b")]);
        el.insert(2, vec![lr("a"), lr("b")]);
        el.insert(4, vec![lr("b")]);
        assert_eq!(pick_line(&[1, 2, 4], &el), Some(lr("b")));
        // deepest edge 9 has no line -> falls back to edge 2; a and b tie -> "a".
        assert_eq!(pick_line(&[1, 2, 9], &el), Some(lr("a")));
        assert_eq!(pick_line(&[9], &el), None);
        assert_eq!(pick_line(&[], &el), None);
    }

    #[test]
    fn grouping_scores_and_accuracy() {
        let row = |id: &str, score: f64, acc: Option<f32>| GameRow {
            game_id: id.into(),
            opponent: "x".into(),
            side: "White".into(),
            result: "1-0".into(),
            score: Some(score),
            accuracy: acc,
            matched_plies: 4,
            deviator: Deviator::Opponent,
            deviation_label: Some("4...a6".into()),
        };
        let groups = group_by_line(vec![
            (row("g1", 1.0, Some(80.0)), Some(lr("a"))),
            (row("g2", 0.0, Some(60.0)), Some(lr("a"))),
            (row("g3", 0.5, None), Some(lr("b"))),
            (row("g4", 1.0, None), None),
            (row("g5", 1.0, None), None),
            (row("g6", 1.0, None), None),
        ]);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].line, Some(lr("a")));
        assert_eq!(groups[2].line, None);
        assert_eq!(groups[0].score_pct(), Some(50.0));
        assert_eq!(groups[0].avg_accuracy(), Some(70.0));
        assert_eq!(groups[1].avg_accuracy(), None);
        assert_eq!(user_score("0-1", "Black"), Some(1.0));
        assert_eq!(user_score("1-0", "Black"), Some(0.0));
        assert_eq!(user_score("*", "White"), None);
    }
}
