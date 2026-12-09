//! Pure logic for the Drills page: puzzle rush / streak difficulty ladders,
//! coordinate drills, and blindfold visualization questions.
//!
//! Board indices follow the UI convention: `0 = a8`, `7 = h8`, `56 = a1`, `63 = h1`.
//! Nothing here touches the database or the UI; randomness comes from the small
//! seedable [`Rng`] so every generator is deterministic under test.

use serde_json::json;
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Move, Piece, Position, Role, Square};

// ---------------------------------------------------------------- randomness

/// Tiny xorshift64* generator (no external crate; quality is plenty for drills).
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self((seed ^ 0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// Seeded from the wall clock.
    pub fn from_clock() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        Self::new(nanos)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform-ish value in `0..n` (returns 0 when `n` is 0).
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() >> 11) as usize % n
        }
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }
}

// ----------------------------------------------------------- squares / names

/// Algebraic name of a board index (`0 -> "a8"`, `63 -> "h1"`).
pub fn square_name(idx: u8) -> String {
    let file = (b'a' + idx % 8) as char;
    let rank = (b'8' - idx / 8) as char;
    format!("{file}{rank}")
}

/// Board index of an algebraic name.
pub fn square_index(name: &str) -> Option<u8> {
    let &[f, r] = name.as_bytes() else {
        return None;
    };
    if !(b'a'..=b'h').contains(&f) || !(b'1'..=b'8').contains(&r) {
        return None;
    }
    Some((b'8' - r) * 8 + (f - b'a'))
}

fn to_square(idx: u8) -> Square {
    let file = u32::from(idx % 8);
    let rank = 7 - u32::from(idx / 8);
    Square::new(rank * 8 + file)
}

fn from_square(sq: Square) -> u8 {
    let v = u32::from(sq);
    ((7 - v / 8) * 8 + v % 8) as u8
}

// -------------------------------------------------------------- puzzle rush

/// Strikes that end a run (Survival, and timed runs too).
pub const MAX_STRIKES: u32 = 3;
/// Rush starts this far below the user's puzzle rating.
pub const RUSH_START_BELOW: i32 = 600;
/// Rush target rating rises by `RUSH_STEP` every `RUSH_SOLVES_PER_STEP` solves.
pub const RUSH_STEP: i32 = 70;
pub const RUSH_SOLVES_PER_STEP: u32 = 2;
/// Streak starts this far below the user's rating and rises per solve.
pub const STREAK_START_BELOW: i32 = 300;
pub const STREAK_STEP: i32 = 45;
const MIN_RATING: i32 = 400;
const MAX_RATING: i32 = 3000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RushMode {
    Timed3,
    Timed5,
    Survival,
}

impl RushMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Timed3 => "3min",
            Self::Timed5 => "5min",
            Self::Survival => "survival",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "3min" => Some(Self::Timed3),
            "5min" => Some(Self::Timed5),
            "survival" => Some(Self::Survival),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Timed3 => "3 minutes",
            Self::Timed5 => "5 minutes",
            Self::Survival => "Survival",
        }
    }

    /// `None` = no clock.
    pub fn time_limit_secs(self) -> Option<u32> {
        match self {
            Self::Timed3 => Some(180),
            Self::Timed5 => Some(300),
            Self::Survival => None,
        }
    }
}

/// Rating of the first rush puzzle for a user rated `puzzle_rating`.
pub fn rush_start_rating(puzzle_rating: i32) -> i32 {
    (puzzle_rating - RUSH_START_BELOW).clamp(MIN_RATING, MAX_RATING)
}

/// Target rating of the next rush puzzle after `solved` solves.
pub fn rush_target_rating(start: i32, solved: u32) -> i32 {
    (start + (solved / RUSH_SOLVES_PER_STEP) as i32 * RUSH_STEP).clamp(MIN_RATING, MAX_RATING)
}

pub fn streak_start_rating(puzzle_rating: i32) -> i32 {
    (puzzle_rating - STREAK_START_BELOW).clamp(MIN_RATING, MAX_RATING)
}

/// Target rating of the next streak puzzle: rises with every solve.
pub fn streak_target_rating(start: i32, streak: u32) -> i32 {
    (start + streak as i32 * STREAK_STEP).clamp(MIN_RATING, MAX_RATING)
}

/// A puzzle the user failed during a rush (kept for the summary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RushMiss {
    pub puzzle_id: String,
    pub rating: i32,
}

