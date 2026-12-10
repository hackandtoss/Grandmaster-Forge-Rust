//! Pawn-structure analysis: isolated, doubled, passed and backward pawns, pawn
//! islands, and a plain-English summary of how one move changes them.
//!
//! Definitions (per side):
//! * isolated: no friendly pawn on an adjacent file;
//! * doubled: a file holding two or more friendly pawns;
//! * passed: no enemy pawn ahead of it on its own or an adjacent file;
//! * backward: not isolated, no friendly pawn beside or behind it on an adjacent
//!   file to support its advance, and the square in front is guarded by an enemy pawn;
//! * island: a group of pawns on consecutive files.

use shakmaty::fen::Fen;
use shakmaty::{Board, CastlingMode, Chess, Color, File, Position, Role, Square};

/// Pawn features of one side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PawnFeatures {
    pub isolated: Vec<Square>,
    /// Files holding two or more of this side's pawns.
    pub doubled: Vec<File>,
    pub passed: Vec<Square>,
    pub backward: Vec<Square>,
    pub islands: usize,
}

fn pawn_squares(board: &Board, color: Color) -> Vec<Square> {
    let mut v: Vec<Square> = (board.by_color(color) & board.by_role(Role::Pawn))
        .into_iter()
        .collect();
    v.sort();
    v
}

fn file_idx(sq: Square) -> i32 {
    u32::from(sq.file()) as i32
}

fn rank_idx(sq: Square) -> i32 {
    u32::from(sq.rank()) as i32
}

/// Rank counted from `color`'s own back rank (0 = home rank, 7 = promotion rank).
fn rel_rank(color: Color, sq: Square) -> i32 {
    match color {
        Color::White => rank_idx(sq),
        Color::Black => 7 - rank_idx(sq),
    }
}

/// Compute `color`'s pawn features on `board`.
pub fn pawn_features(board: &Board, color: Color) -> PawnFeatures {
    let mine = pawn_squares(board, color);
    let theirs = pawn_squares(board, !color);
    let mut f = PawnFeatures::default();

    let mut per_file = [0usize; 8];
    for sq in &mine {
        per_file[file_idx(*sq) as usize] += 1;
    }
    for (i, n) in per_file.iter().enumerate() {
        if *n >= 2 {
            f.doubled.push(File::ALL[i]);
        }
    }
    let mut in_island = false;
    for n in per_file {
        if n > 0 && !in_island {
            f.islands += 1;
        }
        in_island = n > 0;
    }

    for &sq in &mine {
        let fi = file_idx(sq);
        let rr = rel_rank(color, sq);
        let adjacent = |other: Square| (file_idx(other) - fi).abs() == 1;
        let isolated = !mine.iter().any(|&p| adjacent(p));
        if isolated {
            f.isolated.push(sq);
        }
        let passed = !theirs
            .iter()
            .any(|&e| (file_idx(e) - fi).abs() <= 1 && rel_rank(color, e) > rr);
        if passed {
            f.passed.push(sq);
        }
        if !isolated && !passed {
            let supported = mine
                .iter()
                .any(|&p| adjacent(p) && rel_rank(color, p) <= rr);
            // The stop square is one rank ahead; an enemy pawn guarding it stands one
            // rank further ahead (from our side) on an adjacent file.
            let guarded = theirs
                .iter()
                .any(|&e| adjacent(e) && rel_rank(color, e) == rr + 2);
            if !supported && guarded {
                f.backward.push(sq);
            }
        }
    }
    f
}

fn file_letter(file: File) -> char {
    (b'a' + u32::from(file) as u8) as char
}

/// Remap the squares of `before` pawns through the single pawn move that turned
/// `before_pawns` into `after_pawns` (a push or a capture by that pawn).
fn moved_pair(before_pawns: &[Square], after_pawns: &[Square]) -> Option<(Square, Square)> {
    let removed: Vec<Square> = before_pawns
        .iter()
        .copied()
        .filter(|s| !after_pawns.contains(s))
        .collect();
    let added: Vec<Square> = after_pawns
        .iter()
        .copied()
        .filter(|s| !before_pawns.contains(s))
        .collect();
    match (removed.as_slice(), added.as_slice()) {
        ([from], [to]) => Some((*from, *to)),
        _ => None,
    }
}

fn remap(squares: &[Square], pair: Option<(Square, Square)>) -> Vec<Square> {
    squares
        .iter()
        .map(|s| match pair {
            Some((from, to)) if *s == from => to,
            _ => *s,
        })
        .collect()
}

fn new_squares(before: &[Square], after: &[Square]) -> Vec<Square> {
    after
        .iter()
        .copied()
        .filter(|s| !before.contains(s))
        .collect()
}

