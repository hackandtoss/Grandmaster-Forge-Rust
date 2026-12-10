//! Blunder-risk decision tree (CART) trained on the user's own reviewed moves.
//!
//! Every reviewed move of the user becomes a [`RiskSample`]: how far into the game it
//! was, how much material was on the board, who was ahead, what the engine thought
//! before the move, which piece moved and whether it captured. The label is whether the
//! engine marked the move a Mistake, Blunder or Miss. A small tree (Gini impurity,
//! binary splits, a minimum leaf size) is grown on those moves and each leaf is turned
//! into a plain-English rule such as "From move 31 on, when you're behind by more than
//! 1.5 pawns". Everything is deterministic: the same moves always give the same rules.
//! A grouped 5-fold cross-validation (by game) reports how well the tree really
//! separates risky from safe moves on games it has not seen.

use crate::patterns::{fen_material, moved_piece};

/// One reviewed move of the user, as numbers the tree can split on.
#[derive(Debug, Clone, PartialEq)]
pub struct RiskSample {
    pub game_id: String,
    /// Full move number (1 for the first move of the game).
    pub move_number: f64,
    /// Material on the board, both sides (pawn 1, minor 3, rook 5, queen 9).
    pub material_total: f64,
    /// Material the user has minus material the opponent has.
    pub material_balance: f64,
    /// Engine eval before the move from the user's side, centipawns, clamped to +-1000.
    pub eval_before: f64,
    /// Piece moved: 'P', 'N', 'B', 'R', 'Q', 'K' or '?'.
    pub piece: char,
    pub is_capture: bool,
    /// Label: the engine marked the move a Mistake, Blunder or Miss.
    pub mistake: bool,
}

/// Largest eval magnitude used, in centipawns.
const EVAL_CAP: f64 = 1000.0;

/// Fewer moves than this and the tree would only describe noise.
pub const MIN_RISK_SAMPLES: usize = 500;

/// Fewest games before the rules are shown (a study of one player's 59 games found
/// that the exact splits still move between folds; below this they are mostly noise).
pub const MIN_RISK_GAMES: usize = 20;

/// Fewest mistakes before the rules are shown.
pub const MIN_RISK_MISTAKES: usize = 50;

/// Number of folds in the grouped cross-validation.
const FOLDS: usize = 5;

/// Pieces a split can ask about, in tie-breaking order.
const PIECES: [char; 6] = ['P', 'N', 'B', 'R', 'Q', 'K'];

/// Gains at or below this are treated as zero.
const MIN_GAIN: f64 = 1e-12;

/// Squares of a FEN board, index = rank * 8 + file (a1 = 0), `' '` for empty.
fn parse_board(fen: &str) -> [char; 64] {
    let mut sq = [' '; 64];
    let board = fen.split(' ').next().unwrap_or("");
    for (i, row) in board.split('/').take(8).enumerate() {
        let rank = 7 - i;
        let mut file = 0usize;
        for c in row.chars() {
            if let Some(d) = c.to_digit(10) {
                file += d as usize;
            } else {
                if file < 8 {
                    sq[rank * 8 + file] = c;
                }
                file += 1;
            }
        }
    }
    sq
}

/// Square index of a UCI square like "e4", if valid.
fn square(b: &[u8]) -> Option<usize> {
    if b.len() < 2 || !(b'a'..=b'h').contains(&b[0]) || !(b'1'..=b'8').contains(&b[1]) {
        return None;
    }
    Some(usize::from(b[1] - b'1') * 8 + usize::from(b[0] - b'a'))
}

/// Material of one colour from the parsed board.
fn side_material(sq: &[char; 64], white: bool) -> f64 {
    sq.iter()
        .filter(|c| **c != ' ' && c.is_ascii_uppercase() == white)
        .map(|c| match c.to_ascii_lowercase() {
            'p' => 1.0,
            'n' | 'b' => 3.0,
            'r' => 5.0,
            'q' => 9.0,
            _ => 0.0,
        })
        .sum()
}