#[derive(Debug, Clone)]
pub struct RushRun {
    pub mode: RushMode,
    pub start_rating: i32,
    pub solved: u32,
    pub strikes: u32,
    pub misses: Vec<RushMiss>,
}

impl RushRun {
    pub fn new(mode: RushMode, puzzle_rating: i32) -> Self {
        Self {
            mode,
            start_rating: rush_start_rating(puzzle_rating),
            solved: 0,
            strikes: 0,
            misses: Vec::new(),
        }
    }

    pub fn target_rating(&self) -> i32 {
        rush_target_rating(self.start_rating, self.solved)
    }

    pub fn record_solve(&mut self) {
        self.solved += 1;
    }

    /// Register a wrong move; returns true when the run is over (3 strikes).
    pub fn record_strike(&mut self, puzzle_id: &str, rating: i32) -> bool {
        self.strikes += 1;
        self.misses.push(RushMiss {
            puzzle_id: puzzle_id.to_string(),
            rating,
        });
        self.strikes >= MAX_STRIKES
    }

    pub fn score(&self) -> i64 {
        i64::from(self.solved)
    }

    pub fn details_json(&self, duration_secs: u32) -> String {
        json!({
            "solved": self.solved,
            "strikes": self.strikes,
            "start_rating": self.start_rating,
            "final_target": self.target_rating(),
            "duration_secs": duration_secs,
            "misses": self
                .misses
                .iter()
                .map(|m| json!({"id": m.puzzle_id, "rating": m.rating}))
                .collect::<Vec<_>>(),
        })
        .to_string()
    }
}

#[derive(Debug, Clone)]
pub struct StreakRun {
    pub start_rating: i32,
    pub streak: u32,
    pub skips_left: u32,
    pub skipped: u32,
}

impl StreakRun {
    pub fn new(puzzle_rating: i32) -> Self {
        Self {
            start_rating: streak_start_rating(puzzle_rating),
            streak: 0,
            skips_left: 1,
            skipped: 0,
        }
    }

    pub fn target_rating(&self) -> i32 {
        streak_target_rating(self.start_rating, self.streak)
    }

    pub fn record_solve(&mut self) {
        self.streak += 1;
    }

    /// Use the one skip; false when none is left. The difficulty does not rise.
    pub fn skip(&mut self) -> bool {
        if self.skips_left == 0 {
            return false;
        }
        self.skips_left -= 1;
        self.skipped += 1;
        true
    }

    pub fn score(&self) -> i64 {
        i64::from(self.streak)
    }

    pub fn details_json(&self, duration_secs: u32, failed_puzzle: Option<&str>) -> String {
        json!({
            "streak": self.streak,
            "skipped": self.skipped,
            "start_rating": self.start_rating,
            "ended_on": failed_puzzle,
            "duration_secs": duration_secs,
        })
        .to_string()
    }
}

// --------------------------------------------------------------- coordinates

pub const COORD_ROUND_SECS: u32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    White,
    Black,
    Random,
}

impl Orientation {
    pub fn key(self) -> &'static str {
        match self {
            Self::White => "white",
            Self::Black => "black",
            Self::Random => "random",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "white" => Some(Self::White),
            "black" => Some(Self::Black),
            "random" => Some(Self::Random),
            _ => None,
        }
    }

    /// Whether the board is drawn flipped (Black at the bottom) for the next question.
    pub fn flipped(self, rng: &mut Rng) -> bool {
        match self {
            Self::White => false,
            Self::Black => true,
            Self::Random => rng.below(2) == 1,
        }
    }
}

/// Variant key used when saving a coordinates run, e.g. `find_white`, `name_random`.
pub fn coords_variant(name_mode: bool, orientation: Orientation) -> String {
    format!(
        "{}_{}",
        if name_mode { "name" } else { "find" },
        orientation.key()
    )
}

/// A random square different from `avoid`.
pub fn random_square(rng: &mut Rng, avoid: Option<u8>) -> u8 {
    loop {
        let s = rng.below(64) as u8;
        if Some(s) != avoid {
            return s;
        }
    }
}

