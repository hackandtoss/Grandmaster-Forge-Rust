//! Chess clock, time-control, and bot time-management helpers.
//!
//! The module is self-contained: the only external dependency is
//! [`shakmaty::Color`], used for the side flagged by [`ChessClock::tick`]. Every
//! time value in this module is an unsigned millisecond count.
//!
//! Production code here does not panic: subtraction and addition saturate, and
//! the one narrowing conversion is checked rather than truncated.

use shakmaty::Color;

/// Milliseconds in one second.
const MS_PER_SECOND: u64 = 1_000;
/// Milliseconds in one minute.
const MS_PER_MINUTE: u64 = 60 * MS_PER_SECOND;

/// Remaining time, in milliseconds, strictly below which a side counts as being
/// in time trouble.
pub const TIME_TROUBLE_THRESHOLD_MS: u64 = 30_000;

/// Remaining time, in milliseconds, at or above which time pressure costs no
/// Elo at all.
pub const TIME_PRESSURE_FREE_MS: u64 = 60_000;

/// Largest value [`time_pressure_elo_penalty`] can return.
pub const MAX_TIME_PRESSURE_ELO_PENALTY: u32 = 450;

/// Inclusive millisecond bounds for one bot-pacing category.
type ThinkRange = (u64, u64);

/// Book moves stay near-instant so the bot keeps the game moving.
const BOOK_THINK_MS: ThinkRange = (180, 450);
/// An obvious recapture is read quickly but not instantly.
const RECAPTURE_THINK_MS: ThinkRange = (250, 550);
/// Ordinary middlegame/endgame positions.
const NORMAL_THINK_MS: ThinkRange = (400, 1_050);
/// Sharp positions, where the best move is far ahead of the alternative.
const SHARP_THINK_MS: ThinkRange = (650, 1_500);
/// Any category, compressed because the bot itself is low on time.
const TROUBLE_THINK_MS: ThinkRange = (150, 420);

/// Centipawn gap between the best and second move at or above which a position
/// is treated as sharp.
const SHARP_PV1_GAP_CP: i32 = 150;

/// At or above this rating the pacing bias leans fast.
const FAST_ELO: u32 = 2_000;
/// Below this rating the pacing bias leans slow.
const SLOW_ELO: u32 = 1_200;

/// Time control presets supported by the app.
///
/// The set is deliberately small: each variant is a named, stable identity that
/// can round-trip through persistence, so new presets are added as variants
/// rather than as free-form minute/second pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeControl {
    /// Untimed play. The clock never decrements and never flags.
    Off,
    /// 1 minute, no increment (Bullet).
    Bullet1Plus0,
    /// 1 minute plus 1 second per move (Bullet).
    Bullet1Plus1,
    /// 2 minutes plus 1 second per move (Bullet).
    Bullet2Plus1,
    /// 3 minutes, no increment (Blitz).
    Blitz3Plus0,
    /// 3 minutes plus 2 seconds per move (Blitz).
    Blitz3Plus2,
    /// 5 minutes, no increment (Blitz).
    Blitz5Plus0,
    /// 5 minutes plus 3 seconds per move (Blitz).
    Blitz5Plus3,
    /// 10 minutes, no increment (Rapid).
    Rapid10Plus0,
    /// 10 minutes plus 5 seconds per move (Rapid).
    Rapid10Plus5,
    /// 15 minutes plus 10 seconds per move (Rapid).
    Rapid15Plus10,
    /// 30 minutes, no increment (Classical).
    Classical30Plus0,
}

impl TimeControl {
    /// Parse a human- or storage-supplied label, falling back to
    /// [`TimeControl::Off`] for anything unrecognised.
    ///
    /// Matching ignores case, surrounding whitespace, and underscores, and
    /// accepts the canonical [`TimeControl::as_str`] spelling plus common
    /// aliases: bare families (`"bullet"`, `"blitz"`, `"rapid"`, `"classical"`),
    /// short forms (`"1+0"`, `"3+2"`, `"15+10"`, `"30+0"`), and second-based
    /// forms (`"60+0"`, `"180+2"`, `"900+10"`, `"1800+0"`).
    ///
    /// This never fails, so a corrupt settings row degrades to untimed play
    /// instead of blocking the caller.
    pub fn from_str_lossy(value: &str) -> Self {
        let mut normalized = String::with_capacity(value.len());
        for character in value.chars() {
            if character.is_whitespace() || character == '_' {
                continue;
            }
            normalized.extend(character.to_lowercase());
        }

        match normalized.as_str() {
            "" | "off" | "none" | "untimed" | "unlimited" | "notime" => Self::Off,
            "1+0" | "60+0" | "bullet1+0" | "bullet" => Self::Bullet1Plus0,
            "1+1" | "60+1" | "bullet1+1" => Self::Bullet1Plus1,
            "2+1" | "120+1" | "bullet2+1" => Self::Bullet2Plus1,
            "3+0" | "180+0" | "blitz3+0" => Self::Blitz3Plus0,
            "3+2" | "180+2" | "blitz3+2" => Self::Blitz3Plus2,
            "5+0" | "300+0" | "blitz5+0" | "blitz" => Self::Blitz5Plus0,
            "5+3" | "300+3" | "blitz5+3" => Self::Blitz5Plus3,
            "10+0" | "600+0" | "rapid10+0" | "rapid" => Self::Rapid10Plus0,
            "10+5" | "600+5" | "rapid10+5" => Self::Rapid10Plus5,
            "15+10" | "900+10" | "rapid15+10" => Self::Rapid15Plus10,
            "30+0" | "1800+0" | "classical30+0" | "classical" => Self::Classical30Plus0,
            _ => Self::Off,
        }
    }

