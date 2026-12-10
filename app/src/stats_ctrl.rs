//! Player Stats page: ratings from Chess.com and Lichess (fetched at most every few
//! hours, or on Refresh), Forge's own puzzle, game and endgame numbers, and the
//! mistake patterns found by clustering the user's mistakes (`forge_core::patterns`).

use crate::util::{build_http_runtime, open_thread_db};
use crate::*;
use db_manager::{PlatformRating, PuzzleSolveStats, ReviewedMove, ThemeStat};
use forge_core::patterns::{self, MistakeSample, Pattern};
use forge_core::progress::{self as prog, GameRow, Range};
use forge_core::risk::{self, RiskModel, RiskSample, TreeParams};
use forge_core::skills::{self, SkillEstimate, SkillEvidence};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;

/// Ratings older than this are fetched again when the page opens.
const STALE_HOURS: i64 = 6;

/// Everything the page shows, read on a background thread.
#[derive(Default)]
pub(crate) struct StatsInputs {
    pub ratings: Vec<PlatformRating>,
    pub forge_puzzle_rating: Option<i32>,
    pub puzzle_attempts: u32,
    pub solves: PuzzleSolveStats,
    pub themes: Vec<ThemeStat>,
    pub games: Vec<GameRow>,
    /// User's mistakes (Mistake / Blunder / Miss) and the number of analysed games.
    pub mistakes: Vec<MistakeSample>,
    pub analysed_games: usize,
    pub games_below_depth_12: usize,
    pub analysed_depth_games: usize,
    pub mixed_analysis_depths: bool,
    pub user_moves: usize,
    /// Every reviewed move of the user's, for the blunder-risk tree.
    pub risk_samples: Vec<RiskSample>,
    /// Sites the user has a username for ("chesscom", "lichess").
    pub platforms: Vec<&'static str>,
    /// (drills, mastered, passed with help, attempts, average best accuracy)
    pub endgames: (usize, usize, usize, u32, Option<f32>),
    /// Right repertoire-drill answers and unassisted endgame passes: (successes, trials).
    pub drill_answers: (u32, u32),
    pub endgame_passes: (u32, u32),
}

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct StatsView {
    /// (mode, chess.com, sub, lichess, sub, forge, sub)
    pub ratings: Vec<[String; 7]>,
    pub ratings_status: String,
    /// (label, value, sub)
    pub puzzle_tiles: Vec<[String; 3]>,
    /// (name, fraction, value, sub)
    pub themes: Vec<(String, f32, String, String)>,
    pub themes_note: String,
    pub game_tiles: Vec<[String; 3]>,
    pub endgame_tiles: Vec<[String; 3]>,
    pub patterns: Vec<Pattern>,
    pub patterns_note: String,
    pub risk: Option<RiskModel>,
    pub risk_note: String,
    pub skills: Vec<SkillEstimate>,
}

fn tile(label: &str, value: impl Into<String>, sub: impl Into<String>) -> [String; 3] {
    [label.to_string(), value.into(), sub.into()]
}

fn pct(v: f64) -> String {
    format!("{v:.0}%")
}

/// "best 1010 · 40W 35L 5D" / "120 games · +12" / "provisional".
fn rating_sub(r: &PlatformRating) -> String {
    let mut bits = Vec::new();
    if let Some(best) = r.best.filter(|b| *b != r.rating) {
        bits.push(format!("best {best}"));
    }
    if let Some((w, l, d)) = r.record {
        bits.push(format!("{w}W {l}L {d}D"));
    } else if let Some(g) = r.games {
        bits.push(if r.mode == "storm" {
            format!("best score · {g} runs")
        } else {
            format!("{g} games")
        });
    }
    if let Some(p) = r.progress.filter(|p| *p != 0) {
        bits.push(format!("{p:+} recently"));
    }
    if r.provisional {
        bits.push("provisional".to_string());
    }
    bits.join(" · ")
}

