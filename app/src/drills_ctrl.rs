//! Drills page controller: Puzzle Rush / Streak, Coordinates, Visualization.
//!
//! All run state lives on the UI thread in an `Rc<RefCell<Ctl>>` (nothing here
//! touches `AppState`). Results go to `drill_runs`; the FSRS schedule and the puzzle
//! rating are never written. Countdowns use one repeating Slint `Timer`.

use crate::state::AppCtx;
use crate::util::*;
use crate::*;
use db_manager::{PuzzleRecord, SqliteStore};
use forge_core::drills::*;
use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Position};
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const USER: &str = "default_user";
const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
const DEFAULT_HIGHLIGHT: (u8, u8, u8) = (252, 211, 77);

struct PuzzlePlay {
    record: PuzzleRecord,
    chess: Chess,
    solution: Vec<String>,
    index: usize,
    promo: Option<(String, String)>,
}

enum Kind {
    Rush(RushRun),
    Streak(StreakRun),
}

struct PuzzleRun {
    kind: Kind,
    db: SqliteStore,
    cur: Option<PuzzlePlay>,
    seen: HashSet<String>,
    best_before: Option<i64>,
    started: Instant,
    started_at: String,
    /// Streak only: the puzzle that ended the run.
    failed: Option<RushMiss>,
}

struct CoordsPlay {
    variant: String,
    name_mode: bool,
    orient: Orientation,
    round: CoordsRound,
    target: u8,
    best_before: Option<i64>,
    started: Instant,
    started_at: String,
}

struct RecallPlay {
    variant: String,
    secs: u32,
    fen: String,
    qs: Vec<RecallQuestion>,
    qi: usize,
    correct: u32,
    memorizing: bool,
    best_before: Option<i64>,
    started: Instant,
    started_at: String,
}

struct FollowPlay {
    variant: String,
    moves: usize,
    task: FollowTask,
    qi: usize,
    correct: u32,
    best_before: Option<i64>,
    started: Instant,
    started_at: String,
}

enum Run {
    Idle,
    Puzzle(Box<PuzzleRun>),
    Coords(CoordsPlay),
    Recall(RecallPlay),
    Follow(FollowPlay),
}

#[derive(Clone)]
enum Replay {
    Rush(String),
    Streak,
    Coords,
    Recall,
    Follow,
}

struct Ctl {
    run: Run,
    rng: Rng,
    replay: Option<Replay>,
    /// Puzzle ids behind the summary's miss rows.
    summary_misses: Vec<String>,
}

#[derive(Clone)]
struct Hub {
    app: slint::Weak<AppWindow>,
    ctl: Rc<RefCell<Ctl>>,
    tick: Rc<Timer>,
    flash: Rc<Timer>,
    db_path: Arc<str>,
}

fn model<T: Clone + 'static>(v: Vec<T>) -> slint::ModelRc<T> {
    slint::ModelRc::from(Rc::new(slint::VecModel::from(v)))
}

fn text(s: impl AsRef<str>) -> slint::SharedString {
    slint::SharedString::from(s.as_ref())
}

fn empty_pieces() -> slint::ModelRc<slint::SharedString> {
    model(vec![slint::SharedString::new(); 64])
}

fn fen_pieces(fen: &str) -> slint::ModelRc<slint::SharedString> {
    model(fen_to_pieces(fen))
}

fn rgb((r, g, b): (u8, u8, u8)) -> slint::Color {
    slint::Color::from_rgb_u8(r, g, b)
}

fn parse_chess(fen: &str) -> Option<Chess> {
    fen.parse::<Fen>()
        .ok()?
        .into_position(CastlingMode::Standard)
        .ok()
}

fn fen_of(pos: &Chess) -> String {
    Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string()
}

fn side_name(pos: &Chess) -> &'static str {
    if pos.turn() == Color::White {
        "White"
    } else {
        "Black"
    }
}

fn make_play(record: PuzzleRecord) -> Option<PuzzlePlay> {
    let chess = parse_chess(&record.fen)?;
    let solution: Vec<String> = record
        .solution_uci
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if solution.is_empty() {
        return None;
    }
    Some(PuzzlePlay {
        record,
        chess,
        solution,
        index: 0,
        promo: None,
    })
}

/// Reset the bridge for a fresh play view.
fn reset_play(b: &DrillsBridge, mode: &str, title: &str) {
    b.set_view("play".into());
    b.set_mode(mode.into());
    b.set_phase("".into());
    b.set_title(text(title));
    b.set_score(0);
    b.set_score_label("SCORE".into());
    b.set_show_strikes(false);
    b.set_strikes(0);
    b.set_show_timer(false);
    b.set_time_text("".into());
    b.set_time_frac(1.0);
    b.set_show_bar(false);
    b.set_best_text("".into());
    b.set_prompt("".into());
    b.set_big_prompt(false);
    b.set_sub_text("".into());
    b.set_status("".into());
    b.set_status_kind("".into());
    b.set_choices(model(Vec::<slint::SharedString>::new()));
    b.set_show_palette(false);
    b.set_can_skip(false);
    b.set_action_label("".into());
    b.set_summary_title("".into());
    b.set_summary_score("".into());
    b.set_summary_detail("".into());
    b.set_new_best(false);
    b.set_misses(model(Vec::<DrillMissRow>::new()));
    b.set_miss_detail("".into());
    b.set_home_note("".into());
    clear_marks(b);
    b.set_flipped(false);
    b.set_show_coords(true);
    b.set_board_interactive(false);
    b.set_pieces(empty_pieces());
}

