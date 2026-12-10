//! Mistake patterns: k-means clustering of the user's own mistakes from game reviews.
//!
//! Each mistake becomes four numbers: how far into the game it was, how much material
//! was on the board, its shared material/development phase, how the game stood before
//! the move (from the user's side), and how much the move lost. Clusters use the shared
//! phase for naming. Features are standardised and k-means runs for k = 2..=5 from a
//! fixed seed, and the k with the best silhouette score wins. Each cluster is named from
//! its average position ("Blunders in the endgame when you're ahead") and described by
//! its most common tactical theme and piece.

/// One mistake by the user, as read from a reviewed game.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MistakeSample {
    pub game_id: String,
    pub ply: i64,
    pub move_number: f64,
    /// Material on the board, both sides (pawn 1, minor 3, rook 5, queen 9; 78 at the start).
    pub material: f64,
    pub phase: crate::phase::GamePhase,
    /// Eval before the move from the user's side, in centipawns.
    pub eval_before: f64,
    /// Centipawns the move lost (capped at [`LOSS_CAP`]: a missed mate is not "50 pawns").
    pub loss: f64,
    pub theme: String,
    /// Piece moved: 'P', 'N', 'B', 'R', 'Q', 'K'.
    pub piece: char,
}

/// A group of similar mistakes.
#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    pub name: String,
    pub detail: String,
    pub count: usize,
    /// Fraction of all mistakes analysed.
    pub share: f64,
    pub avg_loss: f64,
    /// A representative mistake (closest to the cluster centre): (game id, ply).
    pub example: (String, i64),
}

/// Fewer mistakes than this and the clusters would mean nothing.
pub const MIN_SAMPLES: usize = 12;

/// Largest loss counted for one move, in centipawns (a queen and a bit).
pub const LOSS_CAP: f64 = 1000.0;

/// Material count from the board part of a FEN.
pub fn fen_material(fen: &str) -> f64 {
    fen.split(' ')
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            'p' => 1.0,
            'n' | 'b' => 3.0,
            'r' => 5.0,
            'q' => 9.0,
            _ => 0.0,
        })
        .sum()
}

/// The piece standing on the UCI move's from-square ('P', 'N', …), or '?'.
pub fn moved_piece(fen: &str, uci: &str) -> char {
    let b = uci.as_bytes();
    if b.len() < 2 || !(b'a'..=b'h').contains(&b[0]) || !(b'1'..=b'8').contains(&b[1]) {
        return '?';
    }
    let file = usize::from(b[0] - b'a');
    let rank = usize::from(b[1] - b'1');
    let board = fen.split(' ').next().unwrap_or("");
    let Some(row) = board.split('/').nth(7 - rank) else {
        return '?';
    };
    let mut f = 0;
    for c in row.chars() {
        if let Some(d) = c.to_digit(10) {
            f += d as usize;
        } else {
            if f == file {
                return c.to_ascii_uppercase();
            }
            f += 1;
        }
        if f > file {
            break;
        }
    }
    '?'
}

fn features(s: &MistakeSample) -> [f64; 4] {
    [
        s.move_number.min(60.0),
        s.material,
        (s.eval_before / 400.0).tanh(),
        (1.0 + s.loss.clamp(0.0, LOSS_CAP)).ln(),
    ]
}

/// (name, detail, average loss) for a group of mistakes, from all of its members.
fn describe_group(samples: &[MistakeSample], idx: &[usize]) -> (String, String, f64) {
    let avg = |f: fn(&MistakeSample) -> f64| {
        idx.iter().map(|&i| f(&samples[i])).sum::<f64>() / idx.len() as f64
    };
    let mv = avg(|s| s.move_number);
    // The phase most of the group's mistakes were made in: one endgame mistake must
    // not rename a group of middlegame mistakes.
    let phase = most_common(idx.iter().filter_map(|&i| samples.get(i)).map(|s| s.phase))
        .map(|(phase, _)| phase)
        .unwrap_or_else(|| crate::phase::phase_from_material(avg(|s| s.material)));
    let ev = avg(|s| s.eval_before);
    let loss = avg(|s| s.loss.clamp(0.0, LOSS_CAP));
    let name = pattern_name(phase, ev, loss);
    let theme = most_common(
        idx.iter()
            .map(|&i| theme_words(&samples[i].theme))
            .filter(|t| !t.is_empty() && t != "unclear"),
    );
    let piece = most_common(idx.iter().map(|&i| samples[i].piece).filter(|p| *p != '?'));
    let mut bits = Vec::new();
    if let Some((t, cnt)) = theme {
        bits.push(format!("most often {t} ({cnt} of {})", idx.len()));
    }
    if let Some((p, cnt)) = piece {
        if cnt * 3 >= idx.len() {
            bits.push(format!("usually a {} move", piece_name(p)));
        }
    }
    bits.push(format!("around move {:.0}", mv));
    (name, bits.join(" · "), loss)
}