/// Ratings table rows: one per mode either site (or Forge) has.
pub(crate) fn rating_rows(
    ratings: &[PlatformRating],
    forge_puzzle: Option<i32>,
) -> Vec<[String; 7]> {
    let find = |platform: &str, mode: &str| {
        ratings
            .iter()
            .find(|r| r.platform == platform && r.mode == mode)
            .map(|r| (r.rating.to_string(), rating_sub(r)))
            .unwrap_or_default()
    };
    let rows: [(&str, &str, &str); 7] = [
        ("Bullet", "bullet", "bullet"),
        ("Blitz", "blitz", "blitz"),
        ("Rapid", "rapid", "rapid"),
        ("Classical", "", "classical"),
        ("Daily / correspondence", "daily", "correspondence"),
        ("Puzzles", "puzzles", "puzzle"),
        ("Puzzle Rush / Storm", "puzzle rush", "storm"),
    ];
    let mut out = Vec::new();
    for (label, cc, li) in rows {
        let (c, csub) = if cc.is_empty() {
            Default::default()
        } else {
            find("chesscom", cc)
        };
        let (l, lsub) = find("lichess", li);
        let (f, fsub) = if li == "puzzle" {
            forge_puzzle.map_or(("".into(), "".into()), |r| {
                (r.to_string(), "Puzzle Trainer".into())
            })
        } else {
            Default::default()
        };
        if li == "puzzle" || !c.is_empty() || !l.is_empty() {
            let csub = if cc == "puzzles" && !c.is_empty() {
                "highest (Chess.com shows no current)".to_string()
            } else {
                csub
            };
            let csub = if cc == "puzzle rush" && !c.is_empty() {
                "best score".to_string()
            } else {
                csub
            };
            out.push([label.to_string(), c, csub, l, lsub, f, fsub]);
        }
    }
    out
}

fn clock(secs: f64) -> String {
    crate::puzzle_run::clock(secs.round().max(0.0) as u64)
}

pub(crate) fn build_view(inp: &StatsInputs) -> StatsView {
    let mut v = StatsView {
        ratings: rating_rows(&inp.ratings, inp.forge_puzzle_rating),
        ..Default::default()
    };

    // Puzzles.
    let s = &inp.solves;
    let clean = if s.finished > 0 {
        pct(f64::from(s.first_try) * 100.0 / f64::from(s.finished))
    } else {
        "–".into()
    };
    v.puzzle_tiles = vec![
        tile(
            "Forge puzzle rating",
            inp.forge_puzzle_rating
                .map_or("–".into(), |r| r.to_string()),
            format!("{} rated attempts", inp.puzzle_attempts),
        ),
        tile(
            "Puzzles finished",
            s.finished.to_string(),
            format!(
                "{} solved, {} shown",
                s.solved,
                s.finished - s.solved.min(s.finished)
            ),
        ),
        tile(
            "Clean solves",
            clean,
            format!("{} with no wrong move", s.first_try),
        ),
        tile(
            "Move accuracy",
            s.move_accuracy.map_or("–".into(), |a| pct(f64::from(a))),
            "right moves of all moves played",
        ),
        tile(
            "Average solve time",
            s.avg_solve_seconds
                .map_or("–".into(), |a| clock(f64::from(a))),
            "solved puzzles",
        ),
        tile(
            "Fastest solve",
            s.fastest_seconds
                .map_or("–".into(), |a| clock(f64::from(a))),
            "",
        ),
        tile(
            "Waiting for a retry",
            s.missed_open.to_string(),
            "missed, not yet solved cleanly",
        ),
    ];
    let themed: Vec<&ThemeStat> = inp
        .themes
        .iter()
        .filter(|t| t.attempts >= 2)
        .take(10)
        .collect();
    v.themes = themed
        .iter()
        .map(|t| {
            let rate = f64::from(t.solved) / f64::from(t.attempts.max(1));
            (
                forge_core::puzzle_themes::theme_name(&t.theme),
                rate as f32,
                pct(rate * 100.0),
                format!("{} of {}", t.solved, t.attempts),
            )
        })
        .collect();
    v.themes_note = if v.themes.is_empty() {
        String::new()
    } else {
        "Your most played themes (2+ attempts)".into()
    };

    // Games.
    let at = prog::accuracy_trend(&inp.games, &forge_core::tree::local_now_str(), Range::All);
    let finished = at.wins + at.draws + at.losses;
    let acc = |i: usize| at.average[i].map_or("–".into(), pct);
    v.game_tiles = vec![
        tile(
            "Games",
            at.games.to_string(),
            if inp.mixed_analysis_depths && inp.analysed_depth_games > 0 {
                format!(
                    "{} of {} games analysed below depth 12",
                    inp.games_below_depth_12, inp.analysed_depth_games
                )
            } else {
                format!("{} analysed", at.analysed)
            },
        ),
        tile(
            "Score",
            if finished > 0 {
                pct((f64::from(at.wins) + 0.5 * f64::from(at.draws)) * 100.0 / f64::from(finished))
            } else {
                "–".into()
            },
            format!("{}W {}D {}L", at.wins, at.draws, at.losses),
        ),
        tile("Accuracy", acc(0), "average over analysed games"),
        tile(
            "Mistakes per game",
            if inp.analysed_games > 0 {
                format!(
                    "{:.1}",
                    inp.mistakes.len() as f64 / inp.analysed_games as f64
                )
            } else {
                "–".into()
            },
            "mistakes, blunders and misses",
        ),
        tile("Opening accuracy", acc(1), ""),
        tile("Middlegame accuracy", acc(2), ""),
        tile("Endgame accuracy", acc(3), ""),
        tile(
            "Mistake rate",
            if inp.user_moves > 0 {
                pct(inp.mistakes.len() as f64 * 100.0 / inp.user_moves as f64)
            } else {
                "–".into()
            },
            format!("of {} reviewed moves", inp.user_moves),
        ),
    ];

    // Endgames.
    let (drills, mastered, helped, attempts, best) = inp.endgames;
    v.endgame_tiles = vec![
        tile(
            "Mastered",
            format!("{mastered} of {drills}"),
            "no hints or takebacks",
        ),
        tile("Passed with help", helped.to_string(), "not yet mastered"),
        tile("Attempts", attempts.to_string(), ""),
        tile(
            "Best accuracy",
            best.map_or("–".into(), |b| pct(f64::from(b))),
            "average of your best runs",
        ),
    ];

    // Mistake patterns.
    v.patterns = patterns::find_patterns(&inp.mistakes);
    v.patterns_note = if v.patterns.is_empty() {
        format!("{} mistakes so far", inp.mistakes.len())
    } else {
        format!(
            "{} of your mistakes from {} analysed games, grouped by k-means clustering",
            inp.mistakes.len(),
            inp.analysed_games
        )
    };

    // When mistakes happen: a small decision tree over every reviewed move.
    v.risk = risk::train_risk_model(&inp.risk_samples, &TreeParams::default())
        .filter(RiskModel::enough_data);
    v.skills = skills::estimate_skills(&skill_evidence(inp));
    v.risk_note = match &v.risk {
        None => format!(
            "{} of your moves reviewed so far; this needs {} moves from {} games with {} mistakes",
            inp.risk_samples.len(),
            risk::MIN_RISK_SAMPLES,
            risk::MIN_RISK_GAMES,
            risk::MIN_RISK_MISTAKES
        ),
        Some(m) => {
            let check = match m.cv_auc {
                Some(a) if a >= 0.6 => format!(" · checked on unseen games: AUC {a:.2}"),
                Some(a) => format!(" · checked on unseen games: AUC {a:.2}, a weak signal"),
                None => String::new(),
            };
            format!(
                "Decision tree over {} of your moves from {} games · usually {} are mistakes{check}",
                m.samples,
                m.games,
                pct(m.base_rate * 100.0)
            )
        }
    };
    v
}