fn clear_marks(b: &DrillsBridge) {
    b.set_selected_square(-1);
    b.set_last_from(-1);
    b.set_last_to(-1);
    b.set_hint_square(-1);
    b.set_arrow("".into());
    b.set_legal_targets(empty_legal_targets());
    b.set_promotion_open(false);
    b.set_highlight(rgb(DEFAULT_HIGHLIGHT));
}

fn set_status(b: &DrillsBridge, msg: &str, kind: &str) {
    b.set_status(text(msg));
    b.set_status_kind(kind.into());
}

fn best_label(best: Option<i64>) -> String {
    best.map(|v| v.to_string()).unwrap_or_else(|| "-".into())
}

impl Hub {
    fn open_db(&self) -> Result<SqliteStore, String> {
        SqliteStore::new(&self.db_path)
    }

    /// Run `f` with the bridge and the controller state.
    fn with<R>(&self, f: impl FnOnce(&Hub, &DrillsBridge, &mut Ctl) -> R) -> Option<R> {
        let app = self.app.upgrade()?;
        let b = app.global::<DrillsBridge>();
        let mut ctl = self.ctl.borrow_mut();
        Some(f(self, &b, &mut ctl))
    }

    fn start_tick(&self) {
        let h = self.clone();
        self.tick
            .start(TimerMode::Repeated, Duration::from_millis(200), move || {
                h.with(|h, b, ctl| h.on_tick(b, ctl));
            });
    }

    // ------------------------------------------------------------- home page

    fn refresh_home(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let b = app.global::<DrillsBridge>();
        let Ok(db) = self.open_db() else {
            return;
        };
        let bests: Vec<DrillBestRow> = db
            .drill_bests()
            .unwrap_or_default()
            .into_iter()
            .map(|r| DrillBestRow {
                label: text(variant_label(&r.mode, &r.variant)),
                value: text(format!("{} ({} runs)", r.best_score, r.runs)),
                mode: text(&r.mode),
            })
            .collect();
        b.set_bests(model(bests));
        let mut rows = Vec::new();
        for mode in ["rush", "streak", "coords", "recall", "follow"] {
            for r in db.drill_recent_runs(mode, 10).unwrap_or_default() {
                rows.push(DrillRunRow {
                    mode: text(mode),
                    title: text(run_title(mode, &r.variant, r.score, &r.details)),
                    detail: text(run_detail(mode, &r.details, &r.started_at)),
                });
            }
        }
        b.set_recent_runs(model(rows));
    }

    fn go_home(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        self.tick.stop();
        self.flash.stop();
        ctl.run = Run::Idle;
        clear_marks(b);
        b.set_view("home".into());
        self.refresh_home();
    }

    // ------------------------------------------------------- Rush and Streak

    fn start_puzzle_run(&self, b: &DrillsBridge, ctl: &mut Ctl, kind: Kind, replay: Replay) {
        let Ok(db) = self.open_db() else {
            b.set_home_note("Could not open the database.".into());
            return;
        };
        let (mode, variant, title) = match &kind {
            Kind::Rush(r) => (
                "rush",
                r.mode.key().to_string(),
                format!("Puzzle Rush - {}", r.mode.label()),
            ),
            Kind::Streak(_) => ("streak", "streak".to_string(), "Puzzle Streak".to_string()),
        };
        let best_before = db.drill_best(mode, &variant).ok().flatten();
        reset_play(b, mode, &title);
        b.set_board_interactive(true);
        b.set_show_timer(true);
        b.set_best_text(text(best_label(best_before)));
        match &kind {
            Kind::Rush(r) => {
                b.set_score_label("SOLVED".into());
                b.set_show_strikes(true);
                b.set_show_bar(r.mode.time_limit_secs().is_some());
                b.set_time_text(text(format_clock(r.mode.time_limit_secs().unwrap_or(0))));
            }
            Kind::Streak(_) => {
                b.set_score_label("STREAK".into());
                b.set_can_skip(true);
                b.set_time_text("0:00".into());
            }
        }
        ctl.replay = Some(replay);
        ctl.summary_misses.clear();
        ctl.run = Run::Puzzle(Box::new(PuzzleRun {
            kind,
            db,
            cur: None,
            seen: HashSet::new(),
            best_before,
            started: Instant::now(),
            started_at: now_stamp(),
            failed: None,
        }));
        self.start_tick();
        self.load_next_puzzle(b, ctl);
    }

    fn load_next_puzzle(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Run::Puzzle(run) = &mut ctl.run else {
            return;
        };
        let target = match &run.kind {
            Kind::Rush(r) => r.target_rating(),
            Kind::Streak(s) => s.target_rating(),
        };
        let cands = run.db.drill_puzzles_near(target, 40).unwrap_or_default();
        let mut pick = None;
        for pass in 0..2 {
            if pass == 1 {
                run.seen.clear();
            }
            pick = cands
                .iter()
                .filter(|c| !run.seen.contains(&c.id))
                .find_map(|c| make_play(c.clone()));
            if pick.is_some() {
                break;
            }
        }
        let Some(play) = pick else {
            self.finish_puzzle_run(
                b,
                ctl,
                "No puzzles available - add some in the Puzzle Trainer.",
            );
            return;
        };
        run.seen.insert(play.record.id.clone());
        clear_marks(b);
        b.set_pieces(fen_pieces(&play.record.fen));
        b.set_flipped(play.chess.turn() == Color::Black);
        b.set_prompt(text(format!("{} to move", side_name(&play.chess))));
        b.set_show_palette(false);
        run.cur = Some(play);
    }