/// Four distinct square names including `answer`, in random order.
pub fn coord_choices(rng: &mut Rng, answer: u8) -> Vec<String> {
    let mut picks = vec![answer];
    while picks.len() < 4 {
        // Half of the distractors share the file or rank with the answer: harder, more fun.
        let cand = if rng.below(2) == 0 {
            if rng.below(2) == 0 {
                (answer / 8) * 8 + rng.below(8) as u8
            } else {
                (rng.below(8) as u8) * 8 + answer % 8
            }
        } else {
            rng.below(64) as u8
        };
        if !picks.contains(&cand) {
            picks.push(cand);
        }
    }
    rng.shuffle(&mut picks);
    picks.into_iter().map(square_name).collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoordsRound {
    pub correct: u32,
    pub wrong: u32,
}

impl CoordsRound {
    pub fn answer(&mut self, ok: bool) {
        if ok {
            self.correct += 1;
        } else {
            self.wrong += 1;
        }
    }

    pub fn score(&self) -> i64 {
        i64::from(self.correct)
    }

    pub fn accuracy_pct(&self) -> u32 {
        accuracy_pct(self.correct, self.correct + self.wrong)
    }

    pub fn details_json(&self) -> String {
        json!({
            "correct": self.correct,
            "wrong": self.wrong,
            "accuracy_pct": self.accuracy_pct(),
        })
        .to_string()
    }
}

pub fn accuracy_pct(correct: u32, total: u32) -> u32 {
    (correct * 100 + total / 2).checked_div(total).unwrap_or(0)
}

// ------------------------------------------------------------ visualization

pub const RECALL_QUESTIONS: usize = 5;
pub const FOLLOW_MIN_MOVES: usize = 2;
pub const FOLLOW_MAX_MOVES: usize = 6;

fn color_word(c: Color) -> &'static str {
    if c == Color::White {
        "white"
    } else {
        "black"
    }
}

fn role_word(r: Role) -> &'static str {
    match r {
        Role::Pawn => "pawn",
        Role::Knight => "knight",
        Role::Bishop => "bishop",
        Role::Rook => "rook",
        Role::Queen => "queen",
        Role::King => "king",
    }
}

/// FEN letter of a piece (uppercase = White).
pub fn piece_code(p: Piece) -> char {
    p.char()
}

/// One recall question about a hidden position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecallQuestion {
    /// "What is on e4?" Answer is a piece or an empty square (`None`).
    WhatIsOn { square: u8, piece: Option<char> },
    /// "Where is the white queen?" Any square in `squares` is accepted.
    WhereIs {
        color: Color,
        role: Role,
        squares: Vec<u8>,
    },
}

impl RecallQuestion {
    pub fn text(&self) -> String {
        match self {
            Self::WhatIsOn { square, .. } => format!("What is on {}?", square_name(*square)),
            Self::WhereIs { color, role, .. } => {
                format!("Where is the {} {}?", color_word(*color), role_word(*role))
            }
        }
    }

    /// True for questions answered by clicking a square on the board.
    pub fn wants_square(&self) -> bool {
        matches!(self, Self::WhereIs { .. })
    }

    pub fn check_square(&self, sq: u8) -> bool {
        match self {
            Self::WhereIs { squares, .. } => squares.contains(&sq),
            Self::WhatIsOn { .. } => false,
        }
    }

    /// `choice` is a FEN piece letter, or `None` for "empty".
    pub fn check_piece(&self, choice: Option<char>) -> bool {
        match self {
            Self::WhatIsOn { piece, .. } => *piece == choice,
            Self::WhereIs { .. } => false,
        }
    }

    /// Square to highlight when revealing the answer.
    pub fn reveal_square(&self) -> u8 {
        match self {
            Self::WhatIsOn { square, .. } => *square,
            Self::WhereIs { squares, .. } => squares.first().copied().unwrap_or(0),
        }
    }

    pub fn answer_text(&self) -> String {
        match self {
            Self::WhatIsOn { piece: Some(c), .. } => {
                let color = if c.is_ascii_uppercase() {
                    "white"
                } else {
                    "black"
                };
                let role = Role::from_char(c.to_ascii_lowercase())
                    .map(role_word)
                    .unwrap_or("piece");
                format!("a {color} {role}")
            }
            Self::WhatIsOn { piece: None, .. } => "an empty square".to_string(),
            Self::WhereIs { squares, .. } => squares
                .iter()
                .map(|s| square_name(*s))
                .collect::<Vec<_>>()
                .join(" or "),
        }
    }
}

fn parse_fen(fen: &str) -> Option<Chess> {
    fen.parse::<Fen>()
        .ok()?
        .into_position(CastlingMode::Standard)
        .ok()
}

fn occupied(pos: &Chess) -> Vec<(u8, Piece)> {
    let mut out = Vec::new();
    for idx in 0..64u8 {
        if let Some(p) = pos.board().piece_at(to_square(idx)) {
            out.push((idx, p));
        }
    }
    out
}