/// Every reviewed move the user played, labelled by whether it was a mistake.
pub(crate) fn risk_samples(
    moves: &[ReviewedMove],
    lichess: &str,
    chesscom: &str,
) -> Vec<RiskSample> {
    moves
        .iter()
        .filter_map(|m| {
            let side = crate::dashboard_ctrl::resolve_game_user_side(
                &m.white, &m.black, lichess, chesscom,
            )?;
            let user_white = side == "White";
            ((m.ply % 2 == 1) == user_white).then(|| {
                risk::risk_sample(
                    &m.game_id,
                    &m.fen,
                    &m.played_move,
                    m.ply as u32,
                    m.eval_before,
                    user_white,
                    matches!(m.mistake_class.as_str(), "Mistake" | "Blunder" | "Miss"),
                )
            })
        })
        .collect()
}

/// The user's mistakes as samples, plus (analysed games, the user's reviewed moves).
pub(crate) fn mistake_samples(
    moves: &[ReviewedMove],
    lichess: &str,
    chesscom: &str,
) -> (Vec<MistakeSample>, usize, usize) {
    let mut games = std::collections::HashSet::new();
    let mut user_moves = 0;
    let mut out = Vec::new();
    // Phase per game in ply order (never goes back), matching the accuracy stats.
    let keyed: Vec<(&str, i64, &str)> = moves
        .iter()
        .map(|m| (m.game_id.as_str(), m.ply, m.fen.as_str()))
        .collect();
    let phases = forge_core::phase::phases_for_rows(&keyed);
    for (m, phase) in moves.iter().zip(phases) {
        let Some(side) =
            crate::dashboard_ctrl::resolve_game_user_side(&m.white, &m.black, lichess, chesscom)
        else {
            continue;
        };
        let user_white = side == "White";
        // Odd plies are White's moves.
        if (m.ply % 2 == 1) != user_white {
            continue;
        }
        games.insert(m.game_id.clone());
        user_moves += 1;
        if !matches!(m.mistake_class.as_str(), "Mistake" | "Blunder" | "Miss") {
            continue;
        }
        let eval = f64::from(m.eval_before.unwrap_or(0));
        out.push(MistakeSample {
            game_id: m.game_id.clone(),
            ply: m.ply,
            move_number: ((m.ply + 1) / 2) as f64,
            material: patterns::fen_material(&m.fen),
            phase,
            eval_before: if user_white { eval } else { -eval },
            loss: f64::from(m.centipawn_loss.max(0)).min(patterns::LOSS_CAP),
            theme: m.tactical_theme.clone(),
            piece: patterns::moved_piece(&m.fen, &m.played_move),
        });
    }
    (out, games.len(), user_moves)
}