    /// Canonical stable identifier, suitable for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Bullet1Plus0 => "bullet1+0",
            Self::Bullet1Plus1 => "bullet1+1",
            Self::Bullet2Plus1 => "bullet2+1",
            Self::Blitz3Plus0 => "blitz3+0",
            Self::Blitz3Plus2 => "blitz3+2",
            Self::Blitz5Plus0 => "blitz5+0",
            Self::Blitz5Plus3 => "blitz5+3",
            Self::Rapid10Plus0 => "rapid10+0",
            Self::Rapid10Plus5 => "rapid10+5",
            Self::Rapid15Plus10 => "rapid15+10",
            Self::Classical30Plus0 => "classical30+0",
        }
    }

    /// Short human-readable label (e.g. `"3+2"`, `"10+5"`, `"Off"`).
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Bullet1Plus0 => "1+0",
            Self::Bullet1Plus1 => "1+1",
            Self::Bullet2Plus1 => "2+1",
            Self::Blitz3Plus0 => "3+0",
            Self::Blitz3Plus2 => "3+2",
            Self::Blitz5Plus0 => "5+0",
            Self::Blitz5Plus3 => "5+3",
            Self::Rapid10Plus0 => "10+0",
            Self::Rapid10Plus5 => "10+5",
            Self::Rapid15Plus10 => "15+10",
            Self::Classical30Plus0 => "30+0",
        }
    }

    /// Starting time per side, in milliseconds.
    pub fn initial_ms(self) -> u64 {
        match self {
            Self::Off => 0,
            Self::Bullet1Plus0 | Self::Bullet1Plus1 => MS_PER_MINUTE,
            Self::Bullet2Plus1 => 2 * MS_PER_MINUTE,
            Self::Blitz3Plus0 | Self::Blitz3Plus2 => 3 * MS_PER_MINUTE,
            Self::Blitz5Plus0 | Self::Blitz5Plus3 => 5 * MS_PER_MINUTE,
            Self::Rapid10Plus0 | Self::Rapid10Plus5 => 10 * MS_PER_MINUTE,
            Self::Rapid15Plus10 => 15 * MS_PER_MINUTE,
            Self::Classical30Plus0 => 30 * MS_PER_MINUTE,
        }
    }

    /// Increment granted per completed move, in milliseconds.
    pub fn increment_ms(self) -> u64 {
        match self {
            Self::Off
            | Self::Bullet1Plus0
            | Self::Blitz3Plus0
            | Self::Blitz5Plus0
            | Self::Rapid10Plus0
            | Self::Classical30Plus0 => 0,
            Self::Bullet1Plus1 | Self::Bullet2Plus1 => MS_PER_SECOND,
            Self::Blitz3Plus2 => 2 * MS_PER_SECOND,
            Self::Blitz5Plus3 => 3 * MS_PER_SECOND,
            Self::Rapid10Plus5 => 5 * MS_PER_SECOND,
            Self::Rapid15Plus10 => 10 * MS_PER_SECOND,
        }
    }

    /// Whether this control is timed at all.
    pub fn is_timed(self) -> bool {
        self != Self::Off
    }
}

/// A two-sided chess clock.
///
/// The clock is a plain value type: it owns no timer and reads no system
/// time. Callers drive it by reporting elapsed milliseconds, which keeps the
/// clock deterministic and unit-testable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChessClock {
    /// Time control in force.
    pub tc: TimeControl,
    /// White's remaining time, in milliseconds.
    pub white_ms: u64,
    /// Black's remaining time, in milliseconds.
    pub black_ms: u64,
    /// Whether the active side's clock is currently counting down.
    pub running: bool,
    /// Which side is on the move; the active side is the one that decrements.
    pub active_is_white: bool,
}

impl ChessClock {
    /// Create a stopped clock with both sides at the control's starting time.
    pub fn new(tc: TimeControl) -> Self {
        let starting_ms = tc.initial_ms();
        Self {
            tc,
            white_ms: starting_ms,
            black_ms: starting_ms,
            running: false,
            active_is_white: true,
        }
    }

    /// Start (or resume) the active side's countdown.
    ///
    /// For [`TimeControl::Off`] this still marks the clock as running; `tick`
    /// simply treats an untimed clock as a no-op.
    pub fn start(&mut self) {
        self.running = true;
    }

    /// Pause the countdown without touching either side's remaining time.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Charge `elapsed_ms` to the side on the move.
    ///
    /// Returns `Some(color)` exactly when that charge exhausts the active
    /// side's remaining time; the clock then pins that side to zero and stops
    /// itself so a repeated call cannot flag twice. Paused clocks, untimed
    /// clocks, and zero-length ticks do nothing.
    pub fn tick(&mut self, elapsed_ms: u64) -> Option<Color> {
        if !self.running || !self.tc.is_timed() || elapsed_ms == 0 {
            return None;
        }

        let flagged = if self.active_is_white {
            self.white_ms = self.white_ms.saturating_sub(elapsed_ms);
            self.white_ms == 0
        } else {
            self.black_ms = self.black_ms.saturating_sub(elapsed_ms);
            self.black_ms == 0
        };

        if !flagged {
            return None;
        }

        self.running = false;
        Some(self.active_color())
    }

    /// Record a completed move: grant the mover its increment, then hand the
    /// move to the other side.
    ///
    /// The increment is granted only when the control has one and the mover
    /// still has time left, so a side that has already been pinned to zero
    /// cannot buy its way back onto the clock.
    pub fn commit_move(&mut self, mover_is_white: bool) {
        let increment = self.tc.increment_ms();
        if increment > 0 {
            let remaining_ms = self.remaining_ms(mover_is_white);
            if remaining_ms > 0 {
                let updated_ms = remaining_ms.saturating_add(increment);
                if mover_is_white {
                    self.white_ms = updated_ms;
                } else {
                    self.black_ms = updated_ms;
                }
            }
        }

        self.active_is_white = !mover_is_white;
    }

