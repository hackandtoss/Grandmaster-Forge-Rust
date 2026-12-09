#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrainingMode {
    OpeningRepetition,
    BlunderPrevention,
    PuzzleRush,
    ReviewRecentGame,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UserSnapshot {
    pub opening_due: u32,
    pub blunder_hotspots: u32,
    pub puzzle_rating: i32,
    pub unreviewed_games: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextAction {
    pub mode: TrainingMode,
    pub reason: String,
}

pub fn recommend_next_action(snapshot: &UserSnapshot) -> NextAction {
    if snapshot.unreviewed_games > 0 {
        return NextAction {
            mode: TrainingMode::ReviewRecentGame,
            reason: format!(
                "You have {} game(s) you have not reviewed yet. Step through your mistakes and note what you learned.",
                snapshot.unreviewed_games
            ),
        };
    }

    if snapshot.blunder_hotspots > 0 {
        return NextAction {
            mode: TrainingMode::BlunderPrevention,
            reason: format!(
                "Reinforce {} due mistake-tree correction(s) from your games.",
                snapshot.blunder_hotspots
            ),
        };
    }

    if snapshot.opening_due > 0 {
        return NextAction {
            mode: TrainingMode::OpeningRepetition,
            reason: format!(
                "You have {} opening move(s) due for FSRS spaced repetition.",
                snapshot.opening_due
            ),
        };
    }

    NextAction {
        mode: TrainingMode::PuzzleRush,
        reason: format!(
            "No urgent weaknesses found. Keep sharp with puzzles at rating {}.",
            snapshot.puzzle_rating
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommends_game_review_first() {
        let snapshot = UserSnapshot {
            opening_due: 10,
            blunder_hotspots: 2,
            puzzle_rating: 1850,
            unreviewed_games: 3,
        };

        let next = recommend_next_action(&snapshot);
        assert_eq!(next.mode, TrainingMode::ReviewRecentGame);
        assert!(next.reason.contains("3"));
    }

    #[test]
    fn recommends_puzzles_when_no_urgent_work() {
        let snapshot = UserSnapshot {
            opening_due: 0,
            blunder_hotspots: 0,
            puzzle_rating: 2100,
            unreviewed_games: 0,
        };

        let next = recommend_next_action(&snapshot);
        assert_eq!(next.mode, TrainingMode::PuzzleRush);
    }

    #[test]
    fn recommends_blunder_prevention_before_opening_repetition() {
        let snapshot = UserSnapshot {
            opening_due: 5,
            blunder_hotspots: 3,
            puzzle_rating: 1700,
            unreviewed_games: 0,
        };
        let next = recommend_next_action(&snapshot);
        assert_eq!(next.mode, TrainingMode::BlunderPrevention);
        assert!(next.reason.contains("3"));
    }

    #[test]
    fn recommends_opening_repetition_when_only_openings_due() {
        let snapshot = UserSnapshot {
            opening_due: 7,
            blunder_hotspots: 0,
            puzzle_rating: 1700,
            unreviewed_games: 0,
        };
        let next = recommend_next_action(&snapshot);
        assert_eq!(next.mode, TrainingMode::OpeningRepetition);
        assert!(next.reason.contains("7"));
    }
}