/// Build `n` distinct recall questions for `fen`: roughly half "what is on X"
/// (occasionally an empty square) and half "where is the <colour> <piece>".
pub fn recall_questions(fen: &str, n: usize, rng: &mut Rng) -> Vec<RecallQuestion> {
    let Some(pos) = parse_fen(fen) else {
        return Vec::new();
    };
    let pieces = occupied(&pos);
    if pieces.is_empty() {
        return Vec::new();
    }
    // Colour/role combos that exist; prefer non-pawns for "where is".
    let mut combos: Vec<(Color, Role)> = Vec::new();
    for (_, p) in &pieces {
        let c = (p.color, p.role);
        if !combos.contains(&c) {
            combos.push(c);
        }
    }
    let non_pawn: Vec<(Color, Role)> = combos
        .iter()
        .copied()
        .filter(|(_, r)| *r != Role::Pawn)
        .collect();
    let where_pool = if non_pawn.is_empty() {
        combos
    } else {
        non_pawn
    };

    let mut questions: Vec<RecallQuestion> = Vec::new();
    let mut guard = 0;
    while questions.len() < n && guard < 400 {
        guard += 1;
        let want_where = questions.len() % 2 == 1;
        let q = if want_where {
            let (color, role) = where_pool[rng.below(where_pool.len())];
            let squares: Vec<u8> = pieces
                .iter()
                .filter(|(_, p)| p.color == color && p.role == role)
                .map(|(i, _)| *i)
                .collect();
            RecallQuestion::WhereIs {
                color,
                role,
                squares,
            }
        } else if rng.below(5) == 0 {
            // An empty square now and then keeps "what is on X" honest.
            let sq = rng.below(64) as u8;
            let piece = pos.board().piece_at(to_square(sq)).map(piece_code);
            RecallQuestion::WhatIsOn { square: sq, piece }
        } else {
            let (idx, p) = pieces[rng.below(pieces.len())];
            RecallQuestion::WhatIsOn {
                square: idx,
                piece: Some(piece_code(p)),
            }
        };
        let dup = questions.iter().any(|e| match (e, &q) {
            (
                RecallQuestion::WhatIsOn { square: a, .. },
                RecallQuestion::WhatIsOn { square: b, .. },
            ) => a == b,
            (
                RecallQuestion::WhereIs {
                    color: c1,
                    role: r1,
                    ..
                },
                RecallQuestion::WhereIs {
                    color: c2,
                    role: r2,
                    ..
                },
            ) => c1 == c2 && r1 == r2,
            _ => false,
        });
        if !dup {
            questions.push(q);
        }
    }
    questions
}

/// A "follow the moves" question: always answered by clicking a square.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowQuestion {
    pub text: String,
    pub answer: u8,
}

#[derive(Debug, Clone)]
pub struct FollowTask {
    pub start_fen: String,
    pub final_fen: String,
    pub moves_san: Vec<String>,
    pub questions: Vec<FollowQuestion>,
}

impl FollowTask {
    /// "1. e4 e5 2. Nf3" style text for the shown moves (numbering follows the start position).
    pub fn moves_text(&self) -> String {
        let (mut num, mut white) = match parse_fen(&self.start_fen) {
            Some(p) => (u32::from(p.fullmoves()), p.turn() == Color::White),
            None => (1, true),
        };
        let mut out = String::new();
        for (i, san) in self.moves_san.iter().enumerate() {
            if white {
                out.push_str(&format!("{num}. {san} "));
            } else if i == 0 {
                out.push_str(&format!("{num}... {san} "));
            } else {
                out.push_str(&format!("{san} "));
            }
            if !white {
                num += 1;
            }
            white = !white;
        }
        out.trim_end().to_string()
    }
}

#[derive(Debug, Clone, Copy)]
struct Tracked {
    origin: u8,
    cur: Option<u8>,
    piece: Piece,
    moved: bool,
    promoted: bool,
}

fn track_start(pos: &Chess) -> Vec<Tracked> {
    occupied(pos)
        .into_iter()
        .map(|(i, p)| Tracked {
            origin: i,
            cur: Some(i),
            piece: p,
            moved: false,
            promoted: false,
        })
        .collect()
}

fn kill_at(tracked: &mut [Tracked], sq: u8) {
    for t in tracked.iter_mut() {
        if t.cur == Some(sq) {
            t.cur = None;
        }
    }
}

fn relocate(tracked: &mut [Tracked], from: u8, to: u8, promo: bool) {
    for t in tracked.iter_mut() {
        if t.cur == Some(from) {
            t.cur = Some(to);
            t.moved = true;
            t.promoted |= promo;
        }
    }
}

