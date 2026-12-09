//! Your own review of a game, separate from engine analysis.
//!
//! Opening a game in Game Review starts a review. It is finished when you have
//! stepped onto every one of your mistakes and reached the last move, when you finish
//! the "find the better move" checklist, or when you press Mark reviewed. Finishing
//! puts the game's own puzzles at the front of the Puzzle Trainer (making them first if
//! the game was never scanned). The Dashboard card shows repeated mistake types across
//! reviewed games and your recent takeaways.

use crate::state::*;
use crate::*;
use db_manager::{GameReview, ReviewStatus, ReviewedMistake, SqliteStore};
use forge_core::game_puzzles::MakeOptions;
use forge_core::service::ForgeService;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

#[derive(Default)]
struct Checklist {
    plies: Vec<usize>,
    found: HashSet<usize>,
    missed: HashSet<usize>,
}

#[derive(Default)]
struct Session {
    /// Empty while a game is loading, so the loader's own cursor moves don't count.
    game_id: String,
    key_plies: Vec<usize>,
    visited: HashSet<usize>,
    last_index: Option<usize>,
    analysed: bool,
    checklist: Option<Checklist>,
}

thread_local! {
    static SESSION: RefCell<Session> = RefCell::default();
    static GAME_LIST: RefCell<Vec<GameEntry>> = const { RefCell::new(Vec::new()) };
    static DB_PATH: RefCell<String> = const { RefCell::new(String::new()) };
}

// ---------- pure helpers ----------

/// Indices of the user's Miss / Mistake / Blunder moves (both sides when unknown).
pub(crate) fn user_mistake_plies(
    classes: &[String],
    movers: &[String],
    user_side: Option<&str>,
) -> Vec<usize> {
    classes
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            crate::util::is_retryable_mistake_class(c)
                && user_side.is_none_or(|s| movers.get(*i).is_some_and(|m| m == s))
        })
        .map(|(i, _)| i)
        .collect()
}

/// Finished by stepping through: every key move seen and the last move reached.
pub(crate) fn stepped_through(
    key_plies: &[usize],
    visited: &HashSet<usize>,
    last_index: Option<usize>,
) -> bool {
    last_index.is_some_and(|l| visited.contains(&l))
        && key_plies.iter().all(|p| visited.contains(p))
}

/// "hanging_piece" -> "Hanging piece"; None for themes that say nothing.
pub(crate) fn theme_label(theme: &str) -> Option<String> {
    let t = theme.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("unclear") || t.eq_ignore_ascii_case("none") {
        return None;
    }
    let words = t.replace('_', " ");
    let mut chars = words.chars();
    let first = chars.next()?.to_uppercase().collect::<String>();
    Some(first + chars.as_str())
}

/// Most repeated mistake themes in the user's reviewed games (count >= 2, top 4)
/// plus a one-line note on the classes.
pub(crate) fn mistake_patterns(
    rows: &[ReviewedMistake],
    user_side: impl Fn(&ReviewedMistake) -> Option<String>,
) -> (Vec<(String, u32)>, String) {
    let mut themes: BTreeMap<String, u32> = BTreeMap::new();
    let (mut blunders, mut mistakes, mut misses) = (0u32, 0u32, 0u32);
    for r in rows {
        let mover = forge_core::service::side_to_move_label(&r.fen);
        if user_side(r).is_some_and(|s| s != mover) {
            continue;
        }
        match r.class.as_str() {
            "Blunder" => blunders += 1,
            "Mistake" => mistakes += 1,
            _ => misses += 1,
        }
        if let Some(l) = theme_label(&r.theme) {
            *themes.entry(l).or_default() += 1;
        }
    }
    let mut top: Vec<(String, u32)> = themes.into_iter().filter(|(_, n)| *n >= 2).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top.truncate(4);
    let total = blunders + mistakes + misses;
    let note = if total == 0 {
        "Finish a game review to see which mistakes keep coming back.".to_string()
    } else {
        let plural = |n: u32, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
        format!(
            "Across your reviewed games: {}, {}, {}. No tactical theme repeats yet.",
            plural(blunders, "blunder"),
            plural(mistakes, "mistake"),
            plural(misses, "missed chance")
        )
    };
    (top, note)
}

/// The game list for a filter; the selected game always stays visible.
pub(crate) fn filter_games(all: &[GameEntry], filter: &str, selected: &str) -> Vec<GameEntry> {
    all.iter()
        .filter(|g| {
            g.id == selected
                || match filter {
                    "todo" => !g.reviewed,
                    "reviewed" => g.reviewed,
                    _ => true,
                }
        })
        .cloned()
        .collect()
}