    fn puzzle_click(&self, b: &DrillsBridge, ctl: &mut Ctl, idx: i32) {
        let Run::Puzzle(run) = &mut ctl.run else {
            return;
        };
        let Some(play) = run.cur.as_mut() else {
            return;
        };
        if play.promo.is_some() {
            return;
        }
        let sel = b.get_selected_square();
        let select = |b: &DrillsBridge, chess: &Chess, i: i32| {
            b.set_selected_square(i);
            b.set_legal_targets(legal_targets_model(chess, i));
        };
        if sel == -1 {
            if square_has_mover_piece(&play.chess, idx as usize) {
                select(b, &play.chess, idx);
            }
            return;
        }
        if sel == idx {
            b.set_selected_square(-1);
            b.set_legal_targets(empty_legal_targets());
            return;
        }
        if square_has_mover_piece(&play.chess, idx as usize) {
            select(b, &play.chess, idx);
            return;
        }
        b.set_selected_square(-1);
        b.set_legal_targets(empty_legal_targets());
        let from_sq = index_to_square(sel as usize);
        let to_sq = index_to_square(idx as usize);
        if needs_promotion_choice(&play.chess, &from_sq, &to_sq) {
            b.set_promotion_white(play.chess.turn() == Color::White);
            play.promo = Some((from_sq, to_sq));
            b.set_promotion_open(true);
            return;
        }
        self.puzzle_attempt(b, ctl, &format!("{from_sq}{to_sq}"));
    }

    fn puzzle_promotion(&self, b: &DrillsBridge, ctl: &mut Ctl, piece: &str) {
        let Run::Puzzle(run) = &mut ctl.run else {
            return;
        };
        let Some(play) = run.cur.as_mut() else {
            return;
        };
        let Some((from_sq, to_sq)) = play.promo.take() else {
            return;
        };
        b.set_promotion_open(false);
        if piece.is_empty() {
            return;
        }
        self.puzzle_attempt(b, ctl, &format!("{from_sq}{to_sq}{piece}"));
    }

    fn puzzle_attempt(&self, b: &DrillsBridge, ctl: &mut Ctl, uci_try: &str) {
        enum Outcome {
            Ignored,
            Continue,
            Solved,
            Wrong,
        }
        let outcome = {
            let Run::Puzzle(run) = &mut ctl.run else {
                return;
            };
            let Some(play) = run.cur.as_mut() else {
                return;
            };
            let Some(expected) = play.solution.get(play.index).cloned() else {
                return;
            };
            let mv = uci_try
                .parse::<Uci>()
                .ok()
                .and_then(|u| u.to_move(&play.chess).ok());
            match mv {
                None => {
                    illegal_feedback();
                    Outcome::Ignored
                }
                Some(m) => {
                    let played = Uci::from_move(&m, CastlingMode::Standard).to_string();
                    let is_last = play.index + 1 >= play.solution.len();
                    let alt_mate = is_last
                        && play
                            .chess
                            .clone()
                            .play(&m)
                            .is_ok_and(|next| next.is_checkmate());
                    if played != expected && !alt_mate {
                        illegal_feedback();
                        Outcome::Wrong
                    } else {
                        let (mut from, mut to) = move_feedback(&play.chess, &played);
                        play.chess.play_unchecked(&m);
                        play.index += 1;
                        if let Some(reply) = play.solution.get(play.index).cloned() {
                            let rm = reply
                                .parse::<Uci>()
                                .ok()
                                .and_then(|u| u.to_move(&play.chess).ok());
                            match rm {
                                Some(rm) => {
                                    (from, to) = move_feedback(&play.chess, &reply);
                                    play.chess.play_unchecked(&rm);
                                    play.index += 1;
                                }
                                // Corrupt stored reply: count the puzzle as solved.
                                None => play.index = play.solution.len(),
                            }
                        }
                        b.set_last_from(from);
                        b.set_last_to(to);
                        b.set_pieces(fen_pieces(&fen_of(&play.chess)));
                        if play.index >= play.solution.len() {
                            Outcome::Solved
                        } else {
                            set_status(b, "Correct - keep going.", "good");
                            Outcome::Continue
                        }
                    }
                }
            }
        };
        match outcome {
            Outcome::Ignored | Outcome::Continue => {}
            Outcome::Solved => {
                let Run::Puzzle(run) = &mut ctl.run else {
                    return;
                };
                match &mut run.kind {
                    Kind::Rush(r) => {
                        r.record_solve();
                        b.set_score(r.solved as i32);
                    }
                    Kind::Streak(s) => {
                        s.record_solve();
                        b.set_score(s.streak as i32);
                    }
                }
                set_status(b, "Solved!", "good");
                self.load_next_puzzle(b, ctl);
            }
            Outcome::Wrong => {
                let Run::Puzzle(run) = &mut ctl.run else {
                    return;
                };
                let (id, rating) = run
                    .cur
                    .as_ref()
                    .map(|p| (p.record.id.clone(), p.record.difficulty))
                    .unwrap_or_default();
                match &mut run.kind {
                    Kind::Rush(r) => {
                        let over = r.record_strike(&id, rating);
                        b.set_strikes(r.strikes as i32);
                        if over {
                            self.finish_puzzle_run(b, ctl, "Three strikes - run over.");
                        } else {
                            set_status(
                                b,
                                &format!("Wrong - strike {} of {MAX_STRIKES}.", r.strikes),
                                "bad",
                            );
                            self.load_next_puzzle(b, ctl);
                        }
                    }
                    Kind::Streak(_) => {
                        run.failed = Some(RushMiss {
                            puzzle_id: id,
                            rating,
                        });
                        self.finish_puzzle_run(b, ctl, "Mistake - streak over.");
                    }
                }
            }
        }
    }

    fn skip_puzzle(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Run::Puzzle(run) = &mut ctl.run else {
            return;
        };
        if let Kind::Streak(s) = &mut run.kind {
            if s.skip() {
                b.set_can_skip(s.skips_left > 0);
                set_status(b, "Skipped.", "");
                self.load_next_puzzle(b, ctl);
            }
        }
    }