/// A username from Settings, else from the environment variable.
pub(crate) fn username(db: &db_manager::SqliteStore, key: &str, env: &str) -> String {
    db.get_setting(key)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var(env).ok())
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn gather(db_path: &str) -> Result<StatsInputs, String> {
    let db = open_thread_db(db_path)?;
    let lichess = username(&db, "lichess_username", "LICHESS_USERNAME");
    let chesscom = username(&db, "chesscom_username", "CHESSCOM_USERNAME");
    let user_white = |white: &str, black: &str| {
        crate::dashboard_ctrl::resolve_game_user_side(white, black, &lichess, &chesscom)
            .map(|s| s == "White")
    };
    let puzzle_history = db.puzzle_rating_history()?;
    let mut inp = StatsInputs {
        ratings: db.platform_ratings()?,
        forge_puzzle_rating: db.get_puzzle_rating("default_user").ok(),
        puzzle_attempts: puzzle_history.len() as u32,
        solves: db.puzzle_solve_stats()?,
        themes: db.puzzle_theme_stats()?,
        ..Default::default()
    };
    for g in db.games_for_progress()? {
        let date = g
            .played_at
            .as_deref()
            .and_then(|d| d.get(..10))
            .unwrap_or("2000-01-01")
            .to_string();
        let side = user_white(&g.white, &g.black);
        inp.games.push(GameRow {
            date,
            outcome: g.result.as_deref().and_then(|r| prog::outcome_for(r, side)),
            accuracy: g.accuracy,
        });
    }
    let reviewed = db.reviewed_moves()?;
    let (mistakes, analysed, user_moves) = mistake_samples(&reviewed, &lichess, &chesscom);
    inp.risk_samples = risk_samples(&reviewed, &lichess, &chesscom);
    inp.platforms = [("chesscom", &chesscom), ("lichess", &lichess)]
        .into_iter()
        .filter(|(_, u)| !u.trim().is_empty())
        .map(|(p, _)| p)
        .collect();
    inp.mistakes = mistakes;
    inp.analysed_games = analysed;
    inp.user_moves = user_moves;
    let depth_summary = db.analysis_depth_summary()?;
    inp.mixed_analysis_depths = depth_summary.len() > 1;
    for depth in depth_summary {
        inp.analysed_depth_games += depth.games as usize;
        if depth.depth < 12 {
            inp.games_below_depth_12 += depth.games as usize;
        }
    }
    let progress = db.endgame_progress()?;
    let drills = forge_core::endgame::builtin_endgame_drills();
    let mastered = drills
        .iter()
        .filter(|d| progress.get(d.id).is_some_and(|p| p.mastered))
        .count();
    let helped = drills
        .iter()
        .filter(|d| {
            progress
                .get(d.id)
                .is_some_and(|p| p.passed_with_help && !p.mastered)
        })
        .count();
    let attempts = progress.values().map(|p| p.attempts).sum();
    let bests: Vec<f32> = progress.values().filter_map(|p| p.best_accuracy).collect();
    let best = (!bests.is_empty()).then(|| bests.iter().sum::<f32>() / bests.len() as f32);
    inp.endgames = (drills.len(), mastered, helped, attempts, best);
    inp.drill_answers = db.repertoire_drill_answers()?;
    inp.endgame_passes = db.endgame_unassisted_passes()?;
    Ok(inp)
}

/// "Updated 12 min ago" / "Updated Dec 9" from the newest fetch time.
fn updated_text(ratings: &[PlatformRating], now_secs: i64) -> String {
    let Some(latest) = ratings.iter().map(|r| r.fetched_at.as_str()).max() else {
        return "No ratings fetched yet: set your usernames in Import Lines, then Refresh.".into();
    };
    match prog::epoch_secs(latest) {
        Some(t) => {
            let mins = (now_secs - t).max(0) / 60;
            match mins {
                0 => "Ratings updated just now".into(),
                1..=59 => format!("Ratings updated {mins} min ago"),
                60..=1439 => format!("Ratings updated {} h ago", mins / 60),
                _ => format!("Ratings updated {} days ago", mins / 1440),
            }
        }
        None => format!("Ratings updated {latest}"),
    }
}

/// True when any site the user has a name for has no ratings yet or only old ones,
/// so a fresh fetch from one site does not hide a failed fetch from the other.
fn stale(ratings: &[PlatformRating], platforms: &[&str], now_secs: i64) -> bool {
    platforms.iter().any(|p| {
        ratings
            .iter()
            .filter(|r| r.platform == *p)
            .map(|r| r.fetched_at.as_str())
            .max()
            .and_then(prog::epoch_secs)
            .is_none_or(|t| now_secs - t > STALE_HOURS * 3600)
    })
}