/// Build a sample from the position before the move, the move (UCI) and the review result.
///
/// `eval_before_white` is the engine eval in centipawns from White's side (flipped here for
/// Black; a missing eval counts as 0). `ply` is only used when the FEN has no move number.
pub fn risk_sample(
    game_id: &str,
    fen: &str,
    uci: &str,
    ply: u32,
    eval_before_white: Option<i32>,
    user_white: bool,
    mistake: bool,
) -> RiskSample {
    let sq = parse_board(fen);
    let white_mat = side_material(&sq, true);
    let black_mat = side_material(&sq, false);
    let balance = if user_white {
        white_mat - black_mat
    } else {
        black_mat - white_mat
    };
    let move_number = fen
        .split(' ')
        .nth(5)
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(ply / 2 + 1);
    let from = square(uci.as_bytes());
    let to = uci.as_bytes().get(2..).and_then(square);
    let is_capture = match (from, to) {
        (Some(f), Some(t)) if sq[f] != ' ' => {
            let mover_white = sq[f].is_ascii_uppercase();
            let target = sq[t];
            let normal = target != ' ' && target.is_ascii_uppercase() != mover_white;
            let en_passant = sq[f].eq_ignore_ascii_case(&'p') && target == ' ' && f % 8 != t % 8;
            normal || en_passant
        }
        _ => false,
    };
    let eval = f64::from(eval_before_white.unwrap_or(0));
    let eval = if user_white { eval } else { -eval };
    RiskSample {
        game_id: game_id.to_string(),
        move_number: f64::from(move_number),
        material_total: fen_material(fen),
        material_balance: balance,
        eval_before: eval.clamp(-EVAL_CAP, EVAL_CAP),
        piece: moved_piece(fen, uci),
        is_capture,
        mistake,
    }
}

/// Limits on how big the tree may grow.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeParams {
    pub max_depth: usize,
    /// Every leaf holds at least this many moves.
    pub min_leaf: usize,
}

impl Default for TreeParams {
    fn default() -> Self {
        Self {
            max_depth: 3,
            min_leaf: 40,
        }
    }
}

/// One leaf of the tree, in plain English.
#[derive(Debug, Clone, PartialEq)]
pub struct RiskRule {
    /// Each condition on its own ("from move 31 on"); empty for the root-only tree.
    pub conditions: Vec<String>,
    /// The conditions joined into one sentence fragment ("From move 31 on, when ...").
    pub text: String,
    pub samples: usize,
    pub mistakes: usize,
    /// Share of the moves in this leaf that were mistakes.
    pub rate: f64,
    /// `rate` divided by the overall mistake rate.
    pub lift: f64,
}

/// The trained tree as rules, riskiest first.
#[derive(Debug, Clone, PartialEq)]
pub struct RiskModel {
    pub rules: Vec<RiskRule>,
    /// Overall share of moves that were mistakes.
    pub base_rate: f64,
    pub samples: usize,
    pub games: usize,
    /// Cross-validated ROC AUC (grouped by game); `None` with fewer than 5 games.
    pub cv_auc: Option<f64>,
}

impl RiskModel {
    /// Whether there is enough data ([`MIN_RISK_GAMES`] games and [`MIN_RISK_MISTAKES`]
    /// mistakes) for the rules to be worth showing.
    pub fn enough_data(&self) -> bool {
        let mistakes = (self.base_rate * self.samples as f64).round() as usize;
        self.games >= MIN_RISK_GAMES && mistakes >= MIN_RISK_MISTAKES
    }
}

// ---------------------------------------------------------------------------
// Tree
// ---------------------------------------------------------------------------

/// Numeric features, in tie-breaking order.
const NUM_NAMES: [&str; 4] = [
    "move_number",
    "material_total",
    "material_balance",
    "eval_before",
];

fn num_value(s: &RiskSample, f: usize) -> f64 {
    match f {
        0 => s.move_number,
        1 => s.material_total,
        2 => s.material_balance,
        _ => s.eval_before,
    }
}

/// A yes/no question about a move. "Yes" goes left.
#[derive(Debug, Clone, PartialEq)]
enum Split {
    /// feature <= threshold
    Num { f: usize, thr: f64 },
    /// moved piece is this one
    Piece(char),
    /// move is a capture
    Capture,
}