    fn finish_puzzle_run(&self, b: &DrillsBridge, ctl: &mut Ctl, reason: &str) {
        let Run::Puzzle(run) = std::mem::replace(&mut ctl.run, Run::Idle) else {
            return;
        };
        self.tick.stop();
        let duration = run.started.elapsed().as_secs() as u32;
        let (mode, variant, score, details, attempted, detail_text, misses, title) = match &run.kind
        {
            Kind::Rush(r) => (
                "rush",
                r.mode.key().to_string(),
                r.score(),
                r.details_json(duration),
                r.solved + r.strikes,
                format!(
                    "{reason}\nSolved {} puzzle(s) with {} strike(s) in {}. The ladder reached about {}.",
                    r.solved,
                    r.strikes,
                    format_clock(duration),
                    r.target_rating()
                ),
                r.misses.clone(),
                format!("Puzzle Rush - {}", r.mode.label()),
            ),
            Kind::Streak(s) => {
                let misses: Vec<RushMiss> = run.failed.iter().cloned().collect();
                (
                    "streak",
                    "streak".to_string(),
                    s.score(),
                    s.details_json(
                        duration,
                        run.failed.as_ref().map(|m| m.puzzle_id.as_str()),
                    ),
                    s.streak + misses.len() as u32,
                    format!(
                        "{reason}\nStreak of {} in {}. Difficulty climbed from about {} to {}.",
                        s.streak,
                        format_clock(duration),
                        s.start_rating,
                        s.target_rating()
                    ),
                    misses,
                    "Puzzle Streak".to_string(),
                )
            }
        };
        let new_best = self.save_run(
            &run.db,
            mode,
            &variant,
            score,
            &details,
            &run.started_at,
            duration,
            attempted > 0,
            run.best_before,
        );
        ctl.summary_misses = misses.iter().map(|m| m.puzzle_id.clone()).collect();
        let rows: Vec<DrillMissRow> = misses
            .iter()
            .enumerate()
            .map(|(i, m)| DrillMissRow {
                title: text(format!("Miss {} - rated {}", i + 1, m.rating)),
                detail: text(m.puzzle_id.replace("lichess_", "")),
            })
            .collect();
        clear_marks(b);
        b.set_board_interactive(false);
        b.set_view("summary".into());
        b.set_summary_title(text(title));
        b.set_summary_score(text(score.to_string()));
        b.set_summary_detail(text(detail_text));
        b.set_new_best(new_best);
        b.set_misses(model(rows));
        b.set_miss_detail("".into());
    }

    /// Persist a finished run; returns true when it beat the previous best.
    #[allow(clippy::too_many_arguments)]
    fn save_run(
        &self,
        db: &SqliteStore,
        mode: &str,
        variant: &str,
        score: i64,
        details: &str,
        started_at: &str,
        duration: u32,
        save: bool,
        best_before: Option<i64>,
    ) -> bool {
        if !save {
            return false;
        }
        if let Err(e) = db.insert_drill_run(
            mode,
            variant,
            score,
            details,
            started_at,
            i64::from(duration),
        ) {
            eprintln!("drills: could not save {mode} run: {e}");
            return false;
        }
        score > 0 && best_before.is_none_or(|b| score > b)
    }

    fn view_miss(&self, b: &DrillsBridge, ctl: &mut Ctl, i: i32) {
        let Some(id) = ctl.summary_misses.get(i as usize).cloned() else {
            return;
        };
        let Ok(db) = self.open_db() else {
            return;
        };
        let Ok(Some(rec)) = db.get_puzzle(&id) else {
            b.set_miss_detail("That puzzle is no longer stored.".into());
            return;
        };
        let Some(chess) = parse_chess(&rec.fen) else {
            return;
        };
        let ucis: Vec<String> = rec
            .solution_uci
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let flipped = chess.turn() == Color::Black;
        clear_marks(b);
        b.set_pieces(fen_pieces(&rec.fen));
        b.set_flipped(flipped);
        if let Some((f, t)) = ucis
            .first()
            .and_then(|u| crate::board_ui::uci_to_indices(u))
        {
            b.set_arrow(text(crate::board_ui::smart_arrow_svg(f, t, flipped)));
        }
        let san = crate::puzzle_ctrl::solution_to_san(&rec.fen, &ucis)
            .unwrap_or_else(|| rec.solution_uci.clone());
        b.set_miss_detail(text(format!(
            "{} to move, rated {}.\nSolution: {san}",
            side_name(&chess),
            rec.difficulty
        )));
    }

    // ----------------------------------------------------------- Coordinates

    fn start_coords(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Ok(db) = self.open_db() else {
            return;
        };
        let orient =
            Orientation::from_key(b.get_cfg_orient().as_str()).unwrap_or(Orientation::White);
        let name_mode = b.get_cfg_name_mode();
        let variant = coords_variant(name_mode, orient);
        let best_before = db.drill_best("coords", &variant).ok().flatten();
        reset_play(
            b,
            "coords",
            if name_mode {
                "Coordinates - name the square"
            } else {
                "Coordinates - find the square"
            },
        );
        b.set_score_label("CORRECT".into());
        b.set_show_timer(true);
        b.set_show_bar(true);
        b.set_time_text(text(format_clock(COORD_ROUND_SECS)));
        b.set_best_text(text(best_label(best_before)));
        b.set_show_coords(false);
        b.set_board_interactive(!name_mode);
        ctl.replay = Some(Replay::Coords);
        ctl.summary_misses.clear();
        ctl.run = Run::Coords(CoordsPlay {
            variant,
            name_mode,
            orient,
            round: CoordsRound::default(),
            target: 0,
            best_before,
            started: Instant::now(),
            started_at: now_stamp(),
        });
        self.next_coord(b, ctl, None);
        self.start_tick();
    }