    /// Remaining time for one side, in milliseconds.
    pub fn remaining_ms(&self, is_white: bool) -> u64 {
        if is_white {
            self.white_ms
        } else {
            self.black_ms
        }
    }

    /// Remaining time for the side currently on the move.
    pub fn active_remaining_ms(&self) -> u64 {
        self.remaining_ms(self.active_is_white)
    }

    /// Whether one side is in time trouble: timed play with less than
    /// [`TIME_TROUBLE_THRESHOLD_MS`] on the clock.
    pub fn is_time_trouble(&self, is_white: bool) -> bool {
        self.tc.is_timed() && self.remaining_ms(is_white) < TIME_TROUBLE_THRESHOLD_MS
    }

    /// The side currently on the move.
    pub fn active_color(&self) -> Color {
        if self.active_is_white {
            Color::White
        } else {
            Color::Black
        }
    }

    /// Render a remaining-time value for display.
    ///
    /// At or above [`TIME_TROUBLE_THRESHOLD_MS`] the result is `MM:SS` with
    /// zero-padded minutes (`05:00`). Below it the tenths are shown as
    /// `M:SS.t` (`0:24.3`). Sub-second digits are truncated, never rounded up,
    /// so the display cannot show more time than the clock holds.
    pub fn format_clock_ms(ms: u64) -> String {
        format_remaining_ms(ms)
    }
}

/// Render a remaining-time value for display; see
/// [`ChessClock::format_clock_ms`].
///
/// This free function is a thin delegate so callers can use it without naming
/// the type.
pub fn format_clock_ms(ms: u64) -> String {
    format_remaining_ms(ms)
}

/// Shared formatting implementation for the associated and free forms.
fn format_remaining_ms(ms: u64) -> String {
    if ms >= TIME_TROUBLE_THRESHOLD_MS {
        let total_seconds = ms / MS_PER_SECOND;
        let minutes = total_seconds / 60;
        let seconds = total_seconds % 60;
        format!("{minutes:02}:{seconds:02}")
    } else {
        let minutes = ms / MS_PER_MINUTE;
        let seconds = (ms % MS_PER_MINUTE) / MS_PER_SECOND;
        let tenths = (ms % MS_PER_SECOND) / (MS_PER_SECOND / 10);
        format!("{minutes}:{seconds:02}.{tenths}")
    }
}

/// Choose how long a bot should appear to think about its move.
///
/// Pacing falls into one category, in priority order:
///
/// 1. the bot itself is under [`TIME_TROUBLE_THRESHOLD_MS`], which compresses
///    every category to `150..=420` ms;
/// 2. `in_book`, which is the fastest normal case at `180..=450` ms;
/// 3. `is_obvious_recapture`, at `250..=550` ms;
/// 4. `pv1_gap_cp >= 150` (sharp), at `650..=1_500` ms;
/// 5. anything else, at `400..=1_050` ms.
///
/// Within the chosen range the result is a deterministic function of `seed`, so
/// a replay with the same seed reproduces the same pacing. `elo` applies a
/// modest bias only: bots rated at least [`FAST_ELO`] lean toward the bottom of
/// the range and bots below [`SLOW_ELO`] toward the top, but the result is
/// always clamped into the category range.
///
/// The returned value is a display decision, not a deadline guarantee: when
/// `bot_remaining_ms` is very small the compressed minimum can still exceed the
/// time left, and flagging remains the caller's responsibility.
pub fn simulated_bot_think_ms(
    elo: u32,
    in_book: bool,
    is_obvious_recapture: bool,
    pv1_gap_cp: i32,
    bot_remaining_ms: Option<u64>,
    seed: u64,
) -> u64 {
    let in_time_trouble =
        bot_remaining_ms.is_some_and(|remaining_ms| remaining_ms < TIME_TROUBLE_THRESHOLD_MS);

    let (low_ms, high_ms) = if in_time_trouble {
        TROUBLE_THINK_MS
    } else if in_book {
        BOOK_THINK_MS
    } else if is_obvious_recapture {
        RECAPTURE_THINK_MS
    } else if pv1_gap_cp >= SHARP_PV1_GAP_CP {
        SHARP_THINK_MS
    } else {
        NORMAL_THINK_MS
    };

    let span_ms = high_ms - low_ms;
    let drawn_ms = low_ms + (splitmix64_step(seed) % (span_ms + 1));
    let bias_ms = span_ms / 8;
    let adjusted_ms = if elo >= FAST_ELO {
        drawn_ms.saturating_sub(bias_ms)
    } else if elo < SLOW_ELO {
        drawn_ms.saturating_add(bias_ms)
    } else {
        drawn_ms
    };

    adjusted_ms.clamp(low_ms, high_ms)
}

