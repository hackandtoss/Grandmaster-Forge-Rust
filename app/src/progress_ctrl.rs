//! Progress page controller: gathers raw rows on a background thread, turns the
//! `forge_core::progress` aggregations into chart geometry, and fills `ProgressBridge`.

use crate::state::*;
use crate::*;
use db_manager::{civil_from_days, day_number};
use forge_core::progress::{self as prog, ClockGame, GameRow, Range};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;

const VIEW_W: f64 = 1000.0;
const VIEW_H: f64 = 200.0;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Everything the page needs, as plain rows (no database access past this point).
#[derive(Default)]
pub(crate) struct ProgressInputs {
    pub puzzle_events: Vec<(String, f64, bool)>,
    pub games: Vec<GameRow>,
    pub review_events: Vec<(String, i32)>,
    pub required_moves: Vec<Vec<i64>>,
    pub move_reviews: Vec<(i64, String, i32)>,
    pub timestamps: Vec<String>,
    /// (game date, clock data) for games with `%clk` comments and a known user side.
    pub clock_games: Vec<(String, ClockGame)>,
}

#[derive(Default, Debug, Clone, PartialEq)]
pub(crate) struct Chart {
    pub path: String,
    /// (fraction from left, fraction from top, hover text)
    pub dots: Vec<(f32, f32, String)>,
    pub yticks: Vec<(f32, String)>,
    pub xticks: Vec<(f32, String)>,
}

#[derive(Default, Debug, Clone, PartialEq)]
pub(crate) struct ProgressView {
    /// Headline tiles: (label, value, sub, trend "up" | "down" | "")
    pub kpis: Vec<[String; 4]>,
    /// (label, fraction, caption, has data) for opening / middlegame / endgame accuracy.
    pub acc_phases: Vec<(String, f32, String, bool)>,
    pub puzzle: Chart,
    pub puzzle_summary: String,
    pub acc_paths: [String; 4],
    pub acc: Chart,
    pub acc_legend: [String; 4],
    pub acc_summary: String,
    pub results: (i32, i32, i32),
    pub results_summary: String,
    /// (label, fraction, caption, has data)
    pub review_bars: Vec<(String, f32, String, bool)>,
    pub review_summary: String,
    pub mastered: Chart,
    pub mastered_summary: String,
    /// (week, weekday, level, tip, visible)
    pub heat_cells: Vec<(i32, i32, i32, String, bool)>,
    pub heat_weeks: i32,
    pub heat_months: Vec<(f32, String)>,
    pub heat_summary: String,
    pub streaks: (i32, i32),
    /// (label, value, tone)
    pub time_tiles: Vec<(String, String, String)>,
    pub time_takeaway: String,
}

/// `Dec 8` for a day number.
fn pretty_day(day: i64) -> String {
    let date = civil_from_days(day);
    let month: usize = date.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let d: u32 = date.get(8..10).and_then(|d| d.parse().ok()).unwrap_or(1);
    format!("{} {d}", MONTHS[month.clamp(1, 12) - 1])
}

fn frac(v: f64, lo: f64, hi: f64) -> f64 {
    if hi <= lo {
        0.5
    } else {
        ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
    }
}

/// Polyline in the 1000x200 viewbox; empty with fewer than two points.
pub(crate) fn polyline(points: &[(f64, f64)], x: (f64, f64), y: (f64, f64)) -> String {
    if points.len() < 2 {
        return String::new();
    }
    let mut out = String::new();
    for (i, (px, py)) in points.iter().enumerate() {
        let cx = frac(*px, x.0, x.1) * VIEW_W;
        let cy = (1.0 - frac(*py, y.0, y.1)) * VIEW_H;
        out.push_str(&format!(
            "{} {cx:.1} {cy:.1} ",
            if i == 0 { "M" } else { "L" }
        ));
    }
    out.trim_end().to_string()
}

