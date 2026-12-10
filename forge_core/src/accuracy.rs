/// Convert a side-to-move centipawn evaluation to Lichess/Chess.com expected
/// win percentage in `[0.0, 100.0]`.
pub fn win_percent(cp_stm: i32) -> f32 {
    let c = f64::from(cp_stm.clamp(-10_000, 10_000));
    let wp = 50.0 + 50.0 * (2.0 / (1.0 + (-0.00368208 * c).exp()) - 1.0);
    wp.clamp(0.0, 100.0) as f32
}

/// Non-negative expected win-percentage drop from best move to played move.
pub fn win_percent_loss(best_cp_stm: i32, played_cp_stm: i32) -> f32 {
    (win_percent(best_cp_stm) - win_percent(played_cp_stm)).max(0.0)
}

/// Lichess/Chess.com per-move accuracy from expected win-percentage loss.
/// Returns a value in `[0.0, 100.0]`.
pub fn move_accuracy_from_win_loss(win_loss: f32) -> f32 {
    let raw = 103.1668 * (-0.04354 * win_loss.max(0.0)).exp() - 3.1669;
    raw.clamp(0.0, 100.0)
}

/// Per-move accuracy from side-to-move centipawn evaluations `(best_cp, played_cp)`.
pub fn move_accuracy_from_evals(best_cp_stm: i32, played_cp_stm: i32) -> f32 {
    move_accuracy_from_win_loss(win_percent_loss(best_cp_stm, played_cp_stm))
}