fn apply_tracking(tracked: &mut [Tracked], m: &Move, mover: Color) {
    match m {
        Move::Normal {
            from,
            to,
            promotion,
            ..
        } => {
            let (f, t) = (from_square(*from), from_square(*to));
            kill_at(tracked, t);
            relocate(tracked, f, t, promotion.is_some());
        }
        Move::EnPassant { from, to } => {
            let (f, t) = (from_square(*from), from_square(*to));
            // The captured pawn sits on the destination file, origin rank.
            kill_at(tracked, (f / 8) * 8 + t % 8);
            relocate(tracked, f, t, false);
        }
        Move::Castle { king, rook } => {
            if let Some(side) = m.castling_side() {
                relocate(
                    tracked,
                    from_square(*king),
                    from_square(side.king_to(mover)),
                    false,
                );
                relocate(
                    tracked,
                    from_square(*rook),
                    from_square(side.rook_to(mover)),
                    false,
                );
            }
        }
        Move::Put { .. } => {}
    }
}

/// Destination square of a move as the player sees it (king square when castling).
fn landing_square(m: &Move, mover: Color) -> u8 {
    match m {
        Move::Castle { .. } => m
            .castling_side()
            .map(|s| from_square(s.king_to(mover)))
            .unwrap_or(0),
        _ => from_square(m.to()),
    }
}

/// Generate a "follow the moves" task: `n_moves` (2..=6) random legal moves from
/// `fen`, with questions about where moved pieces ended up and where the last
/// move landed. Returns `None` if no usable line was found.
pub fn follow_task(fen: &str, n_moves: usize, rng: &mut Rng) -> Option<FollowTask> {
    let n = n_moves.clamp(FOLLOW_MIN_MOVES, FOLLOW_MAX_MOVES);
    let start = parse_fen(fen)?;
    'attempt: for _ in 0..40 {
        let mut pos = start.clone();
        let mut tracked = track_start(&pos);
        let mut sans = Vec::new();
        let mut last: Option<(String, u8, Piece)> = None;
        for _ in 0..n {
            let legal = pos.legal_moves();
            if legal.is_empty() {
                continue 'attempt;
            }
            // Mild bias toward real moves: avoid shuffling the king when others exist.
            let non_king: Vec<Move> = legal
                .iter()
                .filter(|m| m.role() != Role::King)
                .cloned()
                .collect();
            let m = if non_king.is_empty() || rng.below(6) == 0 {
                legal[rng.below(legal.len())].clone()
            } else {
                non_king[rng.below(non_king.len())].clone()
            };
            let mover = pos.turn();
            let san = San::from_move(&pos, &m).to_string();
            let piece = Piece {
                color: mover,
                role: m.role(),
            };
            last = Some((san.clone(), landing_square(&m, mover), piece));
            apply_tracking(&mut tracked, &m, mover);
            pos.play_unchecked(&m);
            sans.push(san);
        }
        let (last_san, last_to, last_piece) = last?;
        let mut cands: Vec<Tracked> = tracked
            .iter()
            .filter(|t| t.moved && !t.promoted && t.cur.is_some())
            .copied()
            .collect();
        if cands.is_empty() {
            continue;
        }
        let mut questions = Vec::new();
        let want = if n >= 4 { 2 } else { 1 };
        for _ in 0..want {
            if cands.is_empty() {
                break;
            }
            let t = cands.remove(rng.below(cands.len()));
            questions.push(FollowQuestion {
                text: format!(
                    "Where is the {} {} that started on {}?",
                    color_word(t.piece.color),
                    role_word(t.piece.role),
                    square_name(t.origin)
                ),
                answer: t.cur.unwrap_or(0),
            });
        }
        questions.push(FollowQuestion {
            text: format!(
                "Which square did the last move ({last_san}, {} {}) land on?",
                color_word(last_piece.color),
                role_word(last_piece.role)
            ),
            answer: last_to,
        });
        let final_fen = Fen::from_position(pos, EnPassantMode::Legal).to_string();
        return Some(FollowTask {
            start_fen: fen.to_string(),
            final_fen,
            moves_san: sans,
            questions,
        });
    }
    None
}

/// Variant key for recall runs (`5s_puzzle`, `10s_repertoire`).
pub fn recall_variant(secs: u32, source: &str) -> String {
    format!("{secs}s_{source}")
}

/// Variant key for follow runs (`4moves`).
pub fn follow_variant(moves: usize) -> String {
    format!("{moves}moves")
}