impl Split {
    fn yes(&self, s: &RiskSample) -> bool {
        match self {
            Split::Num { f, thr } => num_value(s, *f) <= *thr,
            Split::Piece(c) => s.piece == *c,
            Split::Capture => s.is_capture,
        }
    }
}

struct Node {
    n: usize,
    pos: usize,
    children: Option<Box<(Split, Node, Node)>>,
}

impl Node {
    fn rate(&self) -> f64 {
        if self.n == 0 {
            0.0
        } else {
            self.pos as f64 / self.n as f64
        }
    }

    fn predict(&self, s: &RiskSample) -> f64 {
        match &self.children {
            None => self.rate(),
            Some(c) => {
                if c.0.yes(s) {
                    c.1.predict(s)
                } else {
                    c.2.predict(s)
                }
            }
        }
    }
}

fn gini(n: usize, pos: usize) -> f64 {
    if n == 0 {
        return 0.0;
    }
    let p = pos as f64 / n as f64;
    2.0 * p * (1.0 - p)
}

/// Weighted child impurity improvement, or `None` if either child is too small.
fn gain(n: usize, pos: usize, ln: usize, lp: usize, min_leaf: usize) -> Option<f64> {
    let rn = n - ln;
    if ln < min_leaf || rn < min_leaf {
        return None;
    }
    let weighted = (ln as f64 * gini(ln, lp) + rn as f64 * gini(rn, pos - lp)) / n as f64;
    Some(gini(n, pos) - weighted)
}

/// The best split by Gini gain; ties go to the earlier feature, then the lower threshold.
fn best_split(samples: &[&RiskSample], min_leaf: usize) -> Option<Split> {
    let n = samples.len();
    let pos = samples.iter().filter(|s| s.mistake).count();
    let mut best: Option<(f64, Split)> = None;
    let mut consider = |g: Option<f64>, split: Split| {
        if let Some(g) = g {
            if g > MIN_GAIN && best.as_ref().is_none_or(|b| g > b.0 + MIN_GAIN) {
                best = Some((g, split));
            }
        }
    };

    for f in 0..NUM_NAMES.len() {
        let mut order: Vec<&&RiskSample> = samples.iter().collect();
        order.sort_by(|a, b| num_value(a, f).total_cmp(&num_value(b, f)));
        let mut lp = 0;
        for i in 0..n.saturating_sub(1) {
            if order[i].mistake {
                lp += 1;
            }
            let (a, b) = (num_value(order[i], f), num_value(order[i + 1], f));
            if a < b {
                consider(
                    gain(n, pos, i + 1, lp, min_leaf),
                    Split::Num {
                        f,
                        thr: (a + b) / 2.0,
                    },
                );
            }
        }
    }
    for c in PIECES {
        let ln = samples.iter().filter(|s| s.piece == c).count();
        let lp = samples.iter().filter(|s| s.piece == c && s.mistake).count();
        consider(gain(n, pos, ln, lp, min_leaf), Split::Piece(c));
    }
    let ln = samples.iter().filter(|s| s.is_capture).count();
    let lp = samples.iter().filter(|s| s.is_capture && s.mistake).count();
    consider(gain(n, pos, ln, lp, min_leaf), Split::Capture);

    best.map(|b| b.1)
}

fn grow(samples: &[&RiskSample], depth: usize, params: &TreeParams) -> Node {
    let n = samples.len();
    let pos = samples.iter().filter(|s| s.mistake).count();
    let mut node = Node {
        n,
        pos,
        children: None,
    };
    if depth >= params.max_depth || pos == 0 || pos == n {
        return node;
    }
    if let Some(split) = best_split(samples, params.min_leaf.max(1)) {
        let (yes, no): (Vec<&RiskSample>, Vec<&RiskSample>) =
            samples.iter().partition(|s| split.yes(s));
        let left = grow(&yes, depth + 1, params);
        let right = grow(&no, depth + 1, params);
        node.children = Some(Box::new((split, left, right)));
    }
    node
}

// ---------------------------------------------------------------------------
// Plain-English rules
// ---------------------------------------------------------------------------