fn checklist_line(
    analysed: bool,
    key: usize,
    visited: usize,
    review: Option<&GameReview>,
    running: Option<&Checklist>,
) -> String {
    if !analysed {
        return "Run Quick or Deep analysis to get your mistake checklist.".to_string();
    }
    if key == 0 {
        return "No mistakes on your side. Step to the last move to finish.".to_string();
    }
    if let Some(c) = running {
        return format!(
            "Checklist: {} of {} tried, {} found first time.",
            c.found.len() + c.missed.len(),
            c.plies.len(),
            c.found.len()
        );
    }
    let mut s = format!(
        "{key} mistake{} of yours, {visited} looked at.",
        if key == 1 { "" } else { "s" }
    );
    if let Some(r) = review.filter(|r| r.checklist_total > 0) {
        s.push_str(&format!(
            " Last checklist: found {} of {}.",
            r.checklist_found, r.checklist_total
        ));
    }
    s
}

// ---------- UI state ----------

fn user_side_for(app: &AppWindow, white: &str, black: &str) -> Option<String> {
    crate::dashboard_ctrl::resolve_game_user_side(
        white,
        black,
        app.get_lichess_username().as_str(),
        app.get_chesscom_username().as_str(),
    )
}

fn refresh_card(app: &AppWindow, review: Option<&GameReview>) {
    let b = app.global::<ReviewSessionBridge>();
    let status = match review.map(|r| r.status) {
        Some(ReviewStatus::Reviewed) => "reviewed",
        Some(ReviewStatus::Started) => "started",
        None => "none",
    };
    b.set_status(status.into());
    SESSION.with_borrow(|s| {
        let seen = s.key_plies.iter().filter(|p| s.visited.contains(p)).count();
        b.set_checklist_text(
            checklist_line(
                s.analysed,
                s.key_plies.len(),
                seen,
                review,
                s.checklist.as_ref(),
            )
            .into(),
        );
        b.set_has_mistakes(!s.key_plies.is_empty());
    });
}

fn refresh_card_from_db(app: &AppWindow, db: &SqliteStore) {
    let id = app.get_selected_game_id().to_string();
    let review = db.game_review(&id).ok().flatten();
    refresh_card(app, review.as_ref());
}

fn apply_game_list(app: &AppWindow) {
    let b = app.global::<ReviewSessionBridge>();
    let filter = b.get_filter().to_string();
    let selected = app.get_selected_game_id().to_string();
    GAME_LIST.with_borrow(|all| {
        let reviewed = all.iter().filter(|g| g.reviewed).count() as i32;
        b.set_count_all(all.len() as i32);
        b.set_count_reviewed(reviewed);
        b.set_count_todo(all.len() as i32 - reviewed);
        app.set_games(ModelRc::from(Rc::new(VecModel::from(filter_games(
            all, &filter, &selected,
        )))));
    });
}

/// Called by the dashboard refresh with every game.
pub(crate) fn set_game_list(app: &AppWindow, entries: Vec<GameEntry>) {
    GAME_LIST.with_borrow_mut(|l| *l = entries);
    apply_game_list(app);
}

fn update_list_entry(app: &AppWindow, game_id: &str, status: Option<ReviewStatus>) {
    GAME_LIST.with_borrow_mut(|l| {
        if let Some(g) = l.iter_mut().find(|g| g.id == game_id) {
            g.reviewed = status == Some(ReviewStatus::Reviewed);
            g.in_progress = status == Some(ReviewStatus::Started);
        }
    });
    apply_game_list(app);
}

/// Fill the Dashboard "From your reviews" card.
pub(crate) fn refresh_insights(app: &AppWindow, db: &SqliteStore) {
    let b = app.global::<ReviewSessionBridge>();
    let statuses = db.review_statuses().unwrap_or_default();
    let reviewed = statuses
        .values()
        .filter(|s| **s == ReviewStatus::Reviewed)
        .count();
    b.set_reviewed_games(reviewed as i32);
    b.set_total_games(db.games_count().unwrap_or(0) as i32);
    let rows = db.reviewed_game_mistakes().unwrap_or_default();
    let (top, note) = mistake_patterns(&rows, |r| user_side_for(app, &r.white, &r.black));
    b.set_patterns(ModelRc::from(Rc::new(VecModel::from(
        top.into_iter()
            .map(|(label, count)| PatternItem {
                label: label.into(),
                count: count as i32,
            })
            .collect::<Vec<_>>(),
    ))));
    b.set_patterns_note(note.into());
    let takeaways = db.recent_takeaways(4).unwrap_or_default();
    b.set_takeaways(ModelRc::from(Rc::new(VecModel::from(
        takeaways
            .into_iter()
            .map(|t| {
                let date = t.played_at.get(..10).unwrap_or(&t.played_at).to_string();
                TakeawayItem {
                    game_id: t.game_id.into(),
                    title: format!("{} vs {} · {date}", t.white, t.black).into(),
                    text: t.takeaway.into(),
                }
            })
            .collect::<Vec<_>>(),
    ))));
    b.set_queued_puzzles(db.review_puzzle_queue().map(|q| q.len()).unwrap_or(0) as i32);
}