/// A clustering: (silhouette score, label per point, centres).
type Clustering = (f64, Vec<usize>, Vec<[f64; 4]>);

/// Small deterministic generator so the same games always give the same patterns.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn dist2(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
}

/// k-means++ start, then Lloyd iterations. Returns (labels, centres, inertia).
fn kmeans(points: &[[f64; 4]], k: usize, rng: &mut Rng) -> (Vec<usize>, Vec<[f64; 4]>, f64) {
    let mut centres = vec![points[(rng.next() * points.len() as f64) as usize % points.len()]];
    while centres.len() < k {
        let d: Vec<f64> = points
            .iter()
            .map(|p| centres.iter().map(|c| dist2(p, c)).fold(f64::MAX, f64::min))
            .collect();
        let total: f64 = d.iter().sum();
        let mut pick = rng.next() * total;
        let mut idx = points.len() - 1;
        for (i, w) in d.iter().enumerate() {
            if pick < *w {
                idx = i;
                break;
            }
            pick -= w;
        }
        centres.push(points[idx]);
    }
    let mut labels = vec![0; points.len()];
    for _ in 0..100 {
        let mut changed = false;
        for (i, p) in points.iter().enumerate() {
            let best = (0..k)
                .min_by(|&a, &b| dist2(p, &centres[a]).total_cmp(&dist2(p, &centres[b])))
                .unwrap_or(0);
            if labels[i] != best {
                labels[i] = best;
                changed = true;
            }
        }
        for (c, centre) in centres.iter_mut().enumerate() {
            let members: Vec<&[f64; 4]> = points
                .iter()
                .zip(&labels)
                .filter(|(_, l)| **l == c)
                .map(|(p, _)| p)
                .collect();
            if members.is_empty() {
                continue;
            }
            for (j, v) in centre.iter_mut().enumerate() {
                *v = members.iter().map(|m| m[j]).sum::<f64>() / members.len() as f64;
            }
        }
        if !changed {
            break;
        }
    }
    let inertia = points
        .iter()
        .zip(&labels)
        .map(|(p, l)| dist2(p, &centres[*l]))
        .sum();
    (labels, centres, inertia)
}

/// Mean silhouette: how much closer each point is to its own cluster than the next one.
fn silhouette(points: &[[f64; 4]], labels: &[usize], k: usize) -> f64 {
    let n = points.len();
    let mut total = 0.0;
    for i in 0..n {
        let mut sum = vec![0.0; k];
        let mut cnt = vec![0usize; k];
        for j in 0..n {
            if i != j {
                sum[labels[j]] += dist2(&points[i], &points[j]).sqrt();
                cnt[labels[j]] += 1;
            }
        }
        let own = labels[i];
        if cnt[own] == 0 {
            continue;
        }
        let a = sum[own] / cnt[own] as f64;
        let b = (0..k)
            .filter(|&c| c != own && cnt[c] > 0)
            .map(|c| sum[c] / cnt[c] as f64)
            .fold(f64::MAX, f64::min);
        if b < f64::MAX {
            total += (b - a) / a.max(b).max(1e-9);
        }
    }
    total / n as f64
}

fn theme_words(theme: &str) -> String {
    let mut out = String::new();
    for (i, c) in theme.trim().chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push(' ');
        }
        out.push(c.to_ascii_lowercase());
    }
    out.replace(['_', '-'], " ")
}

fn piece_name(p: char) -> &'static str {
    match p {
        'P' => "pawn",
        'N' => "knight",
        'B' => "bishop",
        'R' => "rook",
        'Q' => "queen",
        'K' => "king",
        _ => "piece",
    }
}