/// Set while a refresh runs, so double clicks start only one fetch.
static REFRESHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Clears [`REFRESHING`] when the refresh thread ends, whichever way it ends.
struct RefreshGuard;

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        REFRESHING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn tiles_model(t: &[[String; 3]]) -> ModelRc<StatsTile> {
    ModelRc::from(Rc::new(VecModel::from(
        t.iter()
            .map(|[l, v, s]| StatsTile {
                label: l.into(),
                value: v.into(),
                sub: s.into(),
            })
            .collect::<Vec<_>>(),
    )))
}

fn apply(app: &AppWindow, v: &StatsView) {
    let b = app.global::<StatsBridge>();
    b.set_ratings(ModelRc::from(Rc::new(VecModel::from(
        v.ratings
            .iter()
            .map(|r| RatingRow {
                mode: r[0].as_str().into(),
                chesscom: r[1].as_str().into(),
                chesscom_sub: r[2].as_str().into(),
                lichess: r[3].as_str().into(),
                lichess_sub: r[4].as_str().into(),
                forge: r[5].as_str().into(),
                forge_sub: r[6].as_str().into(),
            })
            .collect::<Vec<_>>(),
    ))));
    if !b.get_fetching() {
        b.set_ratings_status(v.ratings_status.as_str().into());
    }
    b.set_puzzle_tiles(tiles_model(&v.puzzle_tiles));
    b.set_themes(ModelRc::from(Rc::new(VecModel::from(
        v.themes
            .iter()
            .map(|(n, f, val, sub)| ThemeBar {
                name: n.into(),
                frac: *f,
                value: val.into(),
                sub: sub.into(),
            })
            .collect::<Vec<_>>(),
    ))));
    b.set_themes_note(v.themes_note.as_str().into());
    b.set_game_tiles(tiles_model(&v.game_tiles));
    b.set_endgame_tiles(tiles_model(&v.endgame_tiles));
    let top = v
        .patterns
        .iter()
        .map(|p| p.share)
        .fold(0.0, f64::max)
        .max(1e-9);
    b.set_patterns(ModelRc::from(Rc::new(VecModel::from(
        v.patterns
            .iter()
            .map(|p| PatternRow {
                name: p.name.as_str().into(),
                detail: p.detail.as_str().into(),
                frac: (p.share / top) as f32,
                share: format!(
                    "{} mistake{} ({})",
                    p.count,
                    if p.count == 1 { "" } else { "s" },
                    pct(p.share * 100.0)
                )
                .into(),
                loss: format!("average loss {:.1} pawns", p.avg_loss / 100.0).into(),
                game_id: p.example.0.as_str().into(),
                ply: p.example.1 as i32,
            })
            .collect::<Vec<_>>(),
    ))));
    b.set_patterns_note(v.patterns_note.as_str().into());
    b.set_risk_rows(ModelRc::from(Rc::new(VecModel::from(risk_rows(
        v.risk.as_ref(),
    )))));
    b.set_risk_note(v.risk_note.as_str().into());
    b.set_skill_rows(ModelRc::from(Rc::new(VecModel::from(
        v.skills.iter().map(skill_row).collect::<Vec<_>>(),
    ))));
}