// ---------- hooks called by Game Review ----------

/// A game is about to load: ignore cursor moves until [`game_opened`].
pub(crate) fn begin_load() {
    SESSION.with_borrow_mut(|s| *s = Session::default());
}

/// The game has loaded into the review models.
pub(crate) fn game_opened(app: &AppWindow, state: &std::sync::Arc<std::sync::Mutex<AppState>>) {
    let game_id = app.get_selected_game_id().to_string();
    if game_id.is_empty() {
        return;
    }
    let st = lock_state(state);
    let Some(game) = st.db.get_game_by_id(&game_id).ok().flatten() else {
        return;
    };
    let _ = st.db.start_game_review(&game_id);
    let review = st.db.game_review(&game_id).ok().flatten();

    let classes: Vec<String> = app
        .get_selected_game_classes()
        .iter()
        .map(|c| c.to_string())
        .collect();
    let movers: Vec<String> = app
        .get_selected_game_before_fens()
        .iter()
        .map(|f| forge_core::service::side_to_move_label(&f).to_string())
        .collect();
    let side = user_side_for(app, &game.white, &game.black);
    let n = app.get_selected_game_moves().row_count();
    SESSION.with_borrow_mut(|s| {
        *s = Session {
            game_id: game_id.clone(),
            key_plies: user_mistake_plies(&classes, &movers, side.as_deref()),
            visited: HashSet::new(),
            last_index: n.checked_sub(1),
            analysed: classes.iter().any(|c| !c.is_empty()),
            checklist: None,
        };
    });
    let b = app.global::<ReviewSessionBridge>();
    let note = review
        .as_ref()
        .map(|r| r.takeaway.clone())
        .unwrap_or_default();
    b.set_takeaway(note.clone().into());
    b.set_saved_takeaway(note.into());
    b.set_message(SharedString::default());
    refresh_card(app, review.as_ref());
    update_list_entry(app, &game_id, review.map(|r| r.status));
}

/// The review cursor moved to `idx` (by the user, autoplay or the transport buttons).
pub(crate) fn move_viewed(
    app: &AppWindow,
    state: &std::sync::Arc<std::sync::Mutex<AppState>>,
    idx: i32,
) {
    if idx < 0 {
        return;
    }
    let done = SESSION.with_borrow_mut(|s| {
        if s.game_id.is_empty() || s.game_id != app.get_selected_game_id().as_str() {
            return None;
        }
        s.visited.insert(idx as usize);
        Some(stepped_through(&s.key_plies, &s.visited, s.last_index))
    });
    let Some(done) = done else {
        return;
    };
    let st = lock_state(state);
    let reviewed = st
        .db
        .game_is_user_reviewed(app.get_selected_game_id().as_str());
    if done && !reviewed {
        finish_review(app, &st, "You stepped through every mistake");
    } else {
        refresh_card_from_db(app, &st.db);
    }
}

/// A checklist attempt on the mistake at `ply`.
pub(crate) fn checklist_attempt(ply: i32, correct: bool, hint_used: bool) {
    if ply < 0 {
        return;
    }
    let ply = ply as usize;
    SESSION.with_borrow_mut(|s| {
        s.visited.insert(ply);
        if let Some(c) = s.checklist.as_mut() {
            if !correct || hint_used {
                c.missed.insert(ply);
            } else if !c.missed.contains(&ply) {
                c.found.insert(ply);
            }
        }
    });
}

pub(crate) fn checklist_cancel() {
    SESSION.with_borrow_mut(|s| s.checklist = None);
}

/// The last mistake of the checklist is behind us: store the result and finish.
pub(crate) fn checklist_done(app: &AppWindow, st: &AppState) -> Option<String> {
    let c = SESSION.with_borrow_mut(|s| s.checklist.take())?;
    let game_id = app.get_selected_game_id().to_string();
    let total = c.plies.len() as u32;
    let found = c.found.len() as u32;
    let _ = st.db.record_review_checklist(&game_id, total, found);
    let head = format!("Checklist done: you found {found} of {total} better moves");
    Some(finish_review(app, st, &head))
}