fn most_common<T: Clone + PartialEq>(items: impl Iterator<Item = T>) -> Option<(T, usize)> {
    let mut counts: Vec<(T, usize)> = Vec::new();
    for it in items {
        match counts.iter_mut().find(|(x, _)| *x == it) {
            Some((_, n)) => *n += 1,
            None => counts.push((it, 1)),
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n)
}

/// Name for a group from its average phase, eval and loss; wording is stable.
pub fn pattern_name(phase: crate::phase::GamePhase, eval_before: f64, loss: f64) -> String {
    let severity = if loss >= 300.0 {
        "Blunders"
    } else {
        "Mistakes"
    };
    let phase = match phase {
        crate::phase::GamePhase::Opening => "the opening",
        crate::phase::GamePhase::Middlegame => "the middlegame",
        crate::phase::GamePhase::Endgame => "the endgame",
    };
    let context = if eval_before >= 150.0 {
        "when you're ahead"
    } else if eval_before <= -150.0 {
        "when you're behind"
    } else {
        "in level positions"
    };
    format!("{severity} in {phase} {context}")
}

/// Groups the mistakes into patterns, largest first. Empty with fewer than
/// [`MIN_SAMPLES`] mistakes.
pub fn find_patterns(samples: &[MistakeSample]) -> Vec<Pattern> {
    let n = samples.len();
    if n < MIN_SAMPLES {
        return Vec::new();
    }
    let raw: Vec<[f64; 4]> = samples.iter().map(features).collect();
    let mut mean = [0.0; 4];
    let mut sd = [0.0; 4];
    for j in 0..4 {
        mean[j] = raw.iter().map(|r| r[j]).sum::<f64>() / n as f64;
        sd[j] = (raw.iter().map(|r| (r[j] - mean[j]).powi(2)).sum::<f64>() / n as f64)
            .sqrt()
            .max(1e-9);
    }
    let pts: Vec<[f64; 4]> = raw
        .iter()
        .map(|r| std::array::from_fn(|j| (r[j] - mean[j]) / sd[j]))
        .collect();

    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let max_k = 5.min(n / 6).max(2);
    let mut best: Option<Clustering> = None;
    for k in 2..=max_k {
        // Several starts; keep the tightest.
        let (labels, centres, _) = (0..6)
            .map(|_| kmeans(&pts, k, &mut rng))
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .expect("at least one start");
        let score = silhouette(&pts, &labels, k);
        if best.as_ref().is_none_or(|b| score > b.0) {
            best = Some((score, labels, centres));
        }
    }
    let Some((_, labels, centres)) = best else {
        return Vec::new();
    };

    // Name each cluster; clusters with the same name are one pattern to the reader,
    // so merge their members before describing them.
    let mut members: Vec<(String, Vec<usize>)> = Vec::new();
    for c in 0..centres.len() {
        let idx: Vec<usize> = (0..n).filter(|&i| labels[i] == c).collect();
        if idx.is_empty() {
            continue;
        }
        let name = describe_group(samples, &idx).0;
        match members.iter_mut().find(|(m, _)| *m == name) {
            Some((_, all)) => all.extend(idx),
            None => members.push((name, idx)),
        }
    }

    let mut groups: Vec<Pattern> = Vec::new();
    for (_, idx) in &members {
        let (name, detail, loss) = describe_group(samples, idx);
        // The example is the member nearest the middle of the whole merged group.
        let mut centre = [0.0; 4];
        for &i in idx {
            for (c, v) in centre.iter_mut().zip(pts[i]) {
                *c += v / idx.len() as f64;
            }
        }
        let example = idx
            .iter()
            .min_by(|&&a, &&b| dist2(&pts[a], &centre).total_cmp(&dist2(&pts[b], &centre)))
            .map(|&i| (samples[i].game_id.clone(), samples[i].ply))
            .unwrap_or_default();
        groups.push(Pattern {
            name,
            detail,
            count: idx.len(),
            share: 0.0,
            avg_loss: loss,
            example,
        });
    }
    for g in &mut groups {
        g.share = g.count as f64 / n as f64;
    }
    groups.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(
        mv: f64,
        material: f64,
        eval: f64,
        loss: f64,
        theme: &str,
        piece: char,
    ) -> MistakeSample {
        MistakeSample {
            game_id: format!("g{mv}"),
            ply: (mv * 2.0) as i64,
            move_number: mv,
            material,
            phase: crate::phase::phase_from_material(material),
            eval_before: eval,
            loss,
            theme: theme.into(),
            piece,
        }
    }

    #[test]
    fn reads_material_and_moved_piece_from_fen() {
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        assert_eq!(fen_material(start), 78.0);
        assert_eq!(moved_piece(start, "g1f3"), 'N');
        assert_eq!(moved_piece(start, "e7e5"), 'P');
        assert_eq!(moved_piece(start, "d1d3"), 'Q');
        assert_eq!(moved_piece(start, "e4e5"), '?');
        assert_eq!(moved_piece("8/8/8/8/8/8/8/4K3 w - - 0 1", "e1e2"), 'K');
    }

    #[test]
    fn group_is_named_after_its_most_common_phase() {
        use crate::phase::GamePhase;
        let mut s: Vec<MistakeSample> = (0..3)
            .map(|i| sample(20.0 + f64::from(i), 50.0, 0.0, 150.0, "fork", 'N'))
            .collect();
        for x in &mut s {
            x.phase = GamePhase::Middlegame;
        }
        let mut late = sample(40.0, 10.0, 0.0, 150.0, "fork", 'N');
        late.phase = GamePhase::Endgame;
        s.push(late);
        let (name, _, _) = describe_group(&s, &[0, 1, 2, 3]);
        assert_eq!(name, "Mistakes in the middlegame in level positions");
    }

    #[test]
    fn names_describe_the_average_position() {
        assert_eq!(
            pattern_name(crate::phase::GamePhase::Endgame, 400.0, 600.0),
            "Blunders in the endgame when you're ahead"
        );
        assert_eq!(
            pattern_name(crate::phase::GamePhase::Opening, 0.0, 150.0),
            "Mistakes in the opening in level positions"
        );
    }

    #[test]
    fn separates_two_clear_groups() {
        let mut s = Vec::new();
        for i in 0..10 {
            let j = f64::from(i);
            // Opening mistakes in level positions.
            s.push(sample(
                6.0 + j * 0.3,
                74.0,
                10.0 * j,
                120.0 + j,
                "hangingPiece",
                'N',
            ));
            // Endgame blunders while winning.
            s.push(sample(
                48.0 + j,
                14.0,
                500.0 + 10.0 * j,
                900.0 + j,
                "fork",
                'K',
            ));
        }
        let p = find_patterns(&s);
        assert_eq!(p.len(), 2);
        let names: Vec<&str> = p.iter().map(|g| g.name.as_str()).collect();
        assert!(names.contains(&"Blunders in the endgame when you're ahead"));
        assert!(names.contains(&"Mistakes in the opening in level positions"));
        assert_eq!(p[0].count + p[1].count, 20);
        let endgame = p.iter().find(|g| g.name.contains("endgame")).unwrap();
        assert!(endgame.detail.starts_with("most often fork (10 of 10)"));
        assert!(endgame.detail.contains("usually a king move"));
        // Same input, same answer.
        assert_eq!(find_patterns(&s), p);
    }

    #[test]
    fn merged_groups_are_described_as_a_whole() {
        // Two separable clusters whose material summaries both classify as endgames.
        let mut s = Vec::new();
        for i in 0..12 {
            let j = f64::from(i);
            s.push(sample(38.0 + j * 0.2, 8.0, 400.0, 350.0 + j, "fork", 'N'));
        }
        for i in 0..6 {
            let j = f64::from(i);
            s.push(sample(75.0 + j, 8.0, 900.0, 990.0, "pin", 'Q'));
        }
        let p = find_patterns(&s);
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0].count, 18);
        assert!(
            p[0].detail.starts_with("most often fork (12 of 18)"),
            "{}",
            p[0].detail
        );
        assert!(s.iter().any(|m| (m.game_id.clone(), m.ply) == p[0].example));
    }

    #[test]
    fn too_few_mistakes_give_no_patterns() {
        let s = vec![sample(10.0, 60.0, 0.0, 300.0, "fork", 'Q'); MIN_SAMPLES - 1];
        assert!(find_patterns(&s).is_empty());
    }
}