/// Fallback accuracy curve from average centipawn loss (for legacy ACPL callers).
/// Returns `[0.0, 100.0]`.
pub fn accuracy_from_acpl(avg_centipawn_loss: f32) -> f32 {
    let clamped = avg_centipawn_loss.max(0.0);
    (100.0 * (-0.0085 * clamped).exp()).clamp(0.0, 100.0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct GameAccuracy {
    pub overall: Option<f32>,
    pub opening: Option<f32>,
    pub middlegame: Option<f32>,
    pub endgame: Option<f32>,
}

/// One analysed (non-book) move. Centipawns are from the **mover's** point of view:
/// `best_cp` is the evaluation of the engine's best move (the position before the
/// move), `played_cp` the evaluation after the move actually played.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvalMove {
    pub ply: u32,
    pub white: bool,
    pub best_cp: i32,
    pub played_cp: i32,
}

/// Lichess win percentage: evaluations are capped at +-1000 cp, so a mate score
/// counts like a decisive advantage instead of dominating the average.
fn lichess_win(cp: i32) -> f64 {
    let c = f64::from(cp.clamp(-1000, 1000));
    50.0 + 50.0 * (2.0 / (1.0 + (-0.00368208 * c).exp()) - 1.0)
}

/// Lichess per-move accuracy from the mover's win% before and after the move,
/// including Lichess's +1 "imperfect analysis" bonus.
fn lichess_move_accuracy(before: f64, after: f64) -> f64 {
    if after >= before {
        return 100.0;
    }
    let raw = 103.166_810_071_164_9 * (-0.043_544_153_867_539_51 * (before - after)).exp()
        - 3.166_924_740_191_411;
    (raw + 1.0).clamp(0.0, 100.0)
}

fn std_dev(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    let n = xs.len() as f64;
    let mean = xs.iter().sum::<f64>() / n;
    (xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt()
}

/// Lichess volatility weights: for each move, the standard deviation of White's win%
/// over a window around it (window = moves/10, clamped 2..=8), clamped to 0.5..=12.
/// Moves in sharp positions count more than moves in quiet or decided ones.
fn volatility_weights(moves: &[EvalMove]) -> Vec<f64> {
    let seq: Vec<f64> = moves
        .iter()
        .map(|m| {
            let w = lichess_win(m.best_cp);
            if m.white {
                w
            } else {
                100.0 - w
            }
        })
        .collect();
    let n = seq.len();
    let window = (n / 10).clamp(2, 8);
    (0..n)
        .map(|i| {
            let start = i.saturating_sub(window - 2).min(n.saturating_sub(window));
            let end = (start + window).min(n);
            std_dev(&seq[start..end]).clamp(0.5, 12.0)
        })
        .collect()
}

/// Lichess game accuracy: the mean of the volatility-weighted mean and the harmonic
/// mean of the per-move accuracies. The harmonic mean makes one blunder cost more
/// than a plain average would.
fn weighted_harmonic(accs: &[(f64, f64)]) -> Option<f64> {
    if accs.is_empty() {
        return None;
    }
    let wsum: f64 = accs.iter().map(|a| a.1).sum();
    let weighted = accs.iter().map(|(a, w)| a * w).sum::<f64>() / wsum;
    let harmonic = accs.len() as f64 / accs.iter().map(|(a, _)| 1.0 / a.max(1.0)).sum::<f64>();
    Some((weighted + harmonic) / 2.0)
}

/// `(ply, accuracy, weight, mover win% before, mover win% after)` for every move of
/// `white`'s side.
/// Weights are computed over the whole game, as Lichess does.
fn side_move_scores(moves: &[EvalMove], white: bool) -> Vec<(u32, f64, f64, f64, f64)> {
    let weights = volatility_weights(moves);
    moves
        .iter()
        .zip(weights)
        .filter(|(m, _)| m.white == white)
        .map(|(m, w)| {
            let before = lichess_win(m.best_cp);
            let after = lichess_win(m.played_cp);
            (
                m.ply,
                lichess_move_accuracy(before, after),
                w,
                before,
                after,
            )
        })
        .collect()
}

fn phase_map(
    position_fens: &[(u32, &str)],
) -> std::collections::HashMap<u32, crate::phase::GamePhase> {
    let fens: Vec<&str> = position_fens.iter().map(|(_, fen)| *fen).collect();
    crate::phase::phases_for_game(&fens)
        .into_iter()
        .enumerate()
        .filter_map(|(index, phase)| position_fens.get(index).map(|(ply, _)| (*ply, phase)))
        .collect()
}

/// Per-phase Lichess-style accuracy for one side. `moves` holds analysed moves of
/// both sides and `position_fens` holds each chronological pre-move position. Phases
/// with no analysed move of that side return `None`.
pub fn side_game_accuracy(
    moves: &[EvalMove],
    position_fens: &[(u32, &str)],
    white: bool,
) -> GameAccuracy {
    use crate::phase::GamePhase;
    let scores = side_move_scores(moves, white);
    let phase_by_ply = phase_map(position_fens);
    let for_phase = |wanted| -> Option<f32> {
        let accs: Vec<(f64, f64)> = scores
            .iter()
            .filter(|s| phase_by_ply.get(&s.0) == Some(&wanted))
            .map(|s| (s.1, s.2))
            .collect();
        weighted_harmonic(&accs).map(|v| v as f32)
    };
    GameAccuracy {
        overall: weighted_harmonic(&scores.iter().map(|s| (s.1, s.2)).collect::<Vec<_>>())
            .map(|v| v as f32),
        opening: for_phase(GamePhase::Opening),
        middlegame: for_phase(GamePhase::Middlegame),
        endgame: for_phase(GamePhase::Endgame),
    }
}

/// Realistic Chess.com/Lichess-calibrated Elo estimate from accuracy percentage
/// (`[0.0, 100.0]`), rounded to the nearest 50 Elo in `100..=2700`.
///
/// Uses a nonlinear piecewise curve so low/mid-accuracy games (~55–75%) map to
/// realistic amateur ratings rather than inflated master estimates:
/// - 55% -> ~700, 65% -> ~950, 72% -> ~1150, 78% -> ~1400,
/// - 84% -> ~1700, 89% -> ~2000, 94% -> ~2300, 98% -> ~2550, 100% -> 2700.
pub fn estimated_elo_from_accuracy(accuracy: f32) -> i32 {
    const ANCHORS: [(f32, f32); 12] = [
        (0.0, 100.0),
        (30.0, 350.0),
        (45.0, 550.0),
        (55.0, 700.0),
        (65.0, 950.0),
        (72.0, 1150.0),
        (78.0, 1400.0),
        (84.0, 1700.0),
        (89.0, 2000.0),
        (94.0, 2300.0),
        (98.0, 2550.0),
        (100.0, 2700.0),
    ];
    let acc = accuracy.clamp(0.0, 100.0);
    let mut raw = 2700.0f32;
    for pair in ANCHORS.windows(2) {
        if let [(x0, y0), (x1, y1)] = *pair {
            if acc <= x1 {
                let t = if (x1 - x0).abs() < f32::EPSILON {
                    0.0
                } else {
                    (acc - x0) / (x1 - x0)
                };
                raw = y0 + t * (y1 - y0);
                break;
            }
        }
    }
    let clamped = raw.clamp(100.0, 2700.0);
    ((clamped / 50.0).round() * 50.0) as i32
}

/// Rebuild [`EvalMove`]s from stored positions. Each item is
/// `(ply, white_moved, eval_cp_after_white_pov, centipawn_loss)`; positions without an
/// evaluation or a loss (book or unanalysed moves) are skipped.
pub fn eval_moves_from_stored(
    rows: impl IntoIterator<Item = (u32, bool, Option<i32>, Option<i32>)>,
) -> Vec<EvalMove> {
    rows.into_iter()
        .filter_map(|(ply, white, eval_after_white, loss)| {
            let (played_white_pov, loss) = (eval_after_white?, loss?.max(0));
            let played_cp = if white {
                played_white_pov
            } else {
                played_white_pov.saturating_neg()
            };
            Some(EvalMove {
                ply,
                white,
                best_cp: played_cp.saturating_add(loss),
                played_cp,
            })
        })
        .collect()
}

/// Median of the ratings, if any.
pub fn median_rating(mut ratings: Vec<i32>) -> Option<i32> {
    if ratings.is_empty() {
        return None;
    }
    ratings.sort_unstable();
    Some(ratings[ratings.len() / 2])
}

/// A rough playing-strength estimate for one side of one game.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PerformanceEstimate {
    pub elo: i32,
    /// Moves played while the game was still undecided (the only ones that count).
    pub contested_moves: u32,
}

impl PerformanceEstimate {
    /// Below this many contested moves the estimate leans mostly on the prior.
    pub const CONFIDENT_MOVES: u32 = 15;
    pub fn low_confidence(&self) -> bool {
        self.contested_moves < Self::CONFIDENT_MOVES
    }
}

/// Fewer contested moves than this: no estimate at all.
pub const MIN_CONTESTED_MOVES: u32 = 5;
/// How many contested moves the prior rating is worth.
const PRIOR_WEIGHT: f64 = 12.0;
/// Used when nothing is known about the player.
const DEFAULT_PRIOR: i32 = 1500;

/// Estimate one side's playing strength from a single game.
///
/// Accuracy alone overrates the winner of a one-sided game: once a side is clearly
/// winning (or lost), almost every move keeps the win chance where it is, so it scores
/// ~100%. Only **contested** moves count here: the mover's win chance before the move
/// was between 10% and 90%, or the move itself threw away 10% or more (a blunder from
/// a won position still counts). Their Lichess-style accuracy is mapped to Elo and then shrunk
/// toward `prior` (the player's known rating, e.g. from the PGN or synced games) in
/// proportion to how few contested moves there were. Returns `None` with fewer than
/// [`MIN_CONTESTED_MOVES`] contested moves.
pub fn estimate_performance(
    moves: &[EvalMove],
    white: bool,
    prior: Option<i32>,
) -> Option<PerformanceEstimate> {
    let contested: Vec<(f64, f64)> = side_move_scores(moves, white)
        .into_iter()
        .filter(|s| (10.0..=90.0).contains(&s.3) || s.3 - s.4 >= 10.0)
        .map(|s| (s.1, s.2))
        .collect();
    let n = contested.len() as u32;
    if n < MIN_CONTESTED_MOVES {
        return None;
    }
    let acc = weighted_harmonic(&contested)? as f32;
    let raw = f64::from(estimated_elo_from_accuracy(acc));
    let prior = f64::from(prior.unwrap_or(DEFAULT_PRIOR).clamp(100, 2800));
    let blended = (f64::from(n) * raw + PRIOR_WEIGHT * prior) / (f64::from(n) + PRIOR_WEIGHT);
    let elo = ((blended.clamp(100.0, 2800.0) / 50.0).round() * 50.0) as i32;
    Some(PerformanceEstimate {
        elo,
        contested_moves: n,
    })
}

/// Cap individual centipawn loss before averaging so a single mate swing
/// doesn't completely flatten a 40-move game's accuracy to 0%.
const MAX_CAPPED_LOSS: f32 = 1000.0;

/// Compute per-phase accuracy from stored (ply, FEN-before-move, loss) rows.
/// Rows with None loss (unanalyzed) are excluded from averages. Phases with no
/// analyzed moves return `None` rather than a synthetic score.
pub fn compute_game_accuracy(moves: &[(u32, &str, Option<i32>)]) -> GameAccuracy {
    let phases = phase_map(
        &moves
            .iter()
            .map(|(ply, fen, _)| (*ply, *fen))
            .collect::<Vec<_>>(),
    );
    let phase_acpl = |wanted: crate::phase::GamePhase| -> Option<f32> {
        let losses: Vec<f32> = moves
            .iter()
            .filter_map(|(ply, _, loss)| {
                (phases.get(ply) == Some(&wanted))
                    .then_some(*loss)
                    .flatten()
                    .map(|v| (v.max(0) as f32).min(MAX_CAPPED_LOSS))
            })
            .collect();
        if losses.is_empty() {
            return None;
        }
        Some(accuracy_from_acpl(
            losses.iter().sum::<f32>() / losses.len() as f32,
        ))
    };

    let all_losses: Vec<f32> = moves
        .iter()
        .filter_map(|(_, _, l)| l.map(|v| (v.max(0) as f32).min(MAX_CAPPED_LOSS)))
        .collect();

    let overall = if all_losses.is_empty() {
        None
    } else {
        Some(accuracy_from_acpl(
            all_losses.iter().sum::<f32>() / all_losses.len() as f32,
        ))
    };

    GameAccuracy {
        overall,
        opening: phase_acpl(crate::phase::GamePhase::Opening),
        middlegame: phase_acpl(crate::phase::GamePhase::Middlegame),
        endgame: phase_acpl(crate::phase::GamePhase::Endgame),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perfect_game_is_100_percent() {
        assert!((accuracy_from_acpl(0.0) - 100.0).abs() < 0.01);
        assert!((move_accuracy_from_evals(150, 150) - 100.0).abs() < 0.01);
    }

    #[test]
    fn high_loss_is_low_accuracy() {
        assert!(accuracy_from_acpl(200.0) < 20.0);
        assert!(accuracy_from_acpl(20.0) > 80.0);
        assert!(accuracy_from_acpl(40.0) > 65.0);
        assert!(accuracy_from_acpl(80.0) > 45.0);
    }

    #[test]
    fn winning_position_cp_fluctuation_keeps_high_accuracy() {
        // +1050 -> +870 is a 180cp fluctuation while completely winning;
        // win probability barely changes (~98% -> ~96%), so accuracy must stay >= 85%.
        let acc = move_accuracy_from_evals(1050, 870);
        assert!(
            acc >= 85.0,
            "expected >= 85% accuracy for +1050 -> +870, got {acc}"
        );

        let mv = |ply, best_cp, played_cp| EvalMove {
            ply,
            white: true,
            best_cp,
            played_cp,
        };
        let game = side_game_accuracy(
            &[
                mv(1, 30, 30),
                mv(3, 1050, 870),
                mv(35, 1100, 950),
                mv(75, 9950, 9950),
            ],
            &[
                (
                    1,
                    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
                ),
                (
                    3,
                    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 2",
                ),
                (
                    35,
                    "r1bq1rk1/ppp2ppp/2n2n2/2bp4/2B1p3/2NP1N2/PPP2PPP/R1BQ1RK1 w - - 0 18",
                ),
                (75, "8/8/8/8/8/4k3/4P3/4K3 w - - 0 38"),
            ],
            true,
        );
        assert!(game.overall.unwrap() >= 90.0);
        assert!(game.opening.unwrap() >= 90.0);
        assert!(game.middlegame.unwrap() >= 90.0);
        assert!((game.endgame.unwrap() - 100.0).abs() < 0.01);
    }

    #[test]
    fn blunder_in_equal_position_drops_accuracy_sharply() {
        // +50 -> -350 drops win probability heavily (~55% -> ~22%, ~33% win loss).
        let acc = move_accuracy_from_evals(50, -350);
        assert!(acc < 30.0, "expected < 30% for blunder, got {acc}");
    }

    #[test]
    fn phase_accuracy_excludes_unanalyzed_and_unplayed_phases() {
        let moves = vec![
            (
                1,
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
                Some(10),
            ),
            (
                2,
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR b KQkq - 0 1",
                Some(5),
            ),
            (
                3,
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 2",
                None,
            ),
        ];
        let acc = compute_game_accuracy(&moves);
        assert!(acc.overall.unwrap() > 0.0);
        assert!(acc.opening.is_some());
        assert!(acc.middlegame.is_none());
        assert!(acc.endgame.is_none());

        let eval_moves = [EvalMove {
            ply: 1,
            white: true,
            best_cp: 20,
            played_cp: 15,
        }];
        let endgame_moves = [EvalMove {
            ply: 2,
            white: true,
            best_cp: 200,
            played_cp: 100,
        }];
        let endgame_acc = side_game_accuracy(
            &endgame_moves,
            &[
                (
                    1,
                    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
                ),
                (2, "8/8/8/8/8/4k3/4P3/4K3 w - - 0 11"),
            ],
            true,
        );
        assert!(endgame_acc.opening.is_none());
        assert!(endgame_acc.endgame.is_some());

        let eval_acc = side_game_accuracy(
            &eval_moves,
            &[(
                1,
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            )],
            true,
        );
        assert!(eval_acc.overall.unwrap() > 95.0);
        assert!(eval_acc.opening.is_some());
        assert!(eval_acc.middlegame.is_none());
        assert!(eval_acc.endgame.is_none());
    }

    #[test]
    fn empty_game_returns_none_instead_of_fake_100() {
        let acc = compute_game_accuracy(&[]);
        assert!(acc.overall.is_none());
        assert!(acc.opening.is_none());
        assert!(acc.middlegame.is_none());
        assert!(acc.endgame.is_none());

        let eval_acc = side_game_accuracy(&[], &[], true);
        assert!(eval_acc.overall.is_none());
        assert!(eval_acc.opening.is_none());
        assert!(eval_acc.middlegame.is_none());
        assert!(eval_acc.endgame.is_none());
    }

    fn alternating(evals: &[(i32, i32)]) -> Vec<EvalMove> {
        evals
            .iter()
            .enumerate()
            .map(|(i, &(best_cp, played_cp))| EvalMove {
                ply: i as u32 + 1,
                white: i % 2 == 0,
                best_cp,
                played_cp,
            })
            .collect()
    }

    #[test]
    fn side_accuracy_splits_white_and_black() {
        // White plays accurately; Black loses 300cp twice.
        let moves = alternating(&[(100, 100), (0, -300), (300, 300), (-300, -600)]);
        let wa = side_game_accuracy(&moves, &[], true)
            .overall
            .expect("white");
        let ba = side_game_accuracy(&moves, &[], false)
            .overall
            .expect("black");
        assert!((wa - 100.0).abs() < 0.01);
        assert!(ba < 45.0, "expected low black accuracy, got {ba}");
    }

    #[test]
    fn one_blunder_costs_more_than_a_plain_average() {
        // 19 perfect moves and one blunder from +50 to -400.
        let mut evals = vec![(30, 30); 39];
        evals.push((50, -400));
        let moves = alternating(&evals);
        let acc = side_game_accuracy(&moves, &[], false).overall.unwrap();
        let plain = (19.0 * 100.0 + move_accuracy_from_evals(50, -400)) / 20.0;
        assert!(
            acc < plain - 5.0,
            "weighted+harmonic {acc} vs plain {plain}"
        );
    }

    #[test]
    fn crushing_a_weak_opponent_is_not_a_master_performance() {
        // Opponent hangs a piece on move 4; after that every move is "perfect"
        // for White because the game is already decided.
        let mut evals = vec![(30, 20), (20, 10), (20, 20), (10, -500)];
        for _ in 0..30 {
            evals.push((700, 700));
            evals.push((-700, -800));
        }
        let moves = alternating(&evals);
        assert!(side_game_accuracy(&moves, &[], true).overall.unwrap() > 90.0);
        // Too few contested moves: no estimate rather than "2400".
        assert_eq!(estimate_performance(&moves, true, Some(1500)), None);
    }

    #[test]
    fn throwing_away_a_won_game_counts_as_contested() {
        // White is winning (+700) for 6 moves and blunders into -700 each time.
        let mut evals = Vec::new();
        for _ in 0..6 {
            evals.push((700, -700));
            evals.push((700, 700));
        }
        let moves = alternating(&evals);
        let est = estimate_performance(&moves, true, Some(1500)).expect("estimate");
        assert_eq!(est.contested_moves, 6);
        assert!(
            est.elo < 1500,
            "blunders must pull the estimate down, got {}",
            est.elo
        );
    }

    #[test]
    fn performance_leans_on_prior_when_few_contested_moves() {
        // 8 good contested moves each side, then a long decided ending.
        let mut evals = vec![(20, 15); 16];
        for _ in 0..20 {
            evals.push((900, 900));
            evals.push((-900, -900));
        }
        let moves = alternating(&evals);
        let est = estimate_performance(&moves, true, Some(1500)).expect("estimate");
        assert_eq!(est.contested_moves, 8);
        assert!(est.low_confidence());
        assert!(
            (1500..=2000).contains(&est.elo),
            "8 accurate moves should move a 1500 prior only part way, got {}",
            est.elo
        );
        assert_eq!(est.elo % 50, 0);
        // A long, sloppy but contested game lands near its own accuracy, not the prior.
        let mut sloppy = Vec::new();
        for _ in 0..40 {
            sloppy.push((40, -20));
            sloppy.push((20, -40));
        }
        let moves = alternating(&sloppy);
        let est = estimate_performance(&moves, true, Some(2000)).expect("estimate");
        assert!(!est.low_confidence());
        assert!(
            est.elo < 2000,
            "sloppy play should pull below the prior, got {}",
            est.elo
        );
    }

    #[test]
    fn estimated_elo_curve_is_monotonic_and_realistic() {
        let samples = [
            0.0, 35.0, 50.0, 60.0, 70.0, 75.0, 80.0, 85.0, 90.0, 95.0, 100.0,
        ];
        let elos: Vec<i32> = samples
            .iter()
            .map(|&a| estimated_elo_from_accuracy(a))
            .collect();
        for pair in elos.windows(2) {
            if let [a, b] = *pair {
                assert!(a <= b, "elo curve must be non-decreasing: {a} <= {b}");
            }
        }
        assert!(estimated_elo_from_accuracy(50.0) <= 700);
        assert!((800..=1000).contains(&estimated_elo_from_accuracy(65.0)));
        assert!((1200..=1400).contains(&estimated_elo_from_accuracy(75.0)));
        assert!((1450..=1600).contains(&estimated_elo_from_accuracy(80.0)));
        assert!((2000..=2150).contains(&estimated_elo_from_accuracy(90.0)));
        assert!(estimated_elo_from_accuracy(98.0) >= 2500);
    }

    #[test]
    fn stored_rows_convert_to_mover_pov() {
        // White plays e4 (+30 after, lost 5); Black replies and loses 40 (-70 White POV after).
        let moves = eval_moves_from_stored([
            (1, true, Some(30), Some(5)),
            (2, false, Some(70), Some(40)),
            (3, true, None, None),
        ]);
        assert_eq!(moves.len(), 2);
        assert_eq!((moves[0].best_cp, moves[0].played_cp), (35, 30));
        assert_eq!((moves[1].best_cp, moves[1].played_cp), (-30, -70));
        assert_eq!(median_rating(vec![1500, 1000, 1480]), Some(1480));
        assert_eq!(median_rating(vec![]), None);
    }
}