fn dots(points: &[(f64, f64)], x: (f64, f64), y: (f64, f64)) -> Vec<(f32, f32, String)> {
    points
        .iter()
        .map(|(px, py)| {
            (
                frac(*px, x.0, x.1) as f32,
                (1.0 - frac(*py, y.0, y.1)) as f32,
                String::new(),
            )
        })
        .collect()
}

/// Dots with a hover text each (`tips` in the same order as `points`).
fn dots_with_tips(
    points: &[(f64, f64)],
    x: (f64, f64),
    y: (f64, f64),
    tips: impl IntoIterator<Item = String>,
) -> Vec<(f32, f32, String)> {
    dots(points, x, y)
        .into_iter()
        .zip(tips)
        .map(|((fx, fy, _), tip)| (fx, fy, tip))
        .collect()
}

/// Padded, rounded value range for a series (steps of 10).
pub(crate) fn nice_range(min: f64, max: f64) -> (f64, f64) {
    let pad = ((max - min) * 0.1).max(10.0);
    let lo = ((min - pad) / 10.0).floor() * 10.0;
    let hi = ((max + pad) / 10.0).ceil() * 10.0;
    (lo, hi)
}

/// Range and tick count with round tick values (steps of 5, 10, 20, 25, 50, 100, …),
/// at most five ticks, covering `min..max` with a little room.
pub(crate) fn nice_ticks(min: f64, max: f64) -> ((f64, f64), usize) {
    let (lo, hi) = nice_range(min, max);
    let span = (hi - lo).max(1.0);
    let step = [
        5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0,
    ]
    .into_iter()
    .find(|s| span / s <= 4.0)
    .unwrap_or(1000.0);
    let lo = (lo / step).floor() * step;
    let hi = (hi / step).ceil() * step;
    ((lo, hi), ((hi - lo) / step).round() as usize + 1)
}

fn y_ticks(lo: f64, hi: f64, n: usize, fmt: impl Fn(f64) -> String) -> Vec<(f32, String)> {
    (0..n)
        .map(|i| {
            let t = i as f64 / (n - 1) as f64;
            (t as f32, fmt(hi - t * (hi - lo)))
        })
        .collect()
}

fn x_ticks(x: (f64, f64), n: usize) -> Vec<(f32, String)> {
    (0..n)
        .map(|i| {
            let t = i as f64 / (n - 1) as f64;
            (t as f32, pretty_day((x.0 + t * (x.1 - x.0)).floor() as i64))
        })
        .collect()
}

fn pct(v: f64) -> String {
    format!("{:.0}%", v)
}

fn x_domain(start: Option<i64>, first_data: Option<f64>, today: i64) -> (f64, f64) {
    let lo = start
        .map(|s| s as f64)
        .or(first_data.map(f64::floor))
        .unwrap_or(today as f64 - 6.0);
    (lo.min(today as f64 - 1.0), today as f64 + 1.0)
}