/// Elo penalty charged to a bot (or a human rating estimate) for playing on a
/// short clock.
///
/// The ramp is piecewise linear through the documented anchors `0` at
/// [`TIME_PRESSURE_FREE_MS`], `80` at 40 s, `180` at 20 s, `320` at 8 s, and
/// [`MAX_TIME_PRESSURE_ELO_PENALTY`] at 3 s and below. It is non-increasing in
/// `remaining_ms`, and its segments are interpolated in integer milliseconds so
/// the function stays monotone and deterministic.
pub fn time_pressure_elo_penalty(remaining_ms: u64) -> u32 {
    /// `(remaining_ms, penalty)` anchors, ordered by increasing remaining time.
    const ANCHORS: [(u64, u32); 6] = [
        (0, MAX_TIME_PRESSURE_ELO_PENALTY),
        (3_000, 450),
        (8_000, 320),
        (20_000, 180),
        (40_000, 80),
        (TIME_PRESSURE_FREE_MS, 0),
    ];

    if remaining_ms >= TIME_PRESSURE_FREE_MS {
        return 0;
    }

    for (low, high) in ANCHORS.iter().zip(ANCHORS.iter().skip(1)) {
        let (low_remaining, low_penalty) = *low;
        let (high_remaining, high_penalty) = *high;
        if remaining_ms <= high_remaining {
            let penalty_span = u64::from(low_penalty - high_penalty);
            let elapsed_into_segment = high_remaining - remaining_ms;
            let segment_ms = high_remaining - low_remaining;
            let scaled = (penalty_span * elapsed_into_segment) / segment_ms;
            // `scaled` cannot exceed the largest tabulated penalty, but the
            // bound keeps the narrowing lossless if the anchors are retuned.
            let ramped = if scaled > u64::from(u32::MAX) {
                u32::MAX
            } else {
                scaled as u32
            };
            return high_penalty.saturating_add(ramped);
        }
    }

    // Unreachable while the anchors stay ordered and span the ramp, but a
    // worst-case value is safer than a panic if the table is ever edited.
    MAX_TIME_PRESSURE_ELO_PENALTY
}