/// One answer on the way down to a leaf.
#[derive(Debug, Clone, PartialEq)]
struct Cond {
    split: Split,
    yes: bool,
}

/// Collect (path, node) for every leaf.
fn leaves<'a>(node: &'a Node, path: &mut Vec<Cond>, out: &mut Vec<(Vec<Cond>, &'a Node)>) {
    match &node.children {
        None => out.push((path.clone(), node)),
        Some(c) => {
            for (child, yes) in [(&c.1, true), (&c.2, false)] {
                path.push(Cond {
                    split: c.0.clone(),
                    yes,
                });
                leaves(child, path, out);
                path.pop();
            }
        }
    }
}

/// Trim a number to at most one decimal, without a trailing ".0".
fn num1(x: f64) -> String {
    let s = format!("{:.1}", x.abs());
    s.strip_suffix(".0").unwrap_or(&s).to_string()
}

/// "2 pawns", "1 pawn", "1.5 pawns" from a magnitude in pawns.
fn pawns(x: f64) -> String {
    let s = num1(x);
    if s == "1" {
        "1 pawn".to_string()
    } else {
        format!("{s} pawns")
    }
}

/// Wording for a signed "how far ahead" quantity bounded by `lo < x <= hi`.
/// `unit` renders a magnitude; `tail` is appended after it ("" or " in material").
fn lead_phrase(
    lo: Option<f64>,
    hi: Option<f64>,
    unit: &dyn Fn(f64) -> String,
    tail: &str,
) -> String {
    match (lo, hi) {
        (Some(l), None) if l >= 0.0 => format!("when you're ahead by more than {}{tail}", unit(l)),
        (Some(l), None) => format!("when you're not behind by more than {}{tail}", unit(l)),
        (None, Some(h)) if h < 0.0 => format!("when you're behind by more than {}{tail}", unit(h)),
        (None, Some(h)) => format!("when you're not ahead by more than {}{tail}", unit(h)),
        (Some(l), Some(h)) if l < 0.0 && h > 0.0 => {
            let wide = l.abs().max(h);
            if wide <= 1.5 {
                format!("in roughly level positions (within {}{tail})", unit(wide))
            } else if l.abs().min(h) * 1.5 >= wide {
                format!("unless either side is more than {} up{tail}", unit(wide))
            } else {
                format!("from {} behind to {} ahead{tail}", unit(l), unit(h))
            }
        }
        (Some(l), Some(h)) if l >= 0.0 => {
            format!("when you're ahead by {} to {}{tail}", num1(l), unit(h))
        }
        (Some(l), Some(h)) => {
            format!("when you're behind by {} to {}{tail}", num1(h), unit(l))
        }
        (None, None) => String::new(),
    }
}

fn piece_name(c: char) -> &'static str {
    match c {
        'P' => "pawn",
        'N' => "knight",
        'B' => "bishop",
        'R' => "rook",
        'Q' => "queen",
        'K' => "king",
        _ => "piece",
    }
}