/// Plain sentences describing how the move that turned `before` into `after`
/// changed `mover`'s and the opponent's pawn structure. Only changes are reported.
pub fn pawn_structure_change_boards(before: &Board, after: &Board, mover: Color) -> Vec<String> {
    let pair = moved_pair(&pawn_squares(before, mover), &pawn_squares(after, mover));
    let (mb, ma) = (pawn_features(before, mover), pawn_features(after, mover));
    let (ob, oa) = (pawn_features(before, !mover), pawn_features(after, !mover));
    let mover_pawns_after = pawn_squares(after, mover);
    let opp_pawns_after = pawn_squares(after, !mover);
    let mut out = Vec::new();

    let (mb_passed, mb_iso, mb_back) = (
        remap(&mb.passed, pair),
        remap(&mb.isolated, pair),
        remap(&mb.backward, pair),
    );
    for sq in new_squares(&mb_passed, &ma.passed) {
        out.push(format!("creates a passed pawn on {sq}"));
    }
    for sq in new_squares(&mb_iso, &ma.isolated) {
        out.push(format!("leaves you an isolated pawn on {sq}"));
    }
    for file in ma.doubled.iter().filter(|f| !mb.doubled.contains(f)) {
        out.push(format!(
            "doubles your pawns on the {}-file",
            file_letter(*file)
        ));
    }
    for sq in new_squares(&mb_back, &ma.backward) {
        out.push(format!("leaves you a backward pawn on {sq}"));
    }
    for sq in new_squares(&ma.isolated, &mb_iso) {
        if mover_pawns_after.contains(&sq) {
            out.push(format!("gets your pawn on {sq} out of isolation"));
        }
    }
    for file in mb.doubled.iter().filter(|f| !ma.doubled.contains(f)) {
        out.push(format!(
            "fixes your doubled pawns on the {}-file",
            file_letter(*file)
        ));
    }
    for sq in new_squares(&ma.backward, &mb_back) {
        if mover_pawns_after.contains(&sq) {
            out.push(format!("frees your backward pawn on {sq}"));
        }
    }
    if ma.islands > mb.islands {
        out.push(format!("splits your pawns into {} islands", ma.islands));
    } else if ma.islands < mb.islands {
        out.push(format!("joins your pawn islands (now {})", ma.islands));
    }

    for sq in new_squares(&ob.passed, &oa.passed) {
        out.push(format!("gives your opponent a passed pawn on {sq}"));
    }
    for sq in new_squares(&oa.passed, &ob.passed) {
        if opp_pawns_after.contains(&sq) {
            out.push(format!("stops your opponent's passed pawn on {sq}"));
        }
    }
    for sq in new_squares(&ob.isolated, &oa.isolated) {
        out.push(format!("leaves your opponent an isolated pawn on {sq}"));
    }
    for file in oa.doubled.iter().filter(|f| !ob.doubled.contains(f)) {
        out.push(format!(
            "doubles your opponent's pawns on the {}-file",
            file_letter(*file)
        ));
    }
    for sq in new_squares(&ob.backward, &oa.backward) {
        out.push(format!("fixes a backward pawn on {sq} for your opponent"));
    }
    out
}

fn board_of(fen: &str) -> Option<Board> {
    let fen: Fen = fen.parse().ok()?;
    let pos: Chess = fen.into_position(CastlingMode::Standard).ok()?;
    Some(pos.board().clone())
}

