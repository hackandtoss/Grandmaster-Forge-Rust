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
    pub opening: Option<f32>,    // plies 1–30 (moves 1–15)
    pub middlegame: Option<f32>, // plies 31–70
    pub endgame: Option<f32>,    // plies 71+
}

/// Compute per-phase accuracy from `(ply, Option<(best_cp_stm, played_cp_stm)>)` pairs
/// by averaging win-probability move accuracy across each phase.
/// Plies with `None` are excluded; phases with zero analyzed plies return `None`.
pub fn compute_game_accuracy_from_evals(moves: &[(u32, Option<(i32, i32)>)]) -> GameAccuracy {
    let phase_acc = |range: std::ops::RangeInclusive<u32>| -> Option<f32> {
        let scores: Vec<f32> = moves
            .iter()
            .filter_map(|(ply, pair)| {
                range
                    .contains(ply)
                    .then_some(*pair)
                    .flatten()
                    .map(|(best_cp, played_cp)| move_accuracy_from_evals(best_cp, played_cp))
            })
            .collect();
        if scores.is_empty() {
            return None;
        }
        Some(scores.iter().sum::<f32>() / scores.len() as f32)
    };

    let all_scores: Vec<f32> = moves
        .iter()
        .filter_map(|(_, pair)| {
            pair.map(|(best_cp, played_cp)| move_accuracy_from_evals(best_cp, played_cp))
        })
        .collect();

    let overall = if all_scores.is_empty() {
        None
    } else {
        Some(all_scores.iter().sum::<f32>() / all_scores.len() as f32)
    };

    GameAccuracy {
        overall,
        opening: phase_acc(1..=30),
        middlegame: phase_acc(31..=70),
        endgame: phase_acc(71..=u32::MAX),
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

/// Split a game's move evaluations by color and compute both White's and Black's
/// Chess.com-style win-probability accuracy and estimated Elo.
///
/// * `eval_pairs_white_pov[i]` is `Some((best_cp_white, played_cp_white))` for ply `i`,
///   both from **White's** point of view (or `None` if unanalyzed).
/// * `white_side_flags[i]` is `true` when ply `i` was played by White.
///
/// Returns `(white_accuracy, white_elo, black_accuracy, black_elo)`.
pub fn compute_side_accuracy_and_elo(
    eval_pairs_white_pov: &[Option<(i32, i32)>],
    white_side_flags: &[bool],
) -> (Option<f32>, Option<i32>, Option<f32>, Option<i32>) {
    let mut white_scores: Vec<f32> = Vec::new();
    let mut black_scores: Vec<f32> = Vec::new();

    for (pair, &played_by_white) in eval_pairs_white_pov.iter().zip(white_side_flags) {
        let Some((best_cp_white, played_cp_white)) = *pair else {
            continue;
        };
        let (best_stm, played_stm) = if played_by_white {
            (best_cp_white, played_cp_white)
        } else {
            (
                best_cp_white.saturating_neg(),
                played_cp_white.saturating_neg(),
            )
        };
        let score = move_accuracy_from_evals(best_stm, played_stm);
        if played_by_white {
            white_scores.push(score);
        } else {
            black_scores.push(score);
        }
    }

    let avg = |scores: &[f32]| -> Option<f32> {
        if scores.is_empty() {
            None
        } else {
            Some(scores.iter().sum::<f32>() / scores.len() as f32)
        }
    };

    let white_acc = avg(&white_scores);
    let black_acc = avg(&black_scores);
    (
        white_acc,
        white_acc.map(estimated_elo_from_accuracy),
        black_acc,
        black_acc.map(estimated_elo_from_accuracy),
    )
}

/// Cap individual centipawn loss before averaging so a single mate swing
/// doesn't completely flatten a 40-move game's accuracy to 0%.
const MAX_CAPPED_LOSS: f32 = 1000.0;

/// Compute per-phase accuracy from (ply, centipawn_loss) pairs.
/// Plies with None loss (unanalyzed) are excluded from the average.
/// Phases with zero analyzed plies return `None` so short games don't inflate
/// endgame/middlegame averages with synthetic 100% scores.
pub fn compute_game_accuracy(moves: &[(u32, Option<i32>)]) -> GameAccuracy {
    let phase_acpl = |range: std::ops::RangeInclusive<u32>| -> Option<f32> {
        let losses: Vec<f32> = moves
            .iter()
            .filter_map(|(ply, loss)| {
                range
                    .contains(ply)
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
        .filter_map(|(_, l)| l.map(|v| (v.max(0) as f32).min(MAX_CAPPED_LOSS)))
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
        opening: phase_acpl(1..=30),
        middlegame: phase_acpl(31..=70),
        endgame: phase_acpl(71..=u32::MAX),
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

        let game = compute_game_accuracy_from_evals(&[
            (1, Some((30, 30))),
            (3, Some((1050, 870))),
            (35, Some((1100, 950))),
            (75, Some((9950, 9950))),
        ]);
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
        let moves = vec![(1, Some(10)), (2, Some(5)), (3, None)];
        let acc = compute_game_accuracy(&moves);
        assert!(acc.overall.unwrap() > 0.0);
        assert!(acc.opening.is_some());
        assert!(acc.middlegame.is_none());
        assert!(acc.endgame.is_none());

        let eval_moves = vec![(1, Some((20, 15))), (3, None)];
        let eval_acc = compute_game_accuracy_from_evals(&eval_moves);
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

        let eval_acc = compute_game_accuracy_from_evals(&[]);
        assert!(eval_acc.overall.is_none());
        assert!(eval_acc.opening.is_none());
        assert!(eval_acc.middlegame.is_none());
        assert!(eval_acc.endgame.is_none());
    }

    #[test]
    fn side_accuracy_splits_white_and_black_and_estimates_elo() {
        assert_eq!(
            compute_side_accuracy_and_elo(&[], &[]),
            (None, None, None, None)
        );
        // White plays accurately; Black blunders 300cp twice.
        let pairs = [
            Some((100, 100)),
            Some((0, 300)),
            Some((300, 300)),
            Some((-300, 0)),
        ];
        let flags = [true, false, true, false];
        let (wa, we, ba, be) = compute_side_accuracy_and_elo(&pairs, &flags);
        let wa = wa.expect("white accuracy");
        let ba = ba.expect("black accuracy");
        assert!((wa - 100.0).abs() < 0.01);
        assert!(ba < 45.0, "expected low black accuracy, got {ba}");
        assert!(we.expect("white elo") > be.expect("black elo"));
        assert_eq!(we.expect("white elo") % 50, 0);
        assert_eq!(be.expect("black elo") % 50, 0);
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
}