/// Merge the answers along one path into short plain-English conditions.
fn describe(path: &[Cond]) -> Vec<String> {
    // lo = tightest "greater than" bound, hi = tightest "at most" bound.
    let mut lo: [Option<f64>; 4] = [None; 4];
    let mut hi: [Option<f64>; 4] = [None; 4];
    let mut is_piece: Option<char> = None;
    let mut not_pieces: Vec<char> = Vec::new();
    let mut capture: Option<bool> = None;
    for c in path {
        match (&c.split, c.yes) {
            (Split::Num { f, thr }, true) => {
                hi[*f] = Some(hi[*f].map_or(*thr, |h| h.min(*thr)));
            }
            (Split::Num { f, thr }, false) => {
                lo[*f] = Some(lo[*f].map_or(*thr, |l| l.max(*thr)));
            }
            (Split::Piece(p), true) => is_piece = Some(*p),
            (Split::Piece(p), false) => {
                if !not_pieces.contains(p) {
                    not_pieces.push(*p);
                }
            }
            (Split::Capture, yes) => capture = Some(yes),
        }
    }

    let mut out = Vec::new();
    // Move number (whole numbers: "> 30.5" means from move 31).
    match (lo[0], hi[0]) {
        (Some(l), None) => out.push(format!("from move {} on", l.floor() as i64 + 1)),
        (None, Some(h)) => out.push(format!("before move {}", h.floor() as i64 + 1)),
        (Some(l), Some(h)) => out.push(format!(
            "moves {} to {}",
            l.floor() as i64 + 1,
            h.floor() as i64
        )),
        (None, None) => {}
    }
    // Material on the board.
    // (78 points at the start: 8 pawns, 2 knights, 2 bishops, 2 rooks, a queen, per side.)
    match (lo[1], hi[1]) {
        (Some(l), None) => {
            let l = l.floor() as i64;
            out.push(if l >= 70 {
                format!("before the big trades (more than {l} of 78 material points left)")
            } else {
                format!("with more than {l} of 78 material points left")
            });
        }
        (None, Some(h)) => {
            let h = h.floor() as i64;
            out.push(if h <= 30 {
                format!("in the endgame ({h} or fewer of 78 material points left)")
            } else if h >= 70 {
                format!("once trades have started ({h} or fewer of 78 material points left)")
            } else {
                format!("with {h} or fewer of 78 material points left")
            });
        }
        (Some(l), Some(h)) => out.push(format!(
            "with {} to {} of 78 material points left",
            l.floor() as i64 + 1,
            h.floor() as i64
        )),
        (None, None) => {}
    }
    // Material balance, in points.
    if lo[2].is_some() || hi[2].is_some() {
        let unit = |x: f64| num1(x);
        let text = match (lo[2], hi[2]) {
            (Some(l), None) if l >= 0.0 => {
                format!("when you're up more than {} in material", unit(l))
            }
            (Some(l), None) => format!("when you're not down more than {} in material", unit(l)),
            (None, Some(h)) if h < 0.0 => {
                format!("when you're down more than {} in material", unit(h))
            }
            (None, Some(h)) => format!("when you're not up more than {} in material", unit(h)),
            (l, h) => {
                let t = lead_phrase(l, h, &|x| num1(x), " in material");
                t.replace("ahead by", "up by")
                    .replace("behind by", "down by")
            }
        };
        out.push(text);
    }
    // Engine eval, shown in pawns.
    if lo[3].is_some() || hi[3].is_some() {
        out.push(lead_phrase(
            lo[3].map(|x| x / 100.0),
            hi[3].map(|x| x / 100.0),
            &pawns,
            "",
        ));
    }
    if let Some(p) = is_piece {
        out.push(format!("moving your {}", piece_name(p)));
    } else if !not_pieces.is_empty() {
        let names: Vec<&str> = not_pieces.iter().map(|p| piece_name(*p)).collect();
        out.push(format!("not moving your {}", names.join(" or ")));
    }
    match capture {
        Some(true) => out.push("when capturing".to_string()),
        Some(false) => out.push("when not capturing".to_string()),
        None => {}
    }
    out
}

/// Join conditions into one sentence fragment, first letter capitalised.
fn join_text(conditions: &[String]) -> String {
    if conditions.is_empty() {
        return "All positions".to_string();
    }
    let joined = conditions.join(", ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => joined,
    }
}

// ---------------------------------------------------------------------------
// Evaluation
// ---------------------------------------------------------------------------

/// ROC AUC of `scores` against boolean labels, ties handled by average ranks.
/// `None` if either class is missing.
fn roc_auc(scored: &[(f64, bool)]) -> Option<f64> {
    let np = scored.iter().filter(|s| s.1).count();
    let nn = scored.len() - np;
    if np == 0 || nn == 0 {
        return None;
    }
    let mut order: Vec<&(f64, bool)> = scored.iter().collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut rank_sum = 0.0;
    let mut i = 0;
    while i < order.len() {
        let mut j = i;
        while j + 1 < order.len() && order[j + 1].0 == order[i].0 {
            j += 1;
        }
        // Ranks are 1-based; the tied block i..=j shares their average.
        let avg = (i + j) as f64 / 2.0 + 1.0;
        rank_sum += avg * order[i..=j].iter().filter(|s| s.1).count() as f64;
        i = j + 1;
    }
    let np = np as f64;
    Some((rank_sum - np * (np + 1.0) / 2.0) / (np * nn as f64))
}