pub(crate) fn build_view(inp: &ProgressInputs, today: &str, range: Range) -> ProgressView {
    let mut v = ProgressView::default();
    let Some(t) = day_number(today) else {
        return v;
    };
    let start = prog::range_start(today, range);

    // Puzzle rating.
    let pt = prog::puzzle_trend(&inp.puzzle_events, today, range);
    if let (Some(first), Some(end)) = (pt.points.first(), pt.end_rating) {
        let (mn, mx) = pt
            .points
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        let (yr, ny) = nice_ticks(mn, mx);
        let xr = x_domain(start, Some(first.0), t);
        let tips = pt
            .points
            .iter()
            .zip(&pt.results)
            .map(|((day, rating), ok)| {
                format!(
                    "{} · {rating:.0} · {}",
                    pretty_day(day.floor() as i64),
                    if *ok { "solved" } else { "missed" }
                )
            });
        v.puzzle = Chart {
            path: polyline(&pt.points, xr, yr),
            dots: dots_with_tips(&pt.points, xr, yr, tips),
            yticks: y_ticks(yr.0, yr.1, ny, |x| format!("{x:.0}")),
            xticks: x_ticks(xr, 4),
        };
        let delta = pt.delta().map_or(String::new(), |d| format!(" ({d:+.0})"));
        let rate = f64::from(pt.solved) / f64::from(pt.attempts) * 100.0;
        v.puzzle_summary = format!(
            "{end:.0}{delta} - {} attempt{}, {} solved",
            pt.attempts,
            if pt.attempts == 1 { "" } else { "s" },
            pct(rate)
        );
    } else {
        v.puzzle_summary = "No puzzle attempts in this range".to_string();
    }

    // Accuracy and results.
    let at = prog::accuracy_trend(&inp.games, today, range);
    let first_game = at
        .series
        .iter()
        .filter_map(|s| s.first())
        .map(|p| p.0)
        .reduce(f64::min);
    let xr = x_domain(start, first_game, t);
    let yr = (0.0, 100.0);
    for (i, s) in at.series.iter().enumerate() {
        v.acc_paths[i] = polyline(s, xr, yr);
    }
    let acc_tips = at.series[0]
        .iter()
        .zip(&at.games_per_point)
        .map(|((day, acc), n)| {
            format!(
                "{} · {} · {n} game{}",
                pretty_day(*day as i64),
                pct(*acc),
                if *n == 1 { "" } else { "s" }
            )
        });
    v.acc = Chart {
        path: String::new(),
        dots: dots_with_tips(&at.series[0], xr, yr, acc_tips),
        yticks: y_ticks(0.0, 100.0, 5, |x| format!("{x:.0}")),
        xticks: x_ticks(xr, 4),
    };
    let names = ["Overall", "Opening", "Middlegame", "Endgame"];
    for (i, name) in names.iter().enumerate() {
        v.acc_legend[i] = match at.average[i] {
            Some(a) => format!("{} {}", name, pct(a)),
            None => format!("{} -", name),
        };
    }
    v.acc_summary = match at.average[0] {
        Some(a) => format!(
            "{} average over {} analysed game{}",
            pct(a),
            at.analysed,
            if at.analysed == 1 { "" } else { "s" }
        ),
        None => format!(
            "{} game{}, none analysed yet",
            at.games,
            if at.games == 1 { "" } else { "s" }
        ),
    };
    v.acc_phases = names[1..]
        .iter()
        .enumerate()
        .map(|(i, name)| match at.average[i + 1] {
            Some(a) => (name.to_string(), (a / 100.0) as f32, pct(a), true),
            None => (name.to_string(), 0.0, String::new(), false),
        })
        .collect();
    v.results = (at.wins as i32, at.draws as i32, at.losses as i32);
    v.results_summary = if at.wins + at.draws + at.losses == 0 {
        "No finished games".to_string()
    } else {
        format!("{} W  {} D  {} L", at.wins, at.draws, at.losses)
    };

    // Repertoire review pass rate per week.
    let weeks = prog::review_pass_weekly(&inp.review_events, today, range);
    let (total, passed) = weeks
        .iter()
        .fold((0, 0), |(a, b), w| (a + w.reviews, b + w.passes));
    v.review_bars = weeks
        .iter()
        .map(|w| {
            let day = day_number(&w.week_start).unwrap_or(0);
            (
                pretty_day(day),
                w.rate().unwrap_or(0.0) as f32,
                if w.reviews > 0 {
                    format!(
                        "{} · {}/{}",
                        pct(w.rate().unwrap_or(0.0) * 100.0),
                        w.passes,
                        w.reviews
                    )
                } else {
                    String::new()
                },
                w.reviews > 0,
            )
        })
        .collect();
    v.review_summary = if total == 0 {
        "No reviews in this range".to_string()
    } else {
        format!(
            "{} pass rate - {passed} of {total} reviews recalled",
            pct(f64::from(passed) / f64::from(total) * 100.0)
        )
    };

    // Lines mastered.
    let days = prog::move_mastery_days(&inp.move_reviews);
    let mt = prog::mastered_trend(&inp.required_moves, &days, today, range);
    if mt.now > 0 && mt.points.len() >= 2 {
        let top = mt.points.iter().map(|p| p.1).fold(1.0, f64::max).ceil();
        let xr = (mt.points[0].0, t as f64 + 1.0);
        let yr = (0.0, top);
        let changes: Vec<(f64, f64)> = mt
            .points
            .iter()
            .enumerate()
            .filter(|(i, p)| *i == mt.points.len() - 1 || (*i > 0 && p.1 != mt.points[i - 1].1))
            .map(|(_, p)| *p)
            .collect();
        v.mastered = Chart {
            path: polyline(&mt.points, xr, yr),
            dots: dots(&changes, xr, yr),
            yticks: y_ticks(0.0, top, 3, |x| format!("{x:.0}")),
            xticks: x_ticks(xr, 4),
        };
    }
    v.mastered_summary = format!("{} of {} lines mastered", mt.now, mt.lines_tracked);

    // Training time.
    let minutes = prog::daily_minutes(&inp.timestamps);
    let (current, best) = prog::streaks(&prog::active_days(&minutes), today);
    v.streaks = (current as i32, best as i32);
    let (cells, nweeks) = prog::heatmap(&minutes, today, range);
    v.heat_weeks = nweeks as i32;
    let mut last_month = String::new();
    for c in cells.iter().filter(|c| c.weekday == 0) {
        let month = c.date.get(5..7).unwrap_or("").to_string();
        if month != last_month {
            let m: usize = month.parse().unwrap_or(1);
            v.heat_months
                .push((c.week as f32, MONTHS[m.clamp(1, 12) - 1].to_string()));
            last_month = month;
        }
    }
    v.heat_cells = cells
        .iter()
        .map(|c| {
            let day = day_number(&c.date).unwrap_or(0);
            let tip = format!(
                "{} {}: {}",
                WEEKDAYS[c.weekday.min(6)],
                pretty_day(day),
                if c.minutes < 0.5 {
                    "no training".to_string()
                } else {
                    format!("{:.0} min", c.minutes.max(1.0))
                }
            );
            (
                c.week as i32,
                c.weekday as i32,
                i32::from(c.level),
                tip,
                c.visible,
            )
        })
        .collect();
    let shown: Vec<_> = cells
        .iter()
        .filter(|c| c.visible && start.is_none_or(|s| day_number(&c.date).unwrap_or(0) >= s))
        .collect();
    let total_min: f64 = shown.iter().map(|c| c.minutes).sum();
    let active = shown.iter().filter(|c| c.minutes >= 0.5).count();
    v.heat_summary = format!(
        "{:.0} min over {active} active day{}",
        total_min,
        if active == 1 { "" } else { "s" }
    );

    // Time management.
    let clock: Vec<ClockGame> = inp
        .clock_games
        .iter()
        .filter(|(d, _)| day_number(d).is_some_and(|d| d <= t && start.is_none_or(|s| d >= s)))
        .map(|(_, g)| g.clone())
        .collect();
    let ts = prog::analyze_clocks(&clock);
    let secs = |o: Option<f64>| o.map_or("-".to_string(), |s| format!("{s:.0}s"));
    let rate = |o: Option<f64>| o.map_or("-".to_string(), |r| pct(r * 100.0));
    let low_share = ts.low_time_share();
    v.time_tiles = vec![
        ("Opening per move".into(), secs(ts.avg_secs[0]), "".into()),
        (
            "Middlegame per move".into(),
            secs(ts.avg_secs[1]),
            "".into(),
        ),
        ("Endgame per move".into(), secs(ts.avg_secs[2]), "".into()),
        (
            format!(
                "Games under 10% time ({} with clocks)",
                ts.games_with_clocks
            ),
            rate(low_share),
            if low_share.is_some_and(|s| s > 0.0) {
                "bad"
            } else {
                ""
            }
            .into(),
        ),
        (
            "Blunders when low on time".into(),
            rate(ts.low_blunder_rate()),
            if ts.low_blunder_rate() > ts.normal_blunder_rate() {
                "bad"
            } else {
                ""
            }
            .into(),
        ),
        (
            "Blunders otherwise".into(),
            rate(ts.normal_blunder_rate()),
            "".into(),
        ),
    ];
    v.time_takeaway = prog::time_takeaway(&ts);

    // Headline numbers.
    let kpi = |label: &str, value: String, sub: String, trend: &str| {
        [label.to_string(), value, sub, trend.to_string()]
    };
    let finished = at.wins + at.draws + at.losses;
    v.kpis = vec![
        match (pt.end_rating, pt.delta()) {
            (Some(end), Some(d)) => kpi(
                "Puzzle rating",
                format!("{end:.0}"),
                format!("{d:+.0} in this range"),
                if d > 0.5 {
                    "up"
                } else if d < -0.5 {
                    "down"
                } else {
                    ""
                },
            ),
            (Some(end), None) => kpi("Puzzle rating", format!("{end:.0}"), String::new(), ""),
            _ => kpi(
                "Puzzle rating",
                "–".into(),
                "no puzzles in this range".into(),
                "",
            ),
        },
        kpi(
            "Puzzles solved",
            if pt.attempts > 0 {
                format!("{} of {}", pt.solved, pt.attempts)
            } else {
                "–".into()
            },
            if pt.attempts > 0 {
                format!(
                    "{} solved",
                    pct(f64::from(pt.solved) * 100.0 / f64::from(pt.attempts))
                )
            } else {
                String::new()
            },
            "",
        ),
        kpi(
            "Game accuracy",
            at.average[0].map_or("–".into(), pct),
            format!(
                "{} analysed game{}",
                at.analysed,
                if at.analysed == 1 { "" } else { "s" }
            ),
            "",
        ),
        kpi(
            "Game score",
            if finished > 0 {
                pct((f64::from(at.wins) + 0.5 * f64::from(at.draws)) * 100.0 / f64::from(finished))
            } else {
                "–".into()
            },
            format!("{}W {}D {}L", at.wins, at.draws, at.losses),
            "",
        ),
        kpi(
            "Repertoire recall",
            if total > 0 {
                pct(f64::from(passed) * 100.0 / f64::from(total))
            } else {
                "–".into()
            },
            format!("{passed} of {total} reviews"),
            "",
        ),
        kpi(
            "Training time",
            format!("{total_min:.0} min"),
            format!(
                "streak {current} day{} · best {best}",
                if current == 1 { "" } else { "s" }
            ),
            "",
        ),
    ];
    v
}