    fn next_coord(&self, b: &DrillsBridge, ctl: &mut Ctl, prev: Option<u8>) {
        let Ctl { run, rng, .. } = ctl;
        let Run::Coords(c) = run else {
            return;
        };
        c.target = random_square(rng, prev);
        b.set_flipped(c.orient.flipped(rng));
        if c.name_mode {
            b.set_selected_square(i32::from(c.target));
            b.set_choices(model(
                coord_choices(rng, c.target)
                    .into_iter()
                    .map(slint::SharedString::from)
                    .collect(),
            ));
            b.set_prompt("Name the highlighted square".into());
            b.set_big_prompt(false);
        } else {
            b.set_prompt(text(square_name(c.target)));
            b.set_big_prompt(true);
        }
    }

    fn coords_answer(&self, b: &DrillsBridge, ctl: &mut Ctl, ok: bool, clicked: Option<i32>) {
        let Run::Coords(c) = &mut ctl.run else {
            return;
        };
        c.round.answer(ok);
        let prev = c.target;
        b.set_score(c.round.correct as i32);
        sound_for(ok);
        if c.name_mode {
            if ok {
                set_status(b, "Correct", "good");
            } else {
                set_status(b, &format!("It was {}", square_name(prev)), "bad");
            }
        } else if let Some(sq) = clicked {
            self.flash_square(
                b,
                sq,
                ok,
                if ok { None } else { Some(i32::from(prev)) },
                350,
            );
        }
        self.next_coord(b, ctl, Some(prev));
    }

    fn finish_coords(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Run::Coords(c) = std::mem::replace(&mut ctl.run, Run::Idle) else {
            return;
        };
        self.tick.stop();
        let duration = c
            .started
            .elapsed()
            .as_secs()
            .min(u64::from(COORD_ROUND_SECS)) as u32;
        let attempted = c.round.correct + c.round.wrong;
        let new_best = match self.open_db() {
            Ok(db) => self.save_run(
                &db,
                "coords",
                &c.variant,
                c.round.score(),
                &c.round.details_json(),
                &c.started_at,
                duration,
                attempted > 0,
                c.best_before,
            ),
            Err(_) => false,
        };
        self.summary(
            b,
            "Coordinates - time's up",
            &c.round.correct.to_string(),
            &format!(
                "{} correct, {} wrong ({}% accuracy) in {} seconds.",
                c.round.correct,
                c.round.wrong,
                c.round.accuracy_pct(),
                COORD_ROUND_SECS
            ),
            new_best,
        );
    }

    // --------------------------------------------------------- Visualization

    /// Position for visualization drills; the second value is a note when the
    /// requested source had to fall back.
    fn pick_fen(&self, db: &SqliteStore, source: &str, rng: &mut Rng) -> (String, Option<String>) {
        let from_puzzle = |rng: &mut Rng| -> Option<String> {
            let target = 500 + rng.below(1800) as i32;
            let cands = db.drill_puzzles_near(target, 20).ok()?;
            if cands.is_empty() {
                return None;
            }
            Some(cands[rng.below(cands.len())].fen.clone())
        };
        match source {
            "start" => (START_FEN.to_string(), None),
            "repertoire" => match db.drill_random_repertoire_fen().ok().flatten() {
                Some(f) if parse_chess(&f).is_some() => (f, None),
                _ => (
                    from_puzzle(rng).unwrap_or_else(|| START_FEN.to_string()),
                    Some("No repertoire positions yet - used a puzzle position.".to_string()),
                ),
            },
            _ => match from_puzzle(rng) {
                Some(f) => (f, None),
                None => (
                    START_FEN.to_string(),
                    Some("No puzzles stored - used the start position.".to_string()),
                ),
            },
        }
    }

    fn start_recall(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Ok(db) = self.open_db() else {
            return;
        };
        let secs = b.get_cfg_recall_secs().clamp(3, 10) as u32;
        let source = b.get_cfg_source().to_string();
        let (fen, note) = self.pick_fen(&db, &source, &mut ctl.rng);
        let qs = recall_questions(&fen, RECALL_QUESTIONS, &mut ctl.rng);
        if qs.is_empty() {
            b.set_home_note("Could not build a position to recall.".into());
            return;
        }
        let variant = recall_variant(secs, &source);
        let best_before = db.drill_best("recall", &variant).ok().flatten();
        reset_play(b, "recall", &format!("Recall - {secs} s to memorize"));
        b.set_phase("memorize".into());
        b.set_score_label("CORRECT".into());
        b.set_show_timer(true);
        b.set_show_bar(true);
        b.set_time_text(text(format_clock(secs)));
        b.set_best_text(text(best_label(best_before)));
        b.set_pieces(fen_pieces(&fen));
        b.set_prompt("Memorize the position!".into());
        b.set_action_label("I've got it - hide the pieces".into());
        if let Some(n) = note {
            set_status(b, &n, "");
        }
        ctl.replay = Some(Replay::Recall);
        ctl.summary_misses.clear();
        ctl.run = Run::Recall(RecallPlay {
            variant,
            secs,
            fen,
            qs,
            qi: 0,
            correct: 0,
            memorizing: true,
            best_before,
            started: Instant::now(),
            started_at: now_stamp(),
        });
        self.start_tick();
    }