/// One skill estimate as a row: the mean with its 80% range, or the trial count still needed.
fn skill_row(e: &SkillEstimate) -> SkillRow {
    let p = |v: f64| format!("{:.0}%", v * 100.0);
    let (value, sub) = if e.enough {
        (
            p(e.mean),
            format!(
                "{} · {} · likely {}–{}",
                e.basis,
                plural(e.trials, "try", "tries"),
                p(e.low),
                p(e.high)
            ),
        )
    } else {
        (
            "Not enough evidence".to_string(),
            format!(
                "{} · {} of the {} needed",
                e.basis,
                plural(e.trials, "try", "tries"),
                skills::MIN_TRIALS
            ),
        )
    };
    SkillRow {
        name: e.name.as_str().into(),
        value: value.into(),
        sub: sub.into(),
        low: e.low as f32,
        high: e.high as f32,
        mean: e.mean as f32,
        enough: e.enough,
    }
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Evidence for each skill the app can measure, in display order.
fn skill_evidence(inp: &StatsInputs) -> Vec<SkillEvidence> {
    // Game moves by the engine's eval before the move, from the user's side (centipawns).
    let moves_in = |lo: f64, hi: f64| {
        let v: Vec<_> = inp
            .risk_samples
            .iter()
            .filter(|s| s.eval_before >= lo && s.eval_before <= hi)
            .collect();
        let clean = v.iter().filter(|s| !s.mistake).count() as u32;
        (clean, v.len() as u32)
    };
    let (level_ok, level) = moves_in(-150.0, 150.0);
    let (ahead_ok, ahead) = moves_in(150.5, 600.0);
    let (behind_ok, behind) = moves_in(-600.0, -150.5);
    vec![
        SkillEvidence::new(
            "Opening recall",
            "right answers in repertoire drills",
            inp.drill_answers.0,
            inp.drill_answers.1,
        ),
        SkillEvidence::new(
            "Tactics",
            "right moves in puzzles",
            inp.solves.moves_right,
            inp.solves.moves_total,
        ),
        SkillEvidence::new(
            "Endgame technique",
            "endgame drills passed without help",
            inp.endgame_passes.0,
            inp.endgame_passes.1,
        ),
        SkillEvidence::new(
            "Level positions",
            "game moves without a mistake within 1.5 pawns",
            level_ok,
            level,
        ),
        SkillEvidence::new(
            "Converting an advantage",
            "game moves without a mistake 1.5–6 pawns up",
            ahead_ok,
            ahead,
        ),
        SkillEvidence::new(
            "Defending",
            "game moves without a mistake 1.5–6 pawns down",
            behind_ok,
            behind,
        ),
    ]
}

/// The tree's leaves that run at or above the usual mistake rate, worst first, then one
/// row for every other move (mostly games already decided, where few moves count as mistakes).
fn risk_rows(model: Option<&RiskModel>) -> Vec<RiskRow> {
    let Some(m) = model else {
        return Vec::new();
    };
    let top = m.rules.iter().map(|r| r.rate).fold(0.0, f64::max).max(1e-9);
    let (hot, rest): (Vec<_>, Vec<_>) = m.rules.iter().partition(|r| r.lift >= 1.0);
    let mut rows: Vec<RiskRow> = hot
        .iter()
        .map(|r| RiskRow {
            text: r.text.as_str().into(),
            rate: risk_rate_text(r.rate).into(),
            frac: (r.rate / top) as f32,
            sub: format!("{} moves · {:.1}× your usual rate", r.samples, r.lift).into(),
            hot: r.lift >= 1.3,
        })
        .collect();
    let (n, k) = rest
        .iter()
        .fold((0, 0), |(n, k), r| (n + r.samples, k + r.mistakes));
    if n > 0 {
        let rate = k as f64 / n as f64;
        rows.push(RiskRow {
            text: "Everywhere else".into(),
            rate: risk_rate_text(rate).into(),
            frac: (rate / top) as f32,
            sub: format!(
                "{n} moves · mostly games already decided, where a move rarely changes your chances enough to count as a mistake"
            )
            .into(),
            hot: false,
        });
    }
    rows
}

/// "1 move in 4 is a mistake (26%)".
pub(crate) fn risk_rate_text(rate: f64) -> String {
    if rate <= 0.0 {
        return "no mistakes here".to_string();
    }
    let one_in = (1.0 / rate).round().max(1.0) as u32;
    format!("1 move in {one_in} is a mistake ({})", pct(rate * 100.0))
}

/// Read the page's data in the background; fetch ratings first when they are stale.
fn spawn_refresh(app: &AppWindow, db_path: &str, force_fetch: bool) {
    let weak = app.as_weak();
    let db_path = db_path.to_string();
    if REFRESHING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let _guard = RefreshGuard;
        let load = |db_path: &str| {
            gather(db_path).map(|inp| {
                let mut v = build_view(&inp);
                v.ratings_status = updated_text(&inp.ratings, now_secs());
                (v, stale(&inp.ratings, &inp.platforms, now_secs()))
            })
        };
        let first = load(&db_path);
        let fetch = force_fetch || first.as_ref().is_ok_and(|(_, stale)| *stale);
        {
            let weak = weak.clone();
            let first = first.as_ref().map(|(v, _)| v.clone()).map_err(Clone::clone);
            let _ = slint::invoke_from_event_loop(move || {
                let Some(app) = weak.upgrade() else { return };
                match first {
                    Ok(v) => apply(&app, &v),
                    Err(e) => app
                        .global::<StatsBridge>()
                        .set_ratings_status(format!("Could not read your stats: {e}").into()),
                }
                if fetch {
                    let b = app.global::<StatsBridge>();
                    b.set_fetching(true);
                    b.set_ratings_status("Fetching ratings from Chess.com and Lichess…".into());
                }
            });
        }
        if !fetch {
            return;
        }
        let problems = fetch_ratings(&db_path);
        let second = load(&db_path);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else { return };
            let b = app.global::<StatsBridge>();
            b.set_fetching(false);
            if let Ok((v, _)) = &second {
                apply(&app, v);
                let status = if problems.is_empty() {
                    v.ratings_status.clone()
                } else {
                    format!("{} ({})", v.ratings_status, problems.join("; "))
                };
                b.set_ratings_status(status.into());
            }
        });
    });
}