/// Read every row the page needs (own short-lived connection; no UI state touched).
fn gather(db_path: &str) -> Result<ProgressInputs, String> {
    let db = crate::util::open_thread_db(db_path)?;
    let lichess = db
        .get_setting("lichess_username")
        .ok()
        .flatten()
        .unwrap_or_default();
    let chesscom = db
        .get_setting("chesscom_username")
        .ok()
        .flatten()
        .unwrap_or_default();
    let user_white = |white: &str, black: &str| {
        crate::dashboard_ctrl::resolve_game_user_side(white, black, &lichess, &chesscom)
            .map(|s| s == "White")
    };
    let mut inp = ProgressInputs {
        puzzle_events: db.puzzle_rating_history()?,
        review_events: db.repertoire_review_history()?,
        required_moves: db.line_required_moves()?,
        move_reviews: db.repertoire_move_reviews()?,
        timestamps: db.training_timestamps()?,
        ..Default::default()
    };
    for g in db.games_for_progress()? {
        let Some(date) = g
            .played_at
            .as_deref()
            .and_then(|d| d.get(..10))
            .map(str::to_string)
        else {
            continue;
        };
        let side = user_white(&g.white, &g.black);
        inp.games.push(GameRow {
            date,
            outcome: g.result.as_deref().and_then(|r| prog::outcome_for(r, side)),
            accuracy: g.accuracy,
        });
    }
    for g in db.games_with_clocks()? {
        let (Some(date), Some(white)) = (
            g.played_at
                .as_deref()
                .and_then(|d| d.get(..10))
                .map(str::to_string),
            user_white(&g.white, &g.black),
        ) else {
            continue;
        };
        let parsed = pgn_processor::parse_pgn(&g.pgn);
        let classes = db
            .get_positions_for_game(&g.id)?
            .into_iter()
            .map(|p| (p.ply, p.mistake_class))
            .collect();
        inp.clock_games.push((
            date,
            ClockGame {
                pgn: g.pgn.clone(),
                user_white: white,
                classes,
                fens: pgn_processor::game_to_fen_and_uci_from_fen(
                    &parsed.moves,
                    parsed.headers.get("FEN").map(String::as_str),
                )
                .map(|rows| rows.into_iter().map(|(fen, _)| fen).collect())
                .unwrap_or_default(),
                move_count: parsed.moves.len(),
                time_control: parsed.headers.get("TimeControl").cloned(),
            },
        ));
    }
    Ok(inp)
}