pub fn question_run_details(correct: u32, total: u32, extra: &str) -> String {
    json!({
        "correct": correct,
        "total": total,
        "accuracy_pct": accuracy_pct(correct, total),
        "info": extra,
    })
    .to_string()
}

// ------------------------------------------------------------------ labels

/// "3:05" style clock text.
pub fn format_clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub fn mode_label(mode: &str) -> &'static str {
    match mode {
        "rush" => "Puzzle Rush",
        "streak" => "Puzzle Streak",
        "coords" => "Coordinates",
        "recall" => "Recall",
        "follow" => "Follow the moves",
        _ => "Drill",
    }
}

/// Human label for a saved (mode, variant), e.g. `("coords", "find_white")` -> "Find, White".
pub fn variant_label(mode: &str, variant: &str) -> String {
    let title = |s: &str| {
        let mut c = s.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    };
    match mode {
        "rush" => RushMode::from_key(variant)
            .map(|m| m.label().to_string())
            .unwrap_or_else(|| variant.to_string()),
        "streak" => "Streak".to_string(),
        "coords" => match variant.split_once('_') {
            Some((kind, side)) => format!("{}, {}", title(kind), title(side)),
            None => variant.to_string(),
        },
        "recall" => match variant.split_once('_') {
            Some((secs, src)) => format!("{secs}, {}", title(src)),
            None => variant.to_string(),
        },
        "follow" => variant
            .strip_suffix("moves")
            .map(|n| format!("{n} moves"))
            .unwrap_or_else(|| variant.to_string()),
        _ => variant.to_string(),
    }
}

/// Short right-hand detail for a run row: date plus an accuracy / time hint.
pub fn run_detail(mode: &str, details_json: &str, started_at: &str) -> String {
    let date = started_at.get(..10).unwrap_or(started_at);
    let v: serde_json::Value = serde_json::from_str(details_json).unwrap_or_default();
    let extra = match mode {
        "rush" => v["strikes"].as_u64().map(|s| format!("{s} strikes")),
        "coords" | "recall" | "follow" => v["accuracy_pct"].as_u64().map(|a| format!("{a}%")),
        "streak" => v["duration_secs"].as_u64().map(|d| format_clock(d as u32)),
        _ => None,
    };
    match extra {
        Some(e) => format!("{e}  {date}"),
        None => date.to_string(),
    }
}

/// One-line title for a saved run in the "last 10 runs" list.
pub fn run_title(mode: &str, variant: &str, score: i64, details_json: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(details_json).unwrap_or_default();
    let label = variant_label(mode, variant);
    match mode {
        "recall" | "follow" => {
            let total = v["total"].as_u64().unwrap_or(0);
            format!("{}: {label}  {score}/{total}", mode_label(mode))
        }
        "rush" => format!("{label}  {score} solved"),
        "streak" => format!("Streak  {score}"),
        _ => format!("{label}  {score}"),
    }
}