/// Grouped cross-validated AUC: games are dealt round-robin (sorted by id) into folds.
fn cross_validated_auc(samples: &[RiskSample], params: &TreeParams) -> Option<f64> {
    let mut ids: Vec<&str> = samples.iter().map(|s| s.game_id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() < FOLDS {
        return None;
    }
    let fold_of = |s: &RiskSample| ids.binary_search(&s.game_id.as_str()).unwrap_or(0) % FOLDS;
    let mut scored: Vec<(f64, bool)> = Vec::new();
    for fold in 0..FOLDS {
        let train: Vec<&RiskSample> = samples.iter().filter(|s| fold_of(s) != fold).collect();
        let tree = grow(&train, 0, params);
        scored.extend(
            samples
                .iter()
                .filter(|s| fold_of(s) == fold)
                .map(|s| (tree.predict(s), s.mistake)),
        );
    }
    roc_auc(&scored)
}

/// Train the tree and describe its leaves. `None` if there are too few moves
/// ([`MIN_RISK_SAMPLES`]) or the labels are all the same.
pub fn train_risk_model(samples: &[RiskSample], params: &TreeParams) -> Option<RiskModel> {
    if samples.len() < MIN_RISK_SAMPLES {
        return None;
    }
    let pos = samples.iter().filter(|s| s.mistake).count();
    if pos == 0 || pos == samples.len() {
        return None;
    }
    let base_rate = pos as f64 / samples.len() as f64;
    let refs: Vec<&RiskSample> = samples.iter().collect();
    let tree = grow(&refs, 0, params);

    let mut found = Vec::new();
    leaves(&tree, &mut Vec::new(), &mut found);
    let mut rules: Vec<RiskRule> = found
        .into_iter()
        .map(|(path, node)| {
            let conditions = describe(&path);
            let rate = node.rate();
            RiskRule {
                text: join_text(&conditions),
                conditions,
                samples: node.n,
                mistakes: node.pos,
                rate,
                lift: rate / base_rate,
            }
        })
        .collect();
    // Stable sort: equal rates keep tree order.
    rules.sort_by(|a, b| b.rate.total_cmp(&a.rate));

    let mut games: Vec<&str> = samples.iter().map(|s| s.game_id.as_str()).collect();
    games.sort_unstable();
    games.dedup();

    Some(RiskModel {
        rules,
        base_rate,
        samples: samples.len(),
        games: games.len(),
        cv_auc: cross_validated_auc(samples, params),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    /// Deterministic uniform values in [0, 1).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// 60 games x 20 moves with a rule picked by `label`.
    fn synthetic(label: impl Fn(&RiskSample, f64) -> bool) -> Vec<RiskSample> {
        let mut rng = Lcg(7);
        let mut out = Vec::new();
        for g in 0..60 {
            for m in 0..20 {
                let mut s = RiskSample {
                    game_id: format!("g{g:02}"),
                    move_number: f64::from(m * 2 + 1 + (g % 2)),
                    material_total: (10.0 + rng.next() * 60.0).floor(),
                    material_balance: (rng.next() * 12.0 - 6.0).floor(),
                    eval_before: (rng.next() * 1000.0 - 500.0).floor(),
                    piece: PIECES[(rng.next() * 6.0) as usize % 6],
                    is_capture: rng.next() < 0.2,
                    mistake: false,
                };
                s.mistake = label(&s, rng.next());
                out.push(s);
            }
        }
        out
    }

    fn endgame_behind(s: &RiskSample, r: f64) -> bool {
        let risky = s.eval_before < -150.0 && s.material_total <= 30.0;
        r < if risky { 0.7 } else { 0.05 }
    }

    #[test]
    fn sample_features_from_fen() {
        // After 1.e4 d5: white to move, a capture e4xd5 is available.
        let fen = "rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2";
        let s = risk_sample("g", fen, "e4d5", 2, Some(30), true, true);
        assert_eq!(s.move_number, 2.0);
        assert_eq!(s.piece, 'P');
        assert!(s.is_capture);
        assert!(s.mistake);
        assert_eq!(s.material_total, 78.0);
        assert_eq!(s.material_balance, 0.0);
        assert_eq!(s.eval_before, 30.0);

        let quiet = risk_sample("g", START, "g1f3", 0, None, true, false);
        assert!(!quiet.is_capture);
        assert_eq!(quiet.piece, 'N');
        assert_eq!(quiet.eval_before, 0.0);
    }

    #[test]
    fn sample_flips_eval_and_balance_for_black() {
        // White is up a queen; the user plays Black.
        let fen = "4k3/8/8/8/8/8/8/3QK3 b - - 0 40";
        let s = risk_sample("g", fen, "e8d8", 79, Some(900), false, false);
        assert_eq!(s.eval_before, -900.0);
        assert_eq!(s.material_balance, -9.0);
        assert_eq!(s.material_total, 9.0);
        assert_eq!(s.move_number, 40.0);
        assert_eq!(s.piece, 'K');
        let big = risk_sample("g", fen, "e8d8", 79, Some(5000), true, false);
        assert_eq!(big.eval_before, 1000.0);
    }

    #[test]
    fn en_passant_counts_as_capture() {
        let fen = "4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 3";
        let s = risk_sample("g", fen, "e5d6", 4, None, true, false);
        assert!(s.is_capture);
    }

    #[test]
    fn too_few_samples_or_one_class_gives_none() {
        let few = synthetic(endgame_behind);
        assert!(train_risk_model(&few[..MIN_RISK_SAMPLES - 1], &TreeParams::default()).is_none());
        let none = synthetic(|_, _| false);
        assert!(train_risk_model(&none, &TreeParams::default()).is_none());
        let all = synthetic(|_, _| true);
        assert!(train_risk_model(&all, &TreeParams::default()).is_none());
    }

    #[test]
    fn finds_behind_in_the_endgame() {
        let data = synthetic(endgame_behind);
        let model = train_risk_model(&data, &TreeParams::default()).expect("model");
        let top = &model.rules[0];
        assert!(top.text.contains("behind"), "{}", top.text);
        assert!(top.text.contains("endgame"), "{}", top.text);
        assert!(model
            .rules
            .iter()
            .all(|r| r.rate <= top.rate + f64::EPSILON));
        assert!(top.lift > 2.0);
        assert_eq!(model.samples, 1200);
        assert_eq!(model.games, 60);
        let total: usize = model.rules.iter().map(|r| r.samples).sum();
        assert_eq!(total, model.samples);
        assert!(model.cv_auc.expect("auc") > 0.75);
    }

    #[test]
    fn min_leaf_is_respected() {
        let data = synthetic(endgame_behind);
        for min_leaf in [10, 40, 150] {
            let params = TreeParams {
                max_depth: 4,
                min_leaf,
            };
            let model = train_risk_model(&data, &params).expect("model");
            assert!(model.rules.iter().all(|r| r.samples >= min_leaf));
        }
        // Too large for any split: only the root remains.
        let params = TreeParams {
            max_depth: 3,
            min_leaf: 700,
        };
        let model = train_risk_model(&data, &params).expect("model");
        assert_eq!(model.rules.len(), 1);
        assert_eq!(model.rules[0].text, "All positions");
        assert!(model.rules[0].conditions.is_empty());
    }

    #[test]
    fn conditions_merge_along_a_path() {
        let num = |f, thr, yes| Cond {
            split: Split::Num { f, thr },
            yes,
        };
        // move > 10.5, move > 14.5, move <= 40.5, move <= 30.5 -> moves 15 to 30
        let path = [
            num(0, 10.5, false),
            num(0, 14.5, false),
            num(0, 40.5, true),
            num(0, 30.5, true),
        ];
        assert_eq!(describe(&path), vec!["moves 15 to 30".to_string()]);

        let path = [num(0, 20.5, false), num(0, 30.5, false)];
        assert_eq!(describe(&path), vec!["from move 31 on".to_string()]);
        assert_eq!(
            join_text(&describe(&[num(0, 30.5, false), num(3, -150.5, true),])),
            "From move 31 on, when you're behind by more than 1.5 pawns"
        );
        assert_eq!(
            describe(&[num(1, 30.5, true)]),
            vec!["in the endgame (30 or fewer of 78 material points left)".to_string()]
        );
        assert_eq!(
            describe(&[num(1, 60.5, false)]),
            vec!["with more than 60 of 78 material points left".to_string()]
        );
        assert_eq!(
            describe(&[num(0, 11.5, true)]),
            vec!["before move 12".to_string()]
        );
        assert_eq!(
            describe(&[num(3, 200.5, false)]),
            vec!["when you're ahead by more than 2 pawns".to_string()]
        );
        assert_eq!(
            describe(&[num(3, -50.0, false), num(3, 50.0, true)]),
            vec!["in roughly level positions (within 0.5 pawns)".to_string()]
        );
        let q = Cond {
            split: Split::Piece('Q'),
            yes: false,
        };
        let cap = Cond {
            split: Split::Capture,
            yes: true,
        };
        assert_eq!(
            describe(&[q.clone(), cap]),
            vec![
                "not moving your queen".to_string(),
                "when capturing".to_string()
            ]
        );
        let yes_q = Cond { yes: true, ..q };
        assert_eq!(describe(&[yes_q]), vec!["moving your queen".to_string()]);
    }

    #[test]
    fn auc_perfect_and_ties() {
        let perfect: Vec<(f64, bool)> = (0..100).map(|i| (f64::from(i), i >= 50)).collect();
        assert!((roc_auc(&perfect).expect("auc") - 1.0).abs() < 1e-12);
        let reversed: Vec<(f64, bool)> = (0..100).map(|i| (f64::from(i), i < 50)).collect();
        assert!(roc_auc(&reversed).expect("auc").abs() < 1e-12);
        let all_tied: Vec<(f64, bool)> = (0..100).map(|i| (1.0, i % 3 == 0)).collect();
        assert!((roc_auc(&all_tied).expect("auc") - 0.5).abs() < 1e-12);
        assert!(roc_auc(&[(1.0, true)]).is_none());
    }

    #[test]
    fn cv_auc_high_when_separable_and_near_half_for_noise() {
        let separable = synthetic(|s, _| s.eval_before < -100.0);
        let model = train_risk_model(&separable, &TreeParams::default()).expect("model");
        assert!(model.cv_auc.expect("auc") > 0.95);

        let noise = synthetic(|_, r| r < 0.15);
        let model = train_risk_model(&noise, &TreeParams::default()).expect("model");
        let auc = model.cv_auc.expect("auc");
        assert!((0.4..0.6).contains(&auc), "auc {auc}");
    }

    #[test]
    fn cv_auc_needs_five_games() {
        let mut data = synthetic(endgame_behind);
        data.retain(|s| s.game_id.as_str() < "g04");
        // Only 4 games left; pad to the minimum with copies from them.
        let copy = data.clone();
        while data.len() < MIN_RISK_SAMPLES {
            data.extend(copy.iter().cloned());
        }
        if let Some(model) = train_risk_model(&data, &TreeParams::default()) {
            assert_eq!(model.games, 4);
            assert!(model.cv_auc.is_none());
        }
    }

    #[test]
    fn wide_eval_ranges_are_not_called_level() {
        let p = |x: f64| pawns(x);
        assert_eq!(
            lead_phrase(Some(-0.5), Some(0.4), &p, ""),
            "in roughly level positions (within 0.5 pawns)"
        );
        assert_eq!(
            lead_phrase(Some(-8.3), Some(8.3), &p, ""),
            "unless either side is more than 8.3 pawns up"
        );
        assert_eq!(
            lead_phrase(Some(-1.2), Some(3.0), &p, ""),
            "from 1.2 pawns behind to 3 pawns ahead"
        );
    }

    #[test]
    fn training_is_deterministic() {
        let data = synthetic(endgame_behind);
        let a = train_risk_model(&data, &TreeParams::default());
        let b = train_risk_model(&data, &TreeParams::default());
        assert_eq!(a, b);
        assert!(a.is_some());
    }
}
