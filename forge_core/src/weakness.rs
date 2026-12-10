use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct WeaknessReport {
    pub worst_opening_eco: Option<String>,
    pub top_tactical_motif: Option<(String, u32)>,
    pub blunder_move_numbers: Vec<u32>,
    pub endgame_needs_work: bool,
    pub top_training_priority: String,
}

/// One analyzed position: (ply, centipawn_loss, mistake_class, eco, tactical_theme).
pub type PositionSummary = (
    u32,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<String>,
    crate::phase::GamePhase,
);

/// Build a weakness report from aggregated position data.
pub fn build_weakness_report(
    positions: &[PositionSummary],
    endgame_accuracy: Option<f32>,
) -> WeaknessReport {
    let mut move_counts: HashMap<u32, u32> = HashMap::new();
    let mut motif_counts: HashMap<String, u32> = HashMap::new();

    for (ply, _, class, _, motif, _) in positions {
        if matches!(class.as_deref(), Some("Blunder") | Some("Mistake")) {
            let move_num = ply.div_ceil(2);
            *move_counts.entry(move_num).or_default() += 1;
        }
        if let Some(theme) = motif
            .as_deref()
            .filter(|t| !t.is_empty() && *t != "unclear")
        {
            *motif_counts.entry(theme.to_string()).or_default() += 1;
        }
    }

    let mut blunder_move_numbers: Vec<u32> = move_counts.keys().copied().collect();
    blunder_move_numbers.sort_unstable();

    let most_frequent_blunder = move_counts
        .iter()
        .max_by(|(m1, c1), (m2, c2)| c1.cmp(c2).then_with(|| m2.cmp(m1)))
        .map(|(&move_num, &count)| (move_num, count));

    let top_tactical_motif = motif_counts
        .into_iter()
        .max_by(|(k1, c1), (k2, c2)| c1.cmp(c2).then_with(|| k2.cmp(k1)));

    let mut eco_losses: HashMap<String, Vec<i64>> = HashMap::new();
    for (_ply, loss, _, eco, _, phase) in positions {
        // Only attribute opening-phase losses to a valid ECO code so later phases
        // or missing ECO tags are not blamed on an opening.
        if *phase == crate::phase::GamePhase::Opening {
            if let (Some(loss), Some(eco)) = (
                loss,
                eco.as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "?"),
            ) {
                eco_losses
                    .entry(eco.to_string())
                    .or_default()
                    .push((*loss).max(0) as i64);
            }
        }
    }

    let worst_opening = eco_losses
        .iter()
        .filter(|(_, losses)| losses.len() >= 3)
        .map(|(eco, losses)| {
            let avg = losses.iter().sum::<i64>() as f32 / losses.len() as f32;
            (eco.clone(), avg)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)));

    let worst_opening_eco = worst_opening
        .as_ref()
        .filter(|(_, avg)| *avg >= 50.0)
        .map(|(eco, _)| eco.clone());

    let endgame_needs_work = endgame_accuracy.is_some_and(|acc| acc < 70.0);

    let top_training_priority =
        if let Some((motif, count)) = top_tactical_motif.as_ref().filter(|(_, c)| *c >= 2) {
            let label = motif.replace('_', " ");
            format!("Top tactical leak: {label} ({count}x)")
        } else if let Some((move_num, count)) = most_frequent_blunder.filter(|(_, c)| *c >= 2) {
            format!("Recurring mistakes around move {move_num} ({count}x)")
        } else if endgame_needs_work {
            "Endgame technique needs improvement".to_string()
        } else if let Some(eco) = &worst_opening_eco {
            format!("Opening {eco} has high average loss")
        } else if let Some((motif, count)) = &top_tactical_motif {
            let label = motif.replace('_', " ");
            format!("Recent tactical leak: {label} ({count}x)")
        } else if let Some((move_num, _)) = most_frequent_blunder {
            format!("Recent mistake around move {move_num}")
        } else {
            "No major weaknesses detected".to_string()
        };

    WeaknessReport {
        worst_opening_eco,
        top_tactical_motif,
        blunder_move_numbers,
        endgame_needs_work,
        top_training_priority,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_blunder_cluster_and_correct_move_number() {
        let positions = vec![
            (
                10,
                Some(300),
                Some("Blunder".to_string()),
                Some("B01".to_string()),
                None,
                crate::phase::GamePhase::Opening,
            ),
            (
                10,
                Some(150),
                Some("Mistake".to_string()),
                Some("B01".to_string()),
                None,
                crate::phase::GamePhase::Opening,
            ),
            (
                20,
                Some(10),
                None,
                Some("B01".to_string()),
                None,
                crate::phase::GamePhase::Opening,
            ),
        ];
        let report = build_weakness_report(&positions, Some(85.0));
        // Ply 10 is Black's move 5 (10.div_ceil(2) == 5).
        assert_eq!(report.blunder_move_numbers, vec![5]);
        assert!(report.top_training_priority.contains("move 5"));
        assert_eq!(report.worst_opening_eco, Some("B01".to_string()));
    }

    #[test]
    fn flags_endgame_weakness_and_ignores_missing_endgame() {
        let report = build_weakness_report(&[], Some(55.0));
        assert!(report.endgame_needs_work);
        let no_endgame = build_weakness_report(&[], None);
        assert!(!no_endgame.endgame_needs_work);
    }

    #[test]
    fn prioritizes_tactical_motifs_when_present() {
        let positions = vec![
            (
                14,
                Some(320),
                Some("Blunder".to_string()),
                Some("C50".to_string()),
                Some("hanging_piece".to_string()),
                crate::phase::GamePhase::Opening,
            ),
            (
                22,
                Some(280),
                Some("Blunder".to_string()),
                Some("C50".to_string()),
                Some("hanging_piece".to_string()),
                crate::phase::GamePhase::Opening,
            ),
        ];
        let report = build_weakness_report(&positions, Some(80.0));
        assert_eq!(
            report.top_tactical_motif,
            Some(("hanging_piece".to_string(), 2))
        );
        assert!(report.top_training_priority.contains("hanging piece"));
    }
}