/// Mark the selected game reviewed and queue its puzzles. Returns the message shown.
fn finish_review(app: &AppWindow, st: &AppState, head: &str) -> String {
    let game_id = app.get_selected_game_id().to_string();
    let _ = st.db.set_game_reviewed(&game_id, true);
    let queued = st.db.queue_review_puzzles(&game_id, None).unwrap_or(0);
    let tail = if queued > 0 {
        format!(
            "{queued} puzzle{} from this game {} first in Puzzles.",
            if queued == 1 { "" } else { "s" },
            if queued == 1 { "is" } else { "are" }
        )
    } else if !st.db.is_game_puzzle_scanned(&game_id)
        && SESSION.with_borrow(|s| !s.key_plies.is_empty())
    {
        make_puzzles_for(app, &game_id, st.stockfish_path.clone());
        "Making puzzles from your mistakes…".to_string()
    } else {
        String::new()
    };
    let msg = format!("{head}. Marked reviewed. {tail}")
        .trim()
        .to_string();
    app.global::<ReviewSessionBridge>()
        .set_message(msg.clone().into());
    let review = st.db.game_review(&game_id).ok().flatten();
    refresh_card(app, review.as_ref());
    update_list_entry(app, &game_id, Some(ReviewStatus::Reviewed));
    refresh_insights(app, &st.db);
    msg
}

/// Scan one game for puzzles in the background, then queue them.
fn make_puzzles_for(app: &AppWindow, game_id: &str, stockfish_path: String) {
    let db_path = DB_PATH.with_borrow(|p| p.clone());
    if db_path.is_empty() {
        return;
    }
    let weak = app.as_weak();
    let game_id = game_id.to_string();
    std::thread::spawn(move || {
        let opts = MakeOptions {
            game_id: Some(game_id.clone()),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let result = ForgeService::open_existing(&db_path, Some(&stockfish_path))
            .and_then(|mut svc| svc.make_game_puzzles(&opts, &cancel, |_| {}));
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let Some(state) = STATE.with_borrow(|s| s.clone()) else {
                return;
            };
            let st = lock_state(&state);
            let msg = match result {
                Ok(_) => match st.db.queue_review_puzzles(&game_id, None) {
                    Ok(0) | Err(_) => "No puzzle-worthy positions in this game.".to_string(),
                    Ok(n) => format!(
                        "{n} puzzle{} from this game {} first in Puzzles.",
                        if n == 1 { "" } else { "s" },
                        if n == 1 { "is" } else { "are" }
                    ),
                },
                Err(e) => format!("Could not make puzzles: {e}"),
            };
            if app.get_selected_game_id().as_str() == game_id {
                app.global::<ReviewSessionBridge>()
                    .set_message(format!("Marked reviewed. {msg}").into());
            }
            refresh_insights(&app, &st.db);
        });
    });
}

thread_local! {
    static STATE: RefCell<Option<std::sync::Arc<std::sync::Mutex<AppState>>>> =
        const { RefCell::new(None) };
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    DB_PATH.with_borrow_mut(|p| *p = ctx.db_path.to_string());
    STATE.with_borrow_mut(|s| *s = Some(ctx.state.clone()));
    let b = app.global::<ReviewSessionBridge>();
    {
        let weak = app.as_weak();
        b.on_set_filter(move |f| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            app.global::<ReviewSessionBridge>().set_filter(f);
            apply_game_list(&app);
        });
    }
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        b.on_toggle_reviewed(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let game_id = app.get_selected_game_id().to_string();
            if game_id.is_empty() {
                return;
            }
            let st = lock_state(&state);
            if st.db.game_is_user_reviewed(&game_id) {
                let _ = st.db.set_game_reviewed(&game_id, false);
                app.global::<ReviewSessionBridge>()
                    .set_message("Review reopened.".into());
                refresh_card_from_db(&app, &st.db);
                update_list_entry(&app, &game_id, Some(ReviewStatus::Started));
                refresh_insights(&app, &st.db);
            } else {
                finish_review(&app, &st, "Done");
            }
        });
    }
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        b.on_save_takeaway(move |text| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let game_id = app.get_selected_game_id().to_string();
            if game_id.is_empty() {
                return;
            }
            let st = lock_state(&state);
            let b = app.global::<ReviewSessionBridge>();
            match st.db.set_review_takeaway(&game_id, &text) {
                Ok(()) => {
                    let t: SharedString = text.trim().into();
                    b.set_takeaway(t.clone());
                    b.set_saved_takeaway(t);
                    b.set_message("Note saved.".into());
                }
                Err(e) => b.set_message(format!("Could not save the note: {e}").into()),
            }
            refresh_insights(&app, &st.db);
        });
    }
    {
        let weak = app.as_weak();
        b.on_start_checklist(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let plies = SESSION.with_borrow(|s| s.key_plies.clone());
            if plies.is_empty() {
                return;
            }
            SESSION.with_borrow_mut(|s| {
                s.checklist = Some(Checklist {
                    plies,
                    ..Default::default()
                })
            });
            app.global::<ReviewSessionBridge>()
                .set_message("Find a better move than the one you played. Next moves on.".into());
            app.set_selected_move_index(-1);
            app.invoke_review_start_retry_mistakes();
            if !app.get_retry_mistake_active() {
                checklist_cancel();
            }
            refresh_card_from_db_lazy(&app);
        });
    }
    {
        let weak = app.as_weak();
        b.on_open_game(move |id| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            app.invoke_select_screen("review".into());
            app.invoke_select_game(id);
        });
    }
    {
        let weak = app.as_weak();
        b.on_open_puzzles(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            app.invoke_select_screen("puzzles".into());
            app.invoke_load_puzzle();
        });
    }
}