/// Fetches both sites' ratings into the database. Returns problems to show, if any.
fn fetch_ratings(db_path: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let Ok(mut db) = open_thread_db(db_path) else {
        return vec!["database not available".into()];
    };
    let chesscom = username(&db, "chesscom_username", "CHESSCOM_USERNAME");
    let lichess = username(&db, "lichess_username", "LICHESS_USERNAME");
    let rt = match build_http_runtime() {
        Ok(rt) => rt,
        Err(e) => return vec![e],
    };
    let now = forge_core::tree::utc_timestamp_str();
    if chesscom.is_empty() {
        problems.push("no Chess.com username".into());
    } else {
        let ua = std::env::var("CHESSCOM_USER_AGENT")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("GrandmasterForge/1.0 (username: {chesscom})"));
        let client = chesscom_client::ChesscomClient::new(&ua);
        match rt.block_on(client.fetch_stats(&chesscom)) {
            Ok(list) => {
                let rows: Vec<PlatformRating> = list
                    .into_iter()
                    .map(|r| PlatformRating {
                        platform: "chesscom".into(),
                        mode: r.mode,
                        rating: r.rating,
                        best: r.best,
                        games: r.record.map(|(w, l, d)| w + l + d),
                        record: r.record,
                        ..Default::default()
                    })
                    .collect();
                if let Err(e) = db.save_platform_ratings("chesscom", &rows, &now) {
                    problems.push(format!("Chess.com: {e}"));
                }
            }
            Err(e) => problems.push(format!("Chess.com: {e}")),
        }
    }
    if lichess.is_empty() {
        problems.push("no Lichess username".into());
    } else {
        // A public profile needs no token.
        let client = lichess_client::LichessClient::new("");
        match rt.block_on(client.fetch_user_perfs(&lichess)) {
            Ok(list) => {
                let rows: Vec<PlatformRating> = list
                    .into_iter()
                    .map(|r| PlatformRating {
                        platform: "lichess".into(),
                        mode: r.mode,
                        rating: r.rating,
                        games: r.games,
                        provisional: r.provisional,
                        progress: r.progress,
                        ..Default::default()
                    })
                    .collect();
                if let Err(e) = db.save_platform_ratings("lichess", &rows, &now) {
                    problems.push(format!("Lichess: {e}"));
                }
            }
            Err(e) => problems.push(format!("Lichess: {e}")),
        }
    }
    problems
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let bridge = app.global::<StatsBridge>();
    {
        let weak = app.as_weak();
        let db_path = ctx.db_path.clone();
        bridge.on_refresh(move || {
            if let Some(app) = weak.upgrade() {
                if !app.global::<StatsBridge>().get_fetching() {
                    spawn_refresh(&app, &db_path, false);
                }
            }
        });
    }
    {
        let weak = app.as_weak();
        let db_path = ctx.db_path.clone();
        bridge.on_refresh_ratings(move || {
            if let Some(app) = weak.upgrade() {
                if !app.global::<StatsBridge>().get_fetching() {
                    spawn_refresh(&app, &db_path, true);
                }
            }
        });
    }
    {
        let weak = app.as_weak();
        bridge.on_open_example(move |game_id, ply| {
            let Some(app) = weak.upgrade() else { return };
            app.invoke_select_screen("review".into());
            app.invoke_select_game(game_id);
            // Show the board after the mistake once the game has loaded.
            let weak = app.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(400), move || {
                if let Some(app) = weak.upgrade() {
                    app.invoke_select_game_move((ply - 1).max(0));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rating(platform: &str, mode: &str, r: i32) -> PlatformRating {
        PlatformRating {
            platform: platform.into(),
            mode: mode.into(),
            rating: r,
            ..Default::default()
        }
    }

    #[test]
    fn rating_rows_line_up_modes_across_sites() {
        let mut blitz = rating("chesscom", "blitz", 900);
        blitz.best = Some(1010);
        blitz.record = Some((40, 35, 5));
        let rows = rating_rows(
            &[
                blitz,
                rating("lichess", "blitz", 1500),
                rating("lichess", "puzzle", 1900),
                rating("chesscom", "puzzles", 1800),
            ],
            Some(1483),
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], "Blitz");
        assert_eq!(rows[0][1], "900");
        assert_eq!(rows[0][2], "best 1010 · 40W 35L 5D");
        assert_eq!(rows[0][3], "1500");
        assert_eq!(rows[1][0], "Puzzles");
        assert_eq!(rows[1][3], "1900");
        assert_eq!(rows[1][5], "1483");
        // The Forge puzzle row shows even with nothing fetched.
        assert_eq!(rating_rows(&[], Some(1500)).len(), 1);
    }

    #[test]
    fn mixed_depth_games_show_low_depth_provenance() {
        let inp = StatsInputs {
            games_below_depth_12: 3,
            analysed_depth_games: 65,
            mixed_analysis_depths: true,
            ..Default::default()
        };
        let view = build_view(&inp);
        assert_eq!(
            view.game_tiles[0][2],
            "3 of 65 games analysed below depth 12"
        );
    }

    #[test]
    fn only_the_users_mistakes_become_samples() {
        let mv = |ply: i64, class: &str| ReviewedMove {
            game_id: "g".into(),
            white: "me".into(),
            black: "bot".into(),
            ply,
            fen: "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".into(),
            played_move: "g1f3".into(),
            centipawn_loss: 250,
            mistake_class: class.into(),
            tactical_theme: "fork".into(),
            eval_before: Some(-120),
        };
        let moves = vec![mv(1, "Blunder"), mv(2, "Blunder"), mv(3, "Good")];
        let (s, games, user_moves) = mistake_samples(&moves, "me", "");
        assert_eq!((s.len(), games, user_moves), (1, 1, 2));
        assert_eq!(s[0].ply, 1);
        assert_eq!(s[0].piece, 'N');
        assert_eq!(s[0].eval_before, -120.0);
        assert_eq!(s[0].material, 78.0);
    }

    #[test]
    fn mistake_phase_never_goes_back_within_a_game() {
        let mv = |ply: i64, fen: &str| ReviewedMove {
            game_id: "g".into(),
            white: "me".into(),
            black: "bot".into(),
            ply,
            fen: fen.into(),
            played_move: "e2e4".into(),
            centipawn_loss: 250,
            mistake_class: "Blunder".into(),
            tactical_theme: String::new(),
            eval_before: Some(0),
        };
        let moves = vec![
            mv(1, "8/8/8/8/8/4k3/4P3/4K3 w - - 0 11"),
            mv(
                3,
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            ),
        ];
        let (s, _, _) = mistake_samples(&moves, "me", "");
        assert_eq!(s.len(), 2);
        assert!(s
            .iter()
            .all(|m| m.phase == forge_core::phase::GamePhase::Endgame));
    }

    #[test]
    fn view_explains_clean_solves_and_move_accuracy() {
        let inp = StatsInputs {
            forge_puzzle_rating: Some(1483),
            solves: PuzzleSolveStats {
                finished: 2,
                solved: 2,
                first_try: 1,
                move_accuracy: Some(83.3),
                fastest_seconds: Some(12),
                avg_solve_seconds: Some(31.0),
                missed_open: 1,
                ..Default::default()
            },
            endgames: (12, 1, 2, 5, Some(81.0)),
            ..Default::default()
        };
        let v = build_view(&inp);
        assert_eq!(v.puzzle_tiles[2][1], "50%");
        assert_eq!(v.puzzle_tiles[3][1], "83%");
        assert_eq!(v.puzzle_tiles[4][1], "0:31");
        assert_eq!(v.endgame_tiles[0][1], "1 of 12");
        assert!(v.patterns.is_empty());
    }

    #[test]
    fn skill_rows_split_game_moves_by_eval_and_flag_thin_evidence() {
        let sample = |eval: f64, mistake: bool| RiskSample {
            game_id: "g".into(),
            move_number: 20.0,
            material_total: 60.0,
            material_balance: 0.0,
            eval_before: eval,
            piece: 'N',
            is_capture: false,
            mistake,
        };
        let mut inp = StatsInputs {
            drill_answers: (18, 24),
            ..Default::default()
        };
        inp.risk_samples = (0..30)
            .map(|i| sample(0.0, i % 3 == 0))
            .chain([
                sample(300.0, false),
                sample(-300.0, true),
                sample(900.0, true),
            ])
            .collect();
        let ev = skill_evidence(&inp);
        let get = |n: &str| ev.iter().find(|e| e.name == n).unwrap();
        assert_eq!(
            (
                get("Opening recall").successes,
                get("Opening recall").trials
            ),
            (18, 24)
        );
        assert_eq!(
            (
                get("Level positions").successes,
                get("Level positions").trials
            ),
            (20, 30)
        );
        assert_eq!(get("Converting an advantage").trials, 1);
        assert_eq!(
            (get("Defending").successes, get("Defending").trials),
            (0, 1)
        );

        let rows: Vec<SkillRow> = skills::estimate_skills(&ev).iter().map(skill_row).collect();
        let level = rows.iter().find(|r| r.name == "Level positions").unwrap();
        assert!(level.enough);
        assert!(level.value.starts_with('6'), "{}", level.value);
        assert!(level.sub.contains("30 tries") && level.sub.contains("likely"));
        let thin = rows.iter().find(|r| r.name == "Defending").unwrap();
        assert!(!thin.enough);
        assert_eq!(thin.value, "Not enough evidence");
        assert!(thin.sub.contains("1 try of the 20 needed"), "{}", thin.sub);
    }
}