    fn recall_hide(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Run::Recall(r) = &mut ctl.run else {
            return;
        };
        if !r.memorizing {
            return;
        }
        r.memorizing = false;
        b.set_phase("question".into());
        b.set_pieces(empty_pieces());
        b.set_show_timer(false);
        b.set_show_bar(false);
        b.set_action_label("".into());
        b.set_status("".into());
        self.recall_ask(b, ctl);
    }

    fn recall_ask(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Run::Recall(r) = &ctl.run else {
            return;
        };
        let q = &r.qs[r.qi];
        b.set_prompt(text(q.text()));
        b.set_sub_text(text(format!("Question {} of {}", r.qi + 1, r.qs.len())));
        b.set_board_interactive(q.wants_square());
        b.set_show_palette(!q.wants_square());
    }

    /// `clicked` = the square the user clicked, for square answers.
    fn recall_answer(&self, b: &DrillsBridge, ctl: &mut Ctl, ok: bool, clicked: Option<i32>) {
        let Run::Recall(r) = &mut ctl.run else {
            return;
        };
        let q = r.qs[r.qi].clone();
        if ok {
            r.correct += 1;
        }
        b.set_score(r.correct as i32);
        sound_for(ok);
        if ok {
            set_status(b, "Correct!", "good");
        } else {
            set_status(b, &format!("Wrong - it was {}.", q.answer_text()), "bad");
        }
        let reveal = (!ok).then(|| i32::from(q.reveal_square()));
        match clicked {
            Some(sq) => self.flash_square(b, sq, ok, reveal, if ok { 350 } else { 1400 }),
            None => {
                if let Some(r) = reveal {
                    self.flash_square(b, -1, false, Some(r), 1400);
                }
            }
        }
        r.qi += 1;
        if r.qi >= r.qs.len() {
            self.finish_recall(b, ctl);
        } else {
            self.recall_ask(b, ctl);
        }
    }

    fn finish_recall(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Run::Recall(r) = std::mem::replace(&mut ctl.run, Run::Idle) else {
            return;
        };
        self.tick.stop();
        let total = r.qs.len() as u32;
        let duration = r.started.elapsed().as_secs() as u32;
        let new_best = match self.open_db() {
            Ok(db) => self.save_run(
                &db,
                "recall",
                &r.variant,
                i64::from(r.correct),
                &question_run_details(r.correct, total, &format!("{} s", r.secs)),
                &r.started_at,
                duration,
                true,
                r.best_before,
            ),
            Err(_) => false,
        };
        b.set_pieces(fen_pieces(&r.fen));
        self.summary(
            b,
            "Recall complete",
            &format!("{}/{}", r.correct, total),
            &format!(
                "{}% correct with {} seconds to memorize. The position is shown again on the board.",
                accuracy_pct(r.correct, total),
                r.secs
            ),
            new_best,
        );
    }

    fn start_follow(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Ok(db) = self.open_db() else {
            return;
        };
        let moves = b.get_cfg_follow_moves().clamp(2, 6) as usize;
        let source = b.get_cfg_source().to_string();
        let (mut fen, mut note) = self.pick_fen(&db, &source, &mut ctl.rng);
        let mut task = follow_task(&fen, moves, &mut ctl.rng);
        if task.is_none() {
            fen = START_FEN.to_string();
            note = Some("That position had no usable line - used the start position.".into());
            task = follow_task(&fen, moves, &mut ctl.rng);
        }
        let Some(task) = task else {
            b.set_home_note("Could not build a move sequence.".into());
            return;
        };
        let variant = follow_variant(moves);
        let best_before = db.drill_best("follow", &variant).ok().flatten();
        reset_play(b, "follow", &format!("Follow the moves - {moves}"));
        b.set_score_label("CORRECT".into());
        b.set_best_text(text(best_label(best_before)));
        b.set_pieces(fen_pieces(&task.start_fen));
        b.set_board_interactive(true);
        b.set_sub_text(text(format!(
            "Moves (the board stays put):\n{}",
            task.moves_text()
        )));
        b.set_prompt(text(&task.questions[0].text));
        set_status(
            b,
            note.as_deref()
                .unwrap_or("Play the moves in your head, then click the square."),
            "",
        );
        ctl.replay = Some(Replay::Follow);
        ctl.summary_misses.clear();
        ctl.run = Run::Follow(FollowPlay {
            variant,
            moves,
            task,
            qi: 0,
            correct: 0,
            best_before,
            started: Instant::now(),
            started_at: now_stamp(),
        });
    }

    fn follow_click(&self, b: &DrillsBridge, ctl: &mut Ctl, idx: i32) {
        let Run::Follow(f) = &mut ctl.run else {
            return;
        };
        let q = f.task.questions[f.qi].clone();
        let ok = idx == i32::from(q.answer);
        if ok {
            f.correct += 1;
        }
        b.set_score(f.correct as i32);
        sound_for(ok);
        if ok {
            set_status(b, "Correct!", "good");
        } else {
            set_status(
                b,
                &format!("Wrong - it was {}.", square_name(q.answer)),
                "bad",
            );
        }
        self.flash_square(
            b,
            idx,
            ok,
            (!ok).then_some(i32::from(q.answer)),
            if ok { 350 } else { 1400 },
        );
        f.qi += 1;
        if f.qi >= f.task.questions.len() {
            self.finish_follow(b, ctl);
        } else {
            b.set_prompt(text(&f.task.questions[f.qi].text));
        }
    }