fn refresh_card_from_db_lazy(app: &AppWindow) {
    if let Some(state) = STATE.with_borrow(|s| s.clone()) {
        let st = lock_state(&state);
        refresh_card_from_db(app, &st.db);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn mistakes_are_the_users_side_only() {
        let classes = s(&["Book", "Blunder", "Mistake", "Good", "Miss", "Inaccuracy"]);
        let movers = s(&["White", "Black", "White", "Black", "White", "Black"]);
        assert_eq!(
            user_mistake_plies(&classes, &movers, Some("White")),
            vec![2, 4]
        );
        assert_eq!(
            user_mistake_plies(&classes, &movers, Some("Black")),
            vec![1]
        );
        assert_eq!(user_mistake_plies(&classes, &movers, None), vec![1, 2, 4]);
    }

    #[test]
    fn stepping_through_needs_every_mistake_and_the_end() {
        let mut v = HashSet::new();
        v.insert(9);
        assert!(!stepped_through(&[3, 5], &v, Some(9)));
        v.insert(3);
        v.insert(5);
        assert!(stepped_through(&[3, 5], &v, Some(9)));
        assert!(stepped_through(&[], &[9].into_iter().collect(), Some(9)));
        assert!(!stepped_through(&[], &v, None));
    }

    #[test]
    fn patterns_count_repeated_themes_for_the_user() {
        let row = |fen_side: &str, class: &str, theme: &str| ReviewedMistake {
            game_id: "g".into(),
            white: "me".into(),
            black: "bot".into(),
            fen: format!("8/8/8/8/8/8/8/K6k {fen_side} - - 0 1"),
            class: class.into(),
            theme: theme.into(),
        };
        let rows = vec![
            row("w", "Blunder", "hanging_piece"),
            row("w", "Mistake", "hanging_piece"),
            row("w", "Miss", "fork"),
            row("w", "Blunder", "unclear"),
            row("b", "Blunder", "fork"), // the opponent's
        ];
        let (top, note) = mistake_patterns(&rows, |_| Some("White".into()));
        assert_eq!(top, vec![("Hanging piece".to_string(), 2)]);
        assert!(note.contains("2 blunders") && note.contains("1 missed chance"));
        let (none, empty) = mistake_patterns(&[], |_| None);
        assert!(none.is_empty() && empty.starts_with("Finish a game review"));
        assert_eq!(theme_label("unclear"), None);
        assert_eq!(
            theme_label("back_rank_weakness").as_deref(),
            Some("Back rank weakness")
        );
    }

    #[test]
    fn filter_keeps_the_selected_game() {
        let e = |id: &str, reviewed: bool| GameEntry {
            id: id.into(),
            reviewed,
            ..Default::default()
        };
        let all = vec![e("a", true), e("b", false), e("c", true)];
        let ids = |v: Vec<GameEntry>| v.into_iter().map(|g| g.id.to_string()).collect::<Vec<_>>();
        assert_eq!(ids(filter_games(&all, "todo", "")), vec!["b"]);
        assert_eq!(ids(filter_games(&all, "todo", "c")), vec!["b", "c"]);
        assert_eq!(ids(filter_games(&all, "reviewed", "")), vec!["a", "c"]);
        assert_eq!(filter_games(&all, "all", "").len(), 3);
    }
}