fn tick_model(t: &[(f32, String)]) -> ModelRc<ChartTick> {
    ModelRc::from(Rc::new(VecModel::from(
        t.iter()
            .map(|(f, l)| ChartTick {
                frac: *f,
                label: SharedString::from(l.as_str()),
            })
            .collect::<Vec<_>>(),
    )))
}

fn dot_model(d: &[(f32, f32, String)]) -> ModelRc<ChartDot> {
    ModelRc::from(Rc::new(VecModel::from(
        d.iter()
            .map(|(x, y, tip)| ChartDot {
                fx: *x,
                fy: *y,
                tip: tip.as_str().into(),
            })
            .collect::<Vec<_>>(),
    )))
}

fn apply(app: &AppWindow, v: &ProgressView) {
    let b = app.global::<ProgressBridge>();
    b.set_puzzle_path(v.puzzle.path.as_str().into());
    b.set_puzzle_dots(dot_model(&v.puzzle.dots));
    b.set_puzzle_yticks(tick_model(&v.puzzle.yticks));
    b.set_puzzle_xticks(tick_model(&v.puzzle.xticks));
    b.set_puzzle_summary(v.puzzle_summary.as_str().into());

    b.set_kpis(ModelRc::from(Rc::new(VecModel::from(
        v.kpis
            .iter()
            .map(|[label, value, sub, trend]| KpiTile {
                label: label.into(),
                value: value.into(),
                sub: sub.into(),
                trend: trend.into(),
            })
            .collect::<Vec<_>>(),
    ))));
    b.set_acc_phases(ModelRc::from(Rc::new(VecModel::from(
        v.acc_phases
            .iter()
            .map(|(l, f, c, h)| BarItem {
                label: l.into(),
                frac: *f,
                caption: c.into(),
                has_data: *h,
            })
            .collect::<Vec<_>>(),
    ))));
    // One accuracy line (overall); the phases are bars.
    let paths: Vec<SharedString> = v.acc_paths[..1].iter().map(|p| p.as_str().into()).collect();
    b.set_acc_paths(ModelRc::from(Rc::new(VecModel::from(paths))));
    b.set_acc_dots(dot_model(&v.acc.dots));
    b.set_acc_yticks(tick_model(&v.acc.yticks));
    b.set_acc_xticks(tick_model(&v.acc.xticks));
    let legend: Vec<SharedString> = v.acc_legend.iter().map(|p| p.as_str().into()).collect();
    b.set_acc_legend(ModelRc::from(Rc::new(VecModel::from(legend))));
    b.set_acc_summary(v.acc_summary.as_str().into());
    b.set_wins(v.results.0);
    b.set_draws(v.results.1);
    b.set_losses(v.results.2);
    b.set_results_summary(v.results_summary.as_str().into());

    let bars: Vec<BarItem> = v
        .review_bars
        .iter()
        .map(|(l, f, c, h)| BarItem {
            label: l.as_str().into(),
            frac: *f,
            caption: c.as_str().into(),
            has_data: *h,
        })
        .collect();
    b.set_review_bars(ModelRc::from(Rc::new(VecModel::from(bars))));
    b.set_review_summary(v.review_summary.as_str().into());
    b.set_mastered_path(v.mastered.path.as_str().into());
    b.set_mastered_dots(dot_model(&v.mastered.dots));
    b.set_mastered_yticks(tick_model(&v.mastered.yticks));
    b.set_mastered_xticks(tick_model(&v.mastered.xticks));
    b.set_mastered_summary(v.mastered_summary.as_str().into());

    let cells: Vec<HeatCellItem> = v
        .heat_cells
        .iter()
        .map(|(w, d, l, tip, vis)| HeatCellItem {
            week: *w,
            weekday: *d,
            level: *l,
            tip: tip.as_str().into(),
            visible: *vis,
        })
        .collect();
    b.set_heat_cells(ModelRc::from(Rc::new(VecModel::from(cells))));
    b.set_heat_weeks(v.heat_weeks);
    b.set_heat_month_labels(tick_model(&v.heat_months));
    b.set_heat_summary(v.heat_summary.as_str().into());
    b.set_streak_current(v.streaks.0);
    b.set_streak_best(v.streaks.1);

    let tiles: Vec<StatTile> = v
        .time_tiles
        .iter()
        .map(|(l, val, tone)| StatTile {
            label: l.as_str().into(),
            value: val.as_str().into(),
            tone: tone.as_str().into(),
        })
        .collect();
    b.set_time_tiles(ModelRc::from(Rc::new(VecModel::from(tiles))));
    b.set_time_takeaway(v.time_takeaway.as_str().into());
}