    fn finish_follow(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let Run::Follow(f) = std::mem::replace(&mut ctl.run, Run::Idle) else {
            return;
        };
        let total = f.task.questions.len() as u32;
        let duration = f.started.elapsed().as_secs() as u32;
        let new_best = match self.open_db() {
            Ok(db) => self.save_run(
                &db,
                "follow",
                &f.variant,
                i64::from(f.correct),
                &question_run_details(f.correct, total, &f.task.moves_text()),
                &f.started_at,
                duration,
                true,
                f.best_before,
            ),
            Err(_) => false,
        };
        b.set_pieces(fen_pieces(&f.task.final_fen));
        self.summary(
            b,
            "Follow the moves complete",
            &format!("{}/{}", f.correct, total),
            &format!(
                "{}\n{}-move sequence, {}% correct. The board now shows the final position.",
                f.task.moves_text(),
                f.moves,
                accuracy_pct(f.correct, total)
            ),
            new_best,
        );
    }

    // ---------------------------------------------------------------- shared

    fn summary(&self, b: &DrillsBridge, title: &str, score: &str, detail: &str, new_best: bool) {
        b.set_board_interactive(false);
        b.set_show_palette(false);
        b.set_view("summary".into());
        b.set_summary_title(text(title));
        b.set_summary_score(text(score));
        b.set_summary_detail(text(detail));
        b.set_new_best(new_best);
        b.set_misses(model(Vec::<DrillMissRow>::new()));
        b.set_miss_detail("".into());
    }

    /// Briefly colour a clicked square (and ring the right one), then clear.
    fn flash_square(&self, b: &DrillsBridge, sq: i32, ok: bool, reveal: Option<i32>, ms: u64) {
        b.set_highlight(rgb(if ok { (74, 222, 128) } else { (248, 113, 113) }));
        b.set_selected_square(sq);
        b.set_hint_square(reveal.unwrap_or(-1));
        let h = self.clone();
        self.flash.start(
            TimerMode::SingleShot,
            Duration::from_millis(ms),
            move || {
                h.end_flash();
            },
        );
    }

    fn end_flash(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let b = app.global::<DrillsBridge>();
        b.set_highlight(rgb(DEFAULT_HIGHLIGHT));
        b.set_hint_square(-1);
        let keep = match &self.ctl.borrow().run {
            Run::Coords(c) if c.name_mode => i32::from(c.target),
            _ => -1,
        };
        b.set_selected_square(keep);
    }

    fn on_tick(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        enum Next {
            Nothing,
            FinishRush,
            FinishCoords,
            HideRecall,
        }
        let mut next = Next::Nothing;
        match &ctl.run {
            Run::Puzzle(run) => {
                let elapsed = run.started.elapsed();
                match &run.kind {
                    Kind::Rush(r) => match r.mode.time_limit_secs() {
                        Some(limit) => {
                            let (left, frac) = countdown(elapsed, limit);
                            b.set_time_text(text(format_clock(left)));
                            b.set_time_frac(frac);
                            if left == 0 {
                                next = Next::FinishRush;
                            }
                        }
                        None => b.set_time_text(text(format_clock(elapsed.as_secs() as u32))),
                    },
                    Kind::Streak(_) => {
                        b.set_time_text(text(format_clock(elapsed.as_secs() as u32)))
                    }
                }
            }
            Run::Coords(c) => {
                let (left, frac) = countdown(c.started.elapsed(), COORD_ROUND_SECS);
                b.set_time_text(text(format_clock(left)));
                b.set_time_frac(frac);
                if left == 0 {
                    next = Next::FinishCoords;
                }
            }
            Run::Recall(r) if r.memorizing => {
                let (left, frac) = countdown(r.started.elapsed(), r.secs);
                b.set_time_text(text(format_clock(left)));
                b.set_time_frac(frac);
                if left == 0 {
                    next = Next::HideRecall;
                }
            }
            _ => {}
        }
        match next {
            Next::Nothing => {}
            Next::FinishRush => self.finish_puzzle_run(b, ctl, "Time's up!"),
            Next::FinishCoords => self.finish_coords(b, ctl),
            Next::HideRecall => self.recall_hide(b, ctl),
        }
    }

    fn end_run(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        match &ctl.run {
            Run::Puzzle(_) => self.finish_puzzle_run(b, ctl, "Run ended."),
            Run::Coords(_) => self.finish_coords(b, ctl),
            // Abandoned question drills are not saved.
            Run::Recall(_) | Run::Follow(_) | Run::Idle => self.go_home(b, ctl),
        }
    }

    fn board_clicked(&self, b: &DrillsBridge, ctl: &mut Ctl, idx: i32) {
        match &ctl.run {
            Run::Puzzle(_) => self.puzzle_click(b, ctl, idx),
            Run::Coords(c) if !c.name_mode => {
                let ok = idx == i32::from(c.target);
                self.coords_answer(b, ctl, ok, Some(idx));
            }
            Run::Recall(r) if !r.memorizing => {
                let q = &r.qs[r.qi];
                if q.wants_square() {
                    let ok = q.check_square(idx as u8);
                    self.recall_answer(b, ctl, ok, Some(idx));
                }
            }
            Run::Follow(_) => self.follow_click(b, ctl, idx),
            _ => {}
        }
    }

    fn choice_clicked(&self, b: &DrillsBridge, ctl: &mut Ctl, label: &str) {
        if let Run::Coords(c) = &ctl.run {
            if c.name_mode {
                let ok = label == square_name(c.target);
                self.coords_answer(b, ctl, ok, None);
            }
        }
    }

    fn piece_chosen(&self, b: &DrillsBridge, ctl: &mut Ctl, code: &str) {
        if let Run::Recall(r) = &ctl.run {
            if r.memorizing {
                return;
            }
            let q = &r.qs[r.qi];
            if q.wants_square() {
                return;
            }
            let choice = code.chars().next().filter(|_| code != "empty");
            let ok = q.check_piece(choice);
            self.recall_answer(b, ctl, ok, None);
        }
    }