/// Local timestamp for `drill_runs.started_at`.
pub fn now_stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    #[test]
    fn square_names_round_trip() {
        assert_eq!(square_name(0), "a8");
        assert_eq!(square_name(7), "h8");
        assert_eq!(square_name(56), "a1");
        assert_eq!(square_name(63), "h1");
        for i in 0..64u8 {
            assert_eq!(square_index(&square_name(i)), Some(i));
            assert_eq!(from_square(to_square(i)), i);
        }
        assert_eq!(square_index("i9"), None);
        assert_eq!(to_square(60), Square::E1);
    }

    #[test]
    fn rush_ladder_starts_600_below_and_rises_every_two_solves() {
        assert_eq!(rush_start_rating(1500), 900);
        assert_eq!(rush_start_rating(800), 400);
        assert_eq!(rush_target_rating(900, 0), 900);
        assert_eq!(rush_target_rating(900, 1), 900);
        assert_eq!(rush_target_rating(900, 2), 900 + RUSH_STEP);
        assert_eq!(rush_target_rating(900, 5), 900 + 2 * RUSH_STEP);
        assert_eq!(rush_target_rating(2900, 100), 3000);
    }

    #[test]
    fn rush_ends_on_third_strike_and_keeps_misses() {
        let mut run = RushRun::new(RushMode::Timed3, 1500);
        run.record_solve();
        assert!(!run.record_strike("a", 900));
        assert!(!run.record_strike("b", 910));
        assert!(run.record_strike("c", 920));
        assert_eq!(run.score(), 1);
        assert_eq!(run.misses.len(), 3);
        assert_eq!(run.misses[1].puzzle_id, "b");
        let v: serde_json::Value = serde_json::from_str(&run.details_json(42)).unwrap();
        assert_eq!(v["strikes"], 3);
        assert_eq!(v["misses"][0]["id"], "a");
    }

    #[test]
    fn rush_modes_have_expected_clocks() {
        assert_eq!(RushMode::Timed3.time_limit_secs(), Some(180));
        assert_eq!(RushMode::Timed5.time_limit_secs(), Some(300));
        assert_eq!(RushMode::Survival.time_limit_secs(), None);
        for m in [RushMode::Timed3, RushMode::Timed5, RushMode::Survival] {
            assert_eq!(RushMode::from_key(m.key()), Some(m));
        }
    }

    #[test]
    fn streak_rises_each_solve_and_allows_one_skip() {
        let mut s = StreakRun::new(1500);
        assert_eq!(s.target_rating(), 1200);
        s.record_solve();
        s.record_solve();
        assert_eq!(s.target_rating(), 1200 + 2 * STREAK_STEP);
        assert!(s.skip());
        assert!(!s.skip());
        assert_eq!(s.target_rating(), 1200 + 2 * STREAK_STEP);
        assert_eq!(s.score(), 2);
    }

    #[test]
    fn coord_choices_are_four_distinct_and_contain_answer() {
        let mut rng = Rng::new(7);
        for _ in 0..200 {
            let ans = rng.below(64) as u8;
            let c = coord_choices(&mut rng, ans);
            assert_eq!(c.len(), 4);
            assert!(c.contains(&square_name(ans)));
            let mut d = c.clone();
            d.sort();
            d.dedup();
            assert_eq!(d.len(), 4);
        }
    }

    #[test]
    fn random_square_avoids_previous_and_orientation_modes() {
        let mut rng = Rng::new(3);
        for _ in 0..100 {
            assert_ne!(random_square(&mut rng, Some(12)), 12);
        }
        assert!(!Orientation::White.flipped(&mut rng));
        assert!(Orientation::Black.flipped(&mut rng));
        let flips: Vec<bool> = (0..64)
            .map(|_| Orientation::Random.flipped(&mut rng))
            .collect();
        assert!(flips.iter().any(|f| *f) && flips.iter().any(|f| !*f));
        assert_eq!(coords_variant(true, Orientation::Random), "name_random");
    }

    #[test]
    fn coords_round_scoring() {
        let mut r = CoordsRound::default();
        r.answer(true);
        r.answer(true);
        r.answer(false);
        assert_eq!(r.score(), 2);
        assert_eq!(r.accuracy_pct(), 67);
        assert_eq!(CoordsRound::default().accuracy_pct(), 0);
    }

    #[test]
    fn recall_questions_are_correct_and_distinct() {
        let mut rng = Rng::new(11);
        let qs = recall_questions(START, RECALL_QUESTIONS, &mut rng);
        assert_eq!(qs.len(), RECALL_QUESTIONS);
        let pos = parse_fen(START).unwrap();
        for q in &qs {
            match q {
                RecallQuestion::WhatIsOn { square, piece } => {
                    let truth = pos.board().piece_at(to_square(*square)).map(piece_code);
                    assert_eq!(*piece, truth);
                    assert!(q.check_piece(truth));
                    assert!(!q.wants_square());
                }
                RecallQuestion::WhereIs {
                    color,
                    role,
                    squares,
                } => {
                    assert!(!squares.is_empty());
                    for s in squares {
                        let p = pos.board().piece_at(to_square(*s)).unwrap();
                        assert_eq!((p.color, p.role), (*color, *role));
                        assert!(q.check_square(*s));
                    }
                    assert!(!q.check_square(28)); // e5 is empty at the start
                    assert!(q.wants_square());
                }
            }
        }
        assert!(qs.iter().any(RecallQuestion::wants_square));
        assert!(qs.iter().any(|q| !q.wants_square()));
        assert!(recall_questions("garbage", 5, &mut rng).is_empty());
    }

    #[test]
    fn recall_question_texts() {
        let q = RecallQuestion::WhatIsOn {
            square: square_index("e4").unwrap(),
            piece: None,
        };
        assert_eq!(q.text(), "What is on e4?");
        assert_eq!(q.answer_text(), "an empty square");
        assert!(q.check_piece(None));
        assert!(!q.check_piece(Some('P')));
        let w = RecallQuestion::WhereIs {
            color: Color::White,
            role: Role::Queen,
            squares: vec![59],
        };
        assert_eq!(w.text(), "Where is the white queen?");
        assert_eq!(w.answer_text(), "d1");
    }

    #[test]
    fn follow_task_answers_match_replayed_position() {
        for seed in 0..30u64 {
            let mut rng = Rng::new(seed);
            let n = 2 + (seed as usize % 5);
            let task = follow_task(START, n, &mut rng).expect("task");
            assert_eq!(task.moves_san.len(), n);
            assert!(!task.questions.is_empty());
            // Replay the SAN and compare against the stored final FEN.
            let mut pos = parse_fen(START).unwrap();
            for san in &task.moves_san {
                let m = san.parse::<San>().unwrap().to_move(&pos).unwrap();
                pos.play_unchecked(&m);
            }
            let fen = Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string();
            assert_eq!(fen, task.final_fen);
            // Every answer square must be occupied in the final position.
            for q in &task.questions {
                assert!(
                    pos.board().piece_at(to_square(q.answer)).is_some(),
                    "seed {seed}: {} -> {}",
                    q.text,
                    square_name(q.answer)
                );
            }
            let last = task.questions.last().unwrap();
            assert!(last.text.contains(task.moves_san.last().unwrap()));
        }
    }

    #[test]
    fn follow_tracking_handles_castling_capture_and_en_passant() {
        let fen = "r3k2r/pppp1ppp/8/3Pp3/8/8/PPP1PPPP/R3K2R w KQkq e6 0 1";
        let pos = parse_fen(fen).unwrap();
        let castle = pos
            .legal_moves()
            .into_iter()
            .find(|m| {
                matches!(m, Move::Castle { .. })
                    && m.castling_side().map(|s| s.is_king_side()) == Some(true)
            })
            .unwrap();
        let mut tracked = track_start(&pos);
        apply_tracking(&mut tracked, &castle, Color::White);
        let at = |t: &[Tracked], name: &str| {
            t.iter()
                .find(|x| x.origin == square_index(name).unwrap())
                .unwrap()
                .cur
        };
        assert_eq!(at(&tracked, "e1"), square_index("g1"));
        assert_eq!(at(&tracked, "h1"), square_index("f1"));

        let ep = pos
            .legal_moves()
            .into_iter()
            .find(|m| matches!(m, Move::EnPassant { .. }))
            .unwrap();
        let mut tracked2 = track_start(&pos);
        apply_tracking(&mut tracked2, &ep, Color::White);
        assert_eq!(at(&tracked2, "e5"), None);
        assert_eq!(at(&tracked2, "d5"), square_index("e6"));
    }

    #[test]
    fn follow_moves_text_numbers_correctly() {
        let task = FollowTask {
            start_fen: START.to_string(),
            final_fen: String::new(),
            moves_san: vec!["e4".into(), "e5".into(), "Nf3".into()],
            questions: vec![],
        };
        assert_eq!(task.moves_text(), "1. e4 e5 2. Nf3");
        let black = FollowTask {
            start_fen: "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1".into(),
            final_fen: String::new(),
            moves_san: vec!["c5".into(), "Nf3".into()],
            questions: vec![],
        };
        assert_eq!(black.moves_text(), "1... c5 2. Nf3");
    }

    #[test]
    fn labels_and_details_read_well() {
        assert_eq!(variant_label("rush", "3min"), "3 minutes");
        assert_eq!(variant_label("coords", "find_white"), "Find, White");
        assert_eq!(variant_label("recall", "5s_puzzle"), "5s, Puzzle");
        assert_eq!(variant_label("follow", "4moves"), "4 moves");
        assert_eq!(format_clock(185), "3:05");
        assert_eq!(
            run_detail("coords", r#"{"accuracy_pct":90}"#, "2026-02-03 10:00:00"),
            "90%  2026-02-03"
        );
        assert_eq!(
            run_detail("rush", "not json", "2026-02-03 10:00:00"),
            "2026-02-03"
        );
        assert_eq!(now_stamp().len(), 19);
        assert_eq!(
            run_title("recall", "5s_puzzle", 4, r#"{"total":5}"#),
            "Recall: 5s, Puzzle  4/5"
        );
        assert_eq!(run_title("rush", "3min", 9, "{}"), "3 minutes  9 solved");
    }

    #[test]
    fn follow_task_rejects_bad_fen_and_clamps_moves() {
        let mut rng = Rng::new(1);
        assert!(follow_task("nope", 3, &mut rng).is_none());
        let t = follow_task(START, 99, &mut rng).unwrap();
        assert_eq!(t.moves_san.len(), FOLLOW_MAX_MOVES);
    }
}