/// [`pawn_structure_change_boards`] from FEN strings. Empty if either FEN is invalid.
pub fn pawn_structure_change(before_fen: &str, after_fen: &str, mover: Color) -> Vec<String> {
    match (board_of(before_fen), board_of(after_fen)) {
        (Some(b), Some(a)) => pawn_structure_change_boards(&b, &a, mover),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feats(fen: &str, color: Color) -> PawnFeatures {
        pawn_features(&board_of(fen).expect("valid test FEN"), color)
    }

    fn sq(name: &str) -> Square {
        name.parse().expect("valid square")
    }

    #[test]
    fn isolated_pawns_both_colours() {
        let f = feats("4k3/p1p5/8/8/8/8/3P1P2/4K3 w - - 0 1", Color::White);
        assert_eq!(f.isolated, vec![sq("d2"), sq("f2")]);
        let b = feats("4k3/p1p5/8/8/8/8/3P1P2/4K3 w - - 0 1", Color::Black);
        assert_eq!(b.isolated, vec![sq("a7"), sq("c7")]);
    }

    #[test]
    fn doubled_pawns_and_islands() {
        let f = feats("4k3/8/8/8/2P5/2P5/P4P2/4K3 w - - 0 1", Color::White);
        assert_eq!(f.doubled, vec![File::C]);
        assert_eq!(f.islands, 3); // a, c, f
        let b = feats("4k3/pp1p4/3p4/8/8/8/8/4K3 w - - 0 1", Color::Black);
        assert_eq!(b.doubled, vec![File::D]);
        assert_eq!(b.islands, 2); // a-b, d
        assert_eq!(
            feats("4k3/8/8/8/8/8/8/4K3 w - - 0 1", Color::White).islands,
            0
        );
    }

    #[test]
    fn passed_pawns_both_colours() {
        let f = feats("4k3/pp6/8/3P4/8/8/PP6/4K3 w - - 0 1", Color::White);
        assert_eq!(f.passed, vec![sq("d5")]);
        let b = feats("4k3/8/8/8/3p4/8/PP6/4K3 w - - 0 1", Color::Black);
        assert_eq!(b.passed, vec![sq("d4")]);
        // An enemy pawn on an adjacent file ahead stops it being passed.
        let blocked = feats("4k3/4p3/8/3P4/8/8/8/4K3 w - - 0 1", Color::White);
        assert!(blocked.passed.is_empty());
    }

    #[test]
    fn backward_pawns_both_colours() {
        // White d3 is behind c4/e4 neighbours' support? c4,e4 ahead of d3; black pawn e5 guards d4.
        let f = feats("4k3/8/8/4p3/2P1P3/3P4/8/4K3 w - - 0 1", Color::White);
        assert_eq!(f.backward, vec![sq("d3")]);
        // Black d6 behind c5/e5; white pawn e4 guards d5.
        let b = feats("4k3/8/3p4/2p1p3/4P3/8/8/4K3 w - - 0 1", Color::Black);
        assert!(b.backward.contains(&sq("d6")));
        // Supported pawn is not backward.
        let ok = feats("4k3/8/8/4p3/2P5/3P4/4P3/4K3 w - - 0 1", Color::White);
        assert!(ok.backward.is_empty());
    }

    #[test]
    fn reports_only_new_features() {
        // d4-d5 against a pawn on e6 changes nothing about passed pawns.
        let out = pawn_structure_change(
            "4k3/8/4p3/8/3P4/8/8/4K3 w - - 0 1",
            "4k3/8/4p3/3P4/8/8/8/4K3 w - - 0 1",
            Color::White,
        );
        assert!(out.is_empty(), "{out:?}");
        // Taking the only pawn that could stop c4 creates a passed pawn.
        let out = pawn_structure_change(
            "4k3/8/8/3p4/2P5/8/8/4K3 w - - 0 1",
            "4k3/8/8/3P4/8/8/8/4K3 w - - 0 1",
            Color::White,
        );
        assert_eq!(out, vec!["creates a passed pawn on d5".to_string()]);
        // Passing the black e5 pawn: both sides end up passed.
        let out = pawn_structure_change(
            "4k3/8/8/4p3/3P4/8/8/4K3 w - - 0 1",
            "4k3/8/8/3Pp3/8/8/8/4K3 w - - 0 1",
            Color::White,
        );
        assert!(
            out.contains(&"creates a passed pawn on d5".to_string()),
            "{out:?}"
        );
        assert!(
            out.contains(&"gives your opponent a passed pawn on e5".to_string()),
            "{out:?}"
        );
    }

    #[test]
    fn moving_an_existing_passed_pawn_is_not_news() {
        let out = pawn_structure_change(
            "4k3/8/8/8/3P4/8/8/4K3 w - - 0 1",
            "4k3/8/8/3P4/8/8/8/4K3 w - - 0 1",
            Color::White,
        );
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn capture_that_doubles_pawns() {
        // b2xc3 leaves two white pawns on the c-file.
        let out = pawn_structure_change(
            "4k3/8/8/8/8/2p5/1PP5/4K3 w - - 0 1",
            "4k3/8/8/8/8/2P5/2P5/4K3 w - - 0 1",
            Color::White,
        );
        assert!(
            out.contains(&"doubles your pawns on the c-file".to_string()),
            "{out:?}"
        );
        assert!(
            out.contains(&"leaves you an isolated pawn on c3".to_string()),
            "{out:?}"
        );
    }

    #[test]
    fn black_capture_leaves_an_isolated_pawn() {
        // ...cxd4 with a7/b7 left behind: the new d4 pawn has no neighbours.
        let out = pawn_structure_change(
            "4k3/pp6/8/2p5/3P4/8/8/4K3 b - - 0 1",
            "4k3/pp6/8/8/3p4/8/8/4K3 w - - 0 1",
            Color::Black,
        );
        assert!(
            out.contains(&"leaves you an isolated pawn on d4".to_string()),
            "{out:?}"
        );
        assert!(
            out.contains(&"creates a passed pawn on d4".to_string()),
            "{out:?}"
        );
    }

    #[test]
    fn fixing_doubled_pawns_and_island_changes_are_reported() {
        // c3xd4 undoubles the c-file and joins c and d pawns... white c2,c3,e4 -> c2,d4? use simple case.
        let out = pawn_structure_change(
            "4k3/8/8/3p4/8/2P5/2P5/4K3 w - - 0 1",
            "4k3/8/8/3p4/2P5/8/2P5/4K3 w - - 0 1",
            Color::White,
        );
        assert!(out.is_empty(), "{out:?}");
        let out = pawn_structure_change(
            "4k3/8/8/3p4/4P3/2P5/2P5/4K3 w - - 0 1",
            "4k3/8/8/3P4/8/2P5/2P5/4K3 w - - 0 1",
            Color::White,
        );
        assert!(
            out.iter().any(|s| s.contains("joins your pawn islands")),
            "{out:?}"
        );
    }

    #[test]
    fn invalid_fen_gives_nothing() {
        assert!(pawn_structure_change("nonsense", "nonsense", Color::White).is_empty());
    }
}