    fn play_again(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        match ctl.replay.clone() {
            Some(Replay::Rush(key)) => {
                if let Some(mode) = RushMode::from_key(&key) {
                    let rating = self
                        .open_db()
                        .ok()
                        .and_then(|d| d.get_puzzle_rating(USER).ok())
                        .unwrap_or(1500);
                    self.start_puzzle_run(
                        b,
                        ctl,
                        Kind::Rush(RushRun::new(mode, rating)),
                        Replay::Rush(key),
                    );
                }
            }
            Some(Replay::Streak) => self.start_streak(b, ctl),
            Some(Replay::Coords) => self.start_coords(b, ctl),
            Some(Replay::Recall) => self.start_recall(b, ctl),
            Some(Replay::Follow) => self.start_follow(b, ctl),
            None => self.go_home(b, ctl),
        }
    }

    fn start_streak(&self, b: &DrillsBridge, ctl: &mut Ctl) {
        let rating = self
            .open_db()
            .ok()
            .and_then(|d| d.get_puzzle_rating(USER).ok())
            .unwrap_or(1500);
        self.start_puzzle_run(b, ctl, Kind::Streak(StreakRun::new(rating)), Replay::Streak);
    }
}

/// Whole seconds left and the remaining fraction for a countdown of `limit` seconds.
fn countdown(elapsed: Duration, limit: u32) -> (u32, f32) {
    let total_ms = u64::from(limit) * 1000;
    let left_ms = total_ms.saturating_sub(elapsed.as_millis() as u64);
    (
        left_ms.div_ceil(1000) as u32,
        left_ms as f32 / total_ms.max(1) as f32,
    )
}

fn sound_for(ok: bool) {
    crate::sound::play(if ok {
        crate::sound::MoveSound::Move
    } else {
        crate::sound::MoveSound::Illegal
    });
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let hub = Hub {
        app: app.as_weak(),
        ctl: Rc::new(RefCell::new(Ctl {
            run: Run::Idle,
            rng: Rng::from_clock(),
            replay: None,
            summary_misses: Vec::new(),
        })),
        tick: Rc::new(Timer::default()),
        flash: Rc::new(Timer::default()),
        db_path: ctx.db_path.clone(),
    };
    let b = app.global::<DrillsBridge>();

    {
        let h = hub.clone();
        b.on_page_opened(move || h.refresh_home());
    }
    {
        let h = hub.clone();
        b.on_start_rush(move |key| {
            h.with(|h, b, ctl| {
                let Some(mode) = RushMode::from_key(key.as_str()) else {
                    return;
                };
                let rating = h
                    .open_db()
                    .ok()
                    .and_then(|d| d.get_puzzle_rating(USER).ok())
                    .unwrap_or(1500);
                h.start_puzzle_run(
                    b,
                    ctl,
                    Kind::Rush(RushRun::new(mode, rating)),
                    Replay::Rush(key.to_string()),
                );
            });
        });
    }
    macro_rules! hook {
        ($on:ident, |$h:ident, $b:ident, $ctl:ident| $body:expr) => {{
            let hub = hub.clone();
            b.$on(move || {
                hub.with(|$h, $b, $ctl| $body);
            });
        }};
        ($on:ident, |$h:ident, $b:ident, $ctl:ident, $arg:ident| $body:expr) => {{
            let hub = hub.clone();
            b.$on(move |$arg| {
                hub.with(|$h, $b, $ctl| $body);
            });
        }};
    }
    hook!(on_start_streak, |h, b, ctl| h.start_streak(b, ctl));
    hook!(on_start_coords, |h, b, ctl| h.start_coords(b, ctl));
    hook!(on_start_recall, |h, b, ctl| h.start_recall(b, ctl));
    hook!(on_start_follow, |h, b, ctl| h.start_follow(b, ctl));
    hook!(on_board_clicked, |h, b, ctl, idx| h
        .board_clicked(b, ctl, idx));
    hook!(on_promotion_chosen, |h, b, ctl, piece| h.puzzle_promotion(
        b,
        ctl,
        piece.as_str()
    ));
    hook!(on_choice_clicked, |h, b, ctl, label| h.choice_clicked(
        b,
        ctl,
        label.as_str()
    ));
    hook!(on_piece_chosen, |h, b, ctl, code| h.piece_chosen(
        b,
        ctl,
        code.as_str()
    ));
    hook!(on_action_pressed, |h, b, ctl| h.recall_hide(b, ctl));
    hook!(on_skip_pressed, |h, b, ctl| h.skip_puzzle(b, ctl));
    hook!(on_end_run, |h, b, ctl| h.end_run(b, ctl));
    hook!(on_go_home, |h, b, ctl| h.go_home(b, ctl));
    hook!(on_play_again, |h, b, ctl| h.play_again(b, ctl));
    hook!(on_view_miss, |h, b, ctl, i| h.view_miss(b, ctl, i));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_rounds_up_and_clamps() {
        assert_eq!(countdown(Duration::from_millis(0), 30), (30, 1.0));
        let (left, frac) = countdown(Duration::from_millis(29_100), 30);
        assert_eq!(left, 1);
        assert!(frac > 0.0 && frac < 0.05);
        assert_eq!(countdown(Duration::from_secs(99), 30), (0, 0.0));
    }

    #[test]
    fn make_play_rejects_bad_data() {
        let rec = |fen: &str, sol: &str| PuzzleRecord {
            id: "x".into(),
            fen: fen.into(),
            solution_uci: sol.into(),
            theme: String::new(),
            difficulty: 1000,
        };
        assert!(make_play(rec("6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1", "d1d8")).is_some());
        assert!(make_play(rec("6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1", "")).is_none());
        assert!(make_play(rec("garbage", "d1d8")).is_none());
    }
}