fn spawn_refresh(app: &AppWindow, db_path: &str) {
    let range = Range::from_key(app.global::<ProgressBridge>().get_range().as_str());
    let weak = app.as_weak();
    let db_path = db_path.to_string();
    std::thread::spawn(move || {
        let today = forge_core::tree::local_now_str();
        let view = gather(&db_path).map(|inp| build_view(&inp, &today, range));
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            match view {
                Ok(v) => apply(&app, &v),
                Err(e) => eprintln!("progress: could not load data: {e}"),
            }
        });
    });
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let bridge = app.global::<ProgressBridge>();
    {
        let weak = app.as_weak();
        let db_path = ctx.db_path.clone();
        bridge.on_refresh(move || {
            if let Some(app) = weak.upgrade() {
                spawn_refresh(&app, &db_path);
            }
        });
    }
    {
        let weak = app.as_weak();
        let db_path = ctx.db_path.clone();
        bridge.on_set_range(move |key| {
            if let Some(app) = weak.upgrade() {
                app.global::<ProgressBridge>()
                    .set_range(SharedString::from(Range::from_key(key.as_str()).key()));
                spawn_refresh(&app, &db_path);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    /// Manual: `FORGE_DB=<copy> cargo test -p app dump_real_db -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn dump_real_db() {
        let path = std::env::var("FORGE_DB").expect("FORGE_DB");
        let today = forge_core::tree::local_now_str();
        let inp = gather(&path).unwrap();
        for r in [Range::Weeks4, Range::Months3, Range::All] {
            println!(
                "=== {r:?} ===
{:#?}",
                build_view(&inp, &today, r)
            );
        }
        let mut db = crate::util::open_thread_db(&path).unwrap();
        db.ensure_progress_tables().unwrap();
        let v = crate::plan_ctrl::evaluate(
            &mut db,
            &today,
            &forge_core::tree::utc_timestamp_str(),
            Some("fork"),
        )
        .unwrap();
        println!(
            "=== PLAN ===
{v:#?}"
        );
    }

    use super::*;

    #[test]
    fn polyline_scales_into_the_viewbox() {
        let p = polyline(
            &[(0.0, 0.0), (5.0, 50.0), (10.0, 100.0)],
            (0.0, 10.0),
            (0.0, 100.0),
        );
        assert_eq!(p, "M 0.0 200.0 L 500.0 100.0 L 1000.0 0.0");
        assert_eq!(polyline(&[(1.0, 1.0)], (0.0, 2.0), (0.0, 2.0)), "");
        // Values outside the domain clamp to the frame.
        assert_eq!(
            polyline(&[(-5.0, 500.0), (50.0, -9.0)], (0.0, 10.0), (0.0, 100.0)),
            "M 0.0 0.0 L 1000.0 200.0"
        );
    }

    #[test]
    fn nice_range_pads_and_rounds() {
        assert_eq!(nice_range(1500.0, 1500.0), (1490.0, 1510.0));
        let (lo, hi) = nice_range(1480.0, 1620.0);
        assert!(lo <= 1480.0 - 10.0 && hi >= 1620.0 + 10.0);
        assert_eq!(lo % 10.0, 0.0);
    }

    #[test]
    fn nice_ticks_are_round() {
        let ((lo, hi), n) = nice_ticks(1483.0, 1510.0);
        assert_eq!((lo, hi, n), (1460.0, 1520.0, 4));
        let ((lo, hi), n) = nice_ticks(1500.0, 1500.0);
        assert_eq!((lo, hi, n), (1490.0, 1510.0, 5));
    }

    #[test]
    fn ticks_run_top_to_bottom() {
        let y = y_ticks(0.0, 100.0, 5, |v| format!("{v:.0}"));
        assert_eq!(y[0], (0.0, "100".to_string()));
        assert_eq!(y[4], (1.0, "0".to_string()));
        let x = x_ticks(
            (
                day_number("2026-12-01").unwrap() as f64,
                day_number("2026-12-09").unwrap() as f64,
            ),
            3,
        );
        assert_eq!(x[0].1, "Dec 1");
        assert_eq!(x[2].1, "Dec 9");
    }

    #[test]
    fn empty_inputs_give_friendly_summaries() {
        let v = build_view(&ProgressInputs::default(), "2026-12-08", Range::Weeks4);
        assert_eq!(v.puzzle_summary, "No puzzle attempts in this range");
        assert_eq!(v.review_summary, "No reviews in this range");
        assert_eq!(v.results_summary, "No finished games");
        assert_eq!(v.heat_weeks, 5);
        assert_eq!(v.heat_cells.len(), 35);
        assert!(v.time_takeaway.starts_with("No clock data yet"));
        assert_eq!(v.time_tiles.len(), 6);
        assert_eq!(v.streaks, (0, 0));
        assert_eq!(v.mastered_summary, "0 of 0 lines mastered");
    }

    #[test]
    fn view_reflects_data() {
        let inp = ProgressInputs {
            puzzle_events: vec![
                ("2026-12-05T10:00:00Z".into(), 1500.0, true),
                ("2026-12-06T10:00:00Z".into(), 1520.0, true),
                ("2026-12-07T10:00:00Z".into(), 1505.0, false),
            ],
            games: vec![GameRow {
                date: "2026-12-06".into(),
                outcome: Some(prog::Outcome::Win),
                accuracy: [Some(80.0), Some(90.0), None, None],
            }],
            review_events: vec![
                ("2026-12-07T10:00:00Z".into(), 3),
                ("2026-12-08T10:00:00Z".into(), 1),
            ],
            timestamps: vec!["2026-12-08T10:00:00Z".into(), "2026-12-07T10:00:00Z".into()],
            ..Default::default()
        };
        let v = build_view(&inp, "2026-12-08", Range::Weeks4);
        assert_eq!(v.puzzle_summary, "1505 (+5) - 3 attempts, 67% solved");
        assert!(v.puzzle.path.starts_with("M "));
        assert_eq!(v.puzzle.dots.len(), 3);
        assert_eq!(v.acc_summary, "80% average over 1 analysed game");
        assert_eq!(v.acc_legend[1], "Opening 90%");
        assert_eq!(v.acc_legend[3], "Endgame -");
        assert_eq!(v.results, (1, 0, 0));
        assert_eq!(v.review_summary, "50% pass rate - 1 of 2 reviews recalled");
        assert_eq!(v.streaks, (2, 2));
        assert_eq!(v.heat_summary, "2 min over 2 active days");
    }
}