/// One round of SplitMix64 over `seed`, used to keep bot pacing deterministic
/// instead of pulling in an RNG dependency.
fn splitmix64_step(seed: u64) -> u64 {
    let mut state = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    state = (state ^ (state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    state = (state ^ (state >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    state ^ (state >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_TIME_CONTROLS: [TimeControl; 12] = [
        TimeControl::Off,
        TimeControl::Bullet1Plus0,
        TimeControl::Bullet1Plus1,
        TimeControl::Bullet2Plus1,
        TimeControl::Blitz3Plus0,
        TimeControl::Blitz3Plus2,
        TimeControl::Blitz5Plus0,
        TimeControl::Blitz5Plus3,
        TimeControl::Rapid10Plus0,
        TimeControl::Rapid10Plus5,
        TimeControl::Rapid15Plus10,
        TimeControl::Classical30Plus0,
    ];

    /// A running clock with explicit remaining times, so tests can start from
    /// any position without replaying moves.
    fn running_clock(tc: TimeControl, white_ms: u64, black_ms: u64) -> ChessClock {
        ChessClock {
            tc,
            white_ms,
            black_ms,
            running: true,
            active_is_white: true,
        }
    }

    #[test]
    fn control_presets_expose_expected_time_and_increment() {
        assert_eq!(TimeControl::Off.initial_ms(), 0);
        assert_eq!(TimeControl::Off.increment_ms(), 0);

        assert_eq!(TimeControl::Bullet1Plus0.initial_ms(), 60_000);
        assert_eq!(TimeControl::Bullet1Plus0.increment_ms(), 0);

        assert_eq!(TimeControl::Bullet1Plus1.initial_ms(), 60_000);
        assert_eq!(TimeControl::Bullet1Plus1.increment_ms(), 1_000);

        assert_eq!(TimeControl::Bullet2Plus1.initial_ms(), 120_000);
        assert_eq!(TimeControl::Bullet2Plus1.increment_ms(), 1_000);

        assert_eq!(TimeControl::Blitz3Plus0.initial_ms(), 180_000);
        assert_eq!(TimeControl::Blitz3Plus0.increment_ms(), 0);

        assert_eq!(TimeControl::Blitz3Plus2.initial_ms(), 180_000);
        assert_eq!(TimeControl::Blitz3Plus2.increment_ms(), 2_000);

        assert_eq!(TimeControl::Blitz5Plus0.initial_ms(), 300_000);
        assert_eq!(TimeControl::Blitz5Plus0.increment_ms(), 0);

        assert_eq!(TimeControl::Blitz5Plus3.initial_ms(), 300_000);
        assert_eq!(TimeControl::Blitz5Plus3.increment_ms(), 3_000);

        assert_eq!(TimeControl::Rapid10Plus0.initial_ms(), 600_000);
        assert_eq!(TimeControl::Rapid10Plus0.increment_ms(), 0);

        assert_eq!(TimeControl::Rapid10Plus5.initial_ms(), 600_000);
        assert_eq!(TimeControl::Rapid10Plus5.increment_ms(), 5_000);

        assert_eq!(TimeControl::Rapid15Plus10.initial_ms(), 900_000);
        assert_eq!(TimeControl::Rapid15Plus10.increment_ms(), 10_000);

        assert_eq!(TimeControl::Classical30Plus0.initial_ms(), 1_800_000);
        assert_eq!(TimeControl::Classical30Plus0.increment_ms(), 0);
    }

    #[test]
    fn only_off_is_untimed() {
        assert!(!TimeControl::Off.is_timed());
        for tc in ALL_TIME_CONTROLS {
            if tc != TimeControl::Off {
                assert!(tc.is_timed(), "{tc:?} should be timed");
            }
        }
    }

    #[test]
    fn canonical_names_round_trip() {
        for tc in ALL_TIME_CONTROLS {
            assert_eq!(TimeControl::from_str_lossy(tc.as_str()), tc);
            assert_eq!(TimeControl::from_str_lossy(tc.short_label()), tc);
        }
        assert_eq!(TimeControl::Bullet1Plus0.as_str(), "bullet1+0");
        assert_eq!(TimeControl::Bullet1Plus1.as_str(), "bullet1+1");
        assert_eq!(TimeControl::Bullet2Plus1.as_str(), "bullet2+1");
        assert_eq!(TimeControl::Blitz3Plus0.as_str(), "blitz3+0");
        assert_eq!(TimeControl::Blitz3Plus2.as_str(), "blitz3+2");
        assert_eq!(TimeControl::Blitz5Plus3.as_str(), "blitz5+3");
        assert_eq!(TimeControl::Rapid10Plus5.as_str(), "rapid10+5");
        assert_eq!(TimeControl::Rapid15Plus10.as_str(), "rapid15+10");
        assert_eq!(TimeControl::Classical30Plus0.as_str(), "classical30+0");
    }

    #[test]
    fn parsing_accepts_aliases_and_messy_input() {
        assert_eq!(
            TimeControl::from_str_lossy("1+0"),
            TimeControl::Bullet1Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("bullet"),
            TimeControl::Bullet1Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("60+1"),
            TimeControl::Bullet1Plus1
        );
        assert_eq!(
            TimeControl::from_str_lossy("  Bullet_2+1 "),
            TimeControl::Bullet2Plus1
        );
        assert_eq!(
            TimeControl::from_str_lossy("3+0"),
            TimeControl::Blitz3Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("180+0"),
            TimeControl::Blitz3Plus0
        );
        assert_eq!(TimeControl::from_str_lossy("3+2"), TimeControl::Blitz3Plus2);
        assert_eq!(
            TimeControl::from_str_lossy("  Blitz 3+2 "),
            TimeControl::Blitz3Plus2
        );
        assert_eq!(
            TimeControl::from_str_lossy("180+2"),
            TimeControl::Blitz3Plus2
        );
        assert_eq!(
            TimeControl::from_str_lossy("blitz_5+0"),
            TimeControl::Blitz5Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("blitz"),
            TimeControl::Blitz5Plus0
        );
        assert_eq!(TimeControl::from_str_lossy("5+0"), TimeControl::Blitz5Plus0);
        assert_eq!(
            TimeControl::from_str_lossy("300+0"),
            TimeControl::Blitz5Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("5+3"),
            TimeControl::Blitz5Plus3
        );
        assert_eq!(
            TimeControl::from_str_lossy("300+3"),
            TimeControl::Blitz5Plus3
        );
        assert_eq!(
            TimeControl::from_str_lossy("RAPID10+0"),
            TimeControl::Rapid10Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("rapid"),
            TimeControl::Rapid10Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("10+5"),
            TimeControl::Rapid10Plus5
        );
        assert_eq!(
            TimeControl::from_str_lossy("600+5"),
            TimeControl::Rapid10Plus5
        );
        assert_eq!(
            TimeControl::from_str_lossy("900+10"),
            TimeControl::Rapid15Plus10
        );
        assert_eq!(
            TimeControl::from_str_lossy("15+10"),
            TimeControl::Rapid15Plus10
        );
        assert_eq!(
            TimeControl::from_str_lossy("30+0"),
            TimeControl::Classical30Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("classical"),
            TimeControl::Classical30Plus0
        );
        assert_eq!(
            TimeControl::from_str_lossy("1800+0"),
            TimeControl::Classical30Plus0
        );
    }

    #[test]
    fn parsing_falls_back_to_off() {
        for label in ["", "off", "OFF", "none", "untimed", "unlimited"] {
            assert_eq!(
                TimeControl::from_str_lossy(label),
                TimeControl::Off,
                "{label:?} should parse as Off"
            );
        }
        for label in ["banana", "3|2", "60+30", "45+45", "90+30", "   "] {
            assert_eq!(
                TimeControl::from_str_lossy(label),
                TimeControl::Off,
                "{label:?} should fall back to Off"
            );
        }
    }

    #[test]
    fn derives_behave_for_value_semantics() {
        let clock = ChessClock::new(TimeControl::Blitz3Plus2);
        let clone = clock.clone();
        assert_eq!(clone, clock);

        let mut moved = clock;
        moved.commit_move(true);
        assert_ne!(moved, clone);

        let copied = TimeControl::Blitz3Plus2;
        assert_eq!(copied, TimeControl::Blitz3Plus2);
    }

    #[test]
    fn new_clock_starts_paused_with_full_time_for_both_sides() {
        let clock = ChessClock::new(TimeControl::Rapid10Plus0);
        assert_eq!(clock.tc, TimeControl::Rapid10Plus0);
        assert_eq!(clock.white_ms, 600_000);
        assert_eq!(clock.black_ms, 600_000);
        assert!(!clock.running);
        assert!(clock.active_is_white);
        assert_eq!(clock.active_remaining_ms(), 600_000);
        assert_eq!(clock.active_color(), Color::White);
    }

    #[test]
    fn untimed_clock_starts_at_zero() {
        let clock = ChessClock::new(TimeControl::Off);
        assert_eq!(clock.white_ms, 0);
        assert_eq!(clock.black_ms, 0);
        assert!(!clock.is_time_trouble(true));
        assert!(!clock.is_time_trouble(false));
    }

    #[test]
    fn start_and_stop_toggle_running() {
        let mut clock = ChessClock::new(TimeControl::Blitz5Plus0);
        assert!(!clock.running);
        clock.start();
        assert!(clock.running);
        clock.stop();
        assert!(!clock.running);
    }

    #[test]
    fn tick_charges_only_the_side_on_the_move() {
        let mut clock = ChessClock::new(TimeControl::Blitz5Plus0);
        clock.start();

        assert_eq!(clock.tick(1_000), None);
        assert_eq!(clock.white_ms, 299_000);
        assert_eq!(clock.black_ms, 300_000);

        clock.commit_move(true);
        assert!(!clock.active_is_white);

        assert_eq!(clock.tick(2_500), None);
        assert_eq!(clock.white_ms, 299_000);
        assert_eq!(clock.black_ms, 297_500);
        assert_eq!(clock.active_remaining_ms(), 297_500);
        assert_eq!(clock.active_color(), Color::Black);
    }

    #[test]
    fn tick_is_ignored_while_paused() {
        let mut clock = ChessClock::new(TimeControl::Blitz5Plus0);
        assert_eq!(clock.tick(5_000), None);
        assert_eq!(clock.white_ms, 300_000);
        assert!(!clock.running);
    }

    #[test]
    fn tick_with_zero_elapsed_changes_nothing() {
        let mut clock = running_clock(TimeControl::Blitz3Plus2, 1, 2);
        assert_eq!(clock.tick(0), None);
        assert_eq!(clock.white_ms, 1);
        assert_eq!(clock.black_ms, 2);
        assert!(clock.running);
    }

    #[test]
    fn untimed_clock_never_decrements_or_flags() {
        let mut clock = ChessClock::new(TimeControl::Off);
        clock.start();
        assert_eq!(clock.tick(600_000), None);
        assert_eq!(clock.white_ms, 0);
        assert_eq!(clock.black_ms, 0);
        assert!(clock.running);
        assert_eq!(clock.active_color(), Color::White);
    }

    #[test]
    fn tick_flags_white_when_time_runs_out() {
        let mut clock = running_clock(TimeControl::Blitz5Plus0, 1_000, 300_000);
        assert_eq!(clock.tick(1_000), Some(Color::White));
        assert_eq!(clock.white_ms, 0);
        assert_eq!(clock.black_ms, 300_000);
        assert!(!clock.running);

        // A stopped clock cannot flag twice.
        assert_eq!(clock.tick(100), None);
        assert_eq!(clock.white_ms, 0);
    }

    #[test]
    fn tick_saturates_on_overrun() {
        let mut clock = running_clock(TimeControl::Blitz5Plus0, 500, 300_000);
        assert_eq!(clock.tick(10_000), Some(Color::White));
        assert_eq!(clock.white_ms, 0);
    }

    #[test]
    fn tick_flags_black_when_black_is_on_the_move() {
        let mut clock = running_clock(TimeControl::Blitz5Plus0, 300_000, 250);
        clock.active_is_white = false;
        assert_eq!(clock.tick(250), Some(Color::Black));
        assert_eq!(clock.black_ms, 0);
        assert_eq!(clock.white_ms, 300_000);
        assert!(!clock.running);
    }

    #[test]
    fn flagging_after_commit_move_reports_the_side_that_moved() {
        let mut clock = running_clock(TimeControl::Rapid10Plus0, 600_000, 400);
        clock.commit_move(true);
        assert!(!clock.active_is_white);
        assert_eq!(clock.tick(400), Some(Color::Black));
        assert_eq!(clock.black_ms, 0);
        assert_eq!(clock.white_ms, 600_000);
    }

    #[test]
    fn increment_is_granted_and_turn_switches() {
        let mut clock = ChessClock::new(TimeControl::Blitz3Plus2);
        clock.start();

        assert_eq!(clock.tick(5_000), None);
        assert_eq!(clock.white_ms, 175_000);
        assert!(clock.active_is_white);

        clock.commit_move(true);
        assert_eq!(clock.white_ms, 177_000);
        assert!(!clock.active_is_white);

        assert_eq!(clock.tick(7_000), None);
        assert_eq!(clock.black_ms, 173_000);
        clock.commit_move(false);
        assert_eq!(clock.black_ms, 175_000);
        assert!(clock.active_is_white);
    }

    #[test]
    fn increment_is_not_granted_to_a_flagged_side() {
        let mut flagged_white = running_clock(TimeControl::Blitz3Plus2, 0, 180_000);
        flagged_white.commit_move(true);
        assert_eq!(flagged_white.white_ms, 0);
        assert!(!flagged_white.active_is_white);

        let mut flagged_black = running_clock(TimeControl::Blitz3Plus2, 180_000, 0);
        flagged_black.active_is_white = false;
        flagged_black.commit_move(false);
        assert_eq!(flagged_black.black_ms, 0);
        assert!(flagged_black.active_is_white);
    }

    #[test]
    fn commit_move_without_increment_only_switches_turn() {
        let mut clock = running_clock(TimeControl::Blitz5Plus0, 299_000, 300_000);
        clock.commit_move(true);
        assert_eq!(clock.white_ms, 299_000);
        assert!(!clock.active_is_white);
        clock.commit_move(false);
        assert!(clock.active_is_white);
    }

    #[test]
    fn commit_move_on_untimed_control_only_switches_turn() {
        let mut clock = ChessClock::new(TimeControl::Off);
        clock.commit_move(false);
        assert!(clock.active_is_white);
        assert_eq!(clock.white_ms, 0);
        assert_eq!(clock.black_ms, 0);
    }

    #[test]
    fn remaining_and_time_trouble_track_each_side() {
        let clock = running_clock(TimeControl::Blitz5Plus0, 29_999, 30_000);
        assert_eq!(clock.remaining_ms(true), 29_999);
        assert_eq!(clock.remaining_ms(false), 30_000);
        assert!(clock.is_time_trouble(true));
        assert!(!clock.is_time_trouble(false));
    }

    #[test]
    fn time_trouble_boundary_and_untimed_behaviour() {
        let zero = running_clock(TimeControl::Rapid10Plus0, 0, 1);
        assert!(zero.is_time_trouble(true));
        assert!(zero.is_time_trouble(false));

        let untimed = running_clock(TimeControl::Off, 0, 0);
        assert!(!untimed.is_time_trouble(true));
        assert!(!untimed.is_time_trouble(false));
    }

    #[test]
    fn a_flagged_side_is_in_time_trouble() {
        let mut clock = running_clock(TimeControl::Blitz5Plus0, 1_200, 300_000);
        assert_eq!(clock.tick(1_200), Some(Color::White));
        assert!(clock.is_time_trouble(true));
        assert!(!clock.is_time_trouble(false));
    }

    #[test]
    fn formatting_shows_padded_minutes_at_or_above_thirty_seconds() {
        assert_eq!(ChessClock::format_clock_ms(300_000), "05:00");
        assert_eq!(ChessClock::format_clock_ms(180_000), "03:00");
        assert_eq!(ChessClock::format_clock_ms(900_000), "15:00");
        assert_eq!(ChessClock::format_clock_ms(1_740_000), "29:00");
        assert_eq!(ChessClock::format_clock_ms(3_600_000), "60:00");
        assert_eq!(ChessClock::format_clock_ms(6_000_000), "100:00");
        assert_eq!(ChessClock::format_clock_ms(30_000), "00:30");
        assert_eq!(ChessClock::format_clock_ms(59_999), "00:59");
        assert_eq!(ChessClock::format_clock_ms(305_000), "05:05");
    }

    #[test]
    fn formatting_shows_tenths_under_thirty_seconds() {
        assert_eq!(ChessClock::format_clock_ms(29_999), "0:29.9");
        assert_eq!(ChessClock::format_clock_ms(24_300), "0:24.3");
        assert_eq!(ChessClock::format_clock_ms(2_000), "0:02.0");
        assert_eq!(ChessClock::format_clock_ms(1_500), "0:01.5");
        assert_eq!(ChessClock::format_clock_ms(1_000), "0:01.0");
        assert_eq!(ChessClock::format_clock_ms(150), "0:00.1");
        assert_eq!(ChessClock::format_clock_ms(100), "0:00.1");
        assert_eq!(ChessClock::format_clock_ms(99), "0:00.0");
        assert_eq!(ChessClock::format_clock_ms(0), "0:00.0");
    }

    #[test]
    fn formatting_truncates_sub_tenth_milliseconds() {
        // Truncation means the display never claims more time than remains.
        assert_eq!(ChessClock::format_clock_ms(199), "0:00.1");
        assert_eq!(ChessClock::format_clock_ms(1_299), "0:01.2");
        assert_eq!(ChessClock::format_clock_ms(24_399), "0:24.3");
        assert_eq!(ChessClock::format_clock_ms(29_998), "0:29.9");
    }

    #[test]
    fn free_and_associated_formatting_agree() {
        for ms in [0, 150, 1_000, 29_999, 30_000, 300_000] {
            assert_eq!(format_clock_ms(ms), ChessClock::format_clock_ms(ms));
        }
    }

    #[test]
    fn think_time_is_deterministic_for_the_same_inputs() {
        let first = simulated_bot_think_ms(1_800, false, true, 40, Some(120_000), 42);
        let second = simulated_bot_think_ms(1_800, false, true, 40, Some(120_000), 42);
        assert_eq!(first, second);
        assert!((RECAPTURE_THINK_MS.0..=RECAPTURE_THINK_MS.1).contains(&first));
    }

    #[test]
    fn think_time_book_range_is_varied() {
        let (low, high) = BOOK_THINK_MS;
        let mut smallest = u64::MAX;
        let mut largest = 0;
        for seed in 0..400_u64 {
            let value = simulated_bot_think_ms(1_500, true, false, 0, Some(300_000), seed);
            assert!(
                (low..=high).contains(&value),
                "book pacing {value} outside {low}..={high}"
            );
            smallest = smallest.min(value);
            largest = largest.max(value);
        }
        assert!(largest > smallest, "book pacing should vary with the seed");
    }

    #[test]
    fn think_time_recapture_range_is_varied() {
        let (low, high) = RECAPTURE_THINK_MS;
        let mut smallest = u64::MAX;
        let mut largest = 0;
        for seed in 0..400_u64 {
            let value = simulated_bot_think_ms(1_500, false, true, 0, Some(300_000), seed);
            assert!(
                (low..=high).contains(&value),
                "recapture pacing {value} outside {low}..={high}"
            );
            smallest = smallest.min(value);
            largest = largest.max(value);
        }
        assert!(
            largest > smallest,
            "recapture pacing should vary with the seed"
        );
    }

    #[test]
    fn think_time_normal_range_is_varied() {
        let (low, high) = NORMAL_THINK_MS;
        let mut smallest = u64::MAX;
        let mut largest = 0;
        for seed in 0..400_u64 {
            let value = simulated_bot_think_ms(1_500, false, false, 10, Some(300_000), seed);
            assert!(
                (low..=high).contains(&value),
                "normal pacing {value} outside {low}..={high}"
            );
            smallest = smallest.min(value);
            largest = largest.max(value);
        }
        assert!(
            largest > smallest,
            "normal pacing should vary with the seed"
        );
    }

    #[test]
    fn think_time_sharp_range_applies_at_the_gap_threshold() {
        let (low, high) = SHARP_THINK_MS;
        let mut smallest = u64::MAX;
        let mut largest = 0;
        for seed in 0..400_u64 {
            for gap in [SHARP_PV1_GAP_CP, 400, 2_500] {
                let value = simulated_bot_think_ms(1_500, false, false, gap, Some(300_000), seed);
                assert!(
                    (low..=high).contains(&value),
                    "sharp pacing {value} outside {low}..={high} for gap {gap}"
                );
                smallest = smallest.min(value);
                largest = largest.max(value);
            }
        }
        assert!(largest > smallest, "sharp pacing should vary with the seed");
    }

    #[test]
    fn think_time_negative_gap_is_not_sharp() {
        let (low, high) = NORMAL_THINK_MS;
        for seed in 0..200_u64 {
            let value = simulated_bot_think_ms(1_500, false, false, -75, Some(300_000), seed);
            assert!((low..=high).contains(&value), "negative gap pacing {value}");
        }
    }

    #[test]
    fn think_time_compresses_every_category_under_thirty_seconds() {
        let (low, high) = TROUBLE_THINK_MS;
        let categories = [
            (true, false, 0, "book"),
            (false, true, 0, "recapture"),
            (false, false, 400, "sharp"),
            (false, false, 0, "normal"),
        ];

        for (in_book, recapture, gap, label) in categories {
            for remaining in [Some(0_u64), Some(1), Some(1_500), Some(29_999)] {
                for seed in 0..120_u64 {
                    let value =
                        simulated_bot_think_ms(1_500, in_book, recapture, gap, remaining, seed);
                    assert!(
                        (low..=high).contains(&value),
                        "{label} pacing {value} outside {low}..={high} at {remaining:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn think_time_is_not_compressed_at_or_above_thirty_seconds() {
        let (low, high) = RECAPTURE_THINK_MS;
        let at_threshold = simulated_bot_think_ms(1_500, false, true, 0, Some(30_000), 7);
        assert!((low..=high).contains(&at_threshold));

        let unknown_remaining = simulated_bot_think_ms(1_500, false, true, 0, None, 7);
        assert!((low..=high).contains(&unknown_remaining));
        assert_eq!(unknown_remaining, at_threshold);
    }

    #[test]
    fn think_time_stronger_bots_do_not_think_longer() {
        let (low, high) = NORMAL_THINK_MS;
        for seed in 0..200_u64 {
            let strong = simulated_bot_think_ms(2_600, false, false, 0, Some(300_000), seed);
            let weak = simulated_bot_think_ms(800, false, false, 0, Some(300_000), seed);
            assert!((low..=high).contains(&strong), "strong pacing {strong}");
            assert!((low..=high).contains(&weak), "weak pacing {weak}");
            assert!(
                strong <= weak,
                "seed {seed}: strong pacing {strong} exceeded weak pacing {weak}"
            );
        }
    }

    #[test]
    fn think_time_elo_bias_holds_in_time_trouble_too() {
        let (low, high) = TROUBLE_THINK_MS;
        for seed in 0..200_u64 {
            let strong = simulated_bot_think_ms(2_900, false, false, 0, Some(4_000), seed);
            let weak = simulated_bot_think_ms(600, false, false, 0, Some(4_000), seed);
            assert!((low..=high).contains(&strong), "strong pacing {strong}");
            assert!((low..=high).contains(&weak), "weak pacing {weak}");
            assert!(strong <= weak);
        }
    }

    #[test]
    fn time_pressure_penalty_is_zero_at_or_above_sixty_seconds() {
        assert_eq!(time_pressure_elo_penalty(TIME_PRESSURE_FREE_MS), 0);
        assert_eq!(time_pressure_elo_penalty(60_001), 0);
        assert_eq!(time_pressure_elo_penalty(120_000), 0);
        assert_eq!(time_pressure_elo_penalty(u64::MAX), 0);
    }

    #[test]
    fn time_pressure_penalty_hits_documented_anchors() {
        assert_eq!(time_pressure_elo_penalty(40_000), 80);
        assert_eq!(time_pressure_elo_penalty(20_000), 180);
        assert_eq!(time_pressure_elo_penalty(8_000), 320);
        assert_eq!(
            time_pressure_elo_penalty(3_000),
            MAX_TIME_PRESSURE_ELO_PENALTY
        );
        assert_eq!(
            time_pressure_elo_penalty(2_999),
            MAX_TIME_PRESSURE_ELO_PENALTY
        );
        assert_eq!(time_pressure_elo_penalty(0), MAX_TIME_PRESSURE_ELO_PENALTY);
    }

    #[test]
    fn time_pressure_penalty_interpolates_between_anchors() {
        let fifty_seconds = time_pressure_elo_penalty(50_000);
        assert!(
            (1..80).contains(&fifty_seconds),
            "expected a small ramp penalty at 50s, got {fifty_seconds}"
        );

        let fourteen_seconds = time_pressure_elo_penalty(14_000);
        assert!(
            (180..320).contains(&fourteen_seconds),
            "expected an interpolated penalty at 14s, got {fourteen_seconds}"
        );

        let five_and_a_half_seconds = time_pressure_elo_penalty(5_500);
        assert!(
            (320..MAX_TIME_PRESSURE_ELO_PENALTY).contains(&five_and_a_half_seconds),
            "expected a high penalty at 5.5s, got {five_and_a_half_seconds}"
        );
    }

    #[test]
    fn time_pressure_penalty_is_pinned_at_maximum_under_three_seconds() {
        for remaining_ms in 0..3_000 {
            assert_eq!(
                time_pressure_elo_penalty(remaining_ms),
                MAX_TIME_PRESSURE_ELO_PENALTY,
                "penalty should be pinned at {remaining_ms} ms"
            );
        }
    }

    #[test]
    fn time_pressure_penalty_is_monotone_and_bounded() {
        let mut previous = time_pressure_elo_penalty(0);
        assert_eq!(previous, MAX_TIME_PRESSURE_ELO_PENALTY);

        let mut remaining_ms = 0;
        while remaining_ms <= 90_000 {
            let current = time_pressure_elo_penalty(remaining_ms);
            assert!(
                current <= previous,
                "penalty rose from {previous} to {current} at {remaining_ms} ms"
            );
            assert!(current <= MAX_TIME_PRESSURE_ELO_PENALTY);
            previous = current;
            remaining_ms += 137;
        }
        assert_eq!(previous, 0);
    }
}
