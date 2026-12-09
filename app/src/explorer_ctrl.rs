//! Opening explorer glue (Builder): background `explore_position` queries with a
//! generation guard, and adoption of an explored move into the repertoire.

use crate::state::*;
use crate::*;
use forge_core::service::{AdoptMoveResult, ExplorerReport, ForgeService};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

thread_local! {
    static GEN: Cell<u64> = const { Cell::new(0) };
    /// One-shot message (e.g. adoption result) prefixed to the next explorer status.
    static NOTE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// A result is current only if no newer query was issued since.
pub(crate) fn is_current(result_gen: u64, latest_gen: u64) -> bool {
    result_gen == latest_gen
}

pub(crate) fn explorer_entries(report: &ExplorerReport) -> Vec<ExplorerMoveEntry> {
    report
        .moves
        .iter()
        .map(|m| ExplorerMoveEntry {
            uci: slint::SharedString::from(m.uci.as_str()),
            san: slint::SharedString::from(m.san.as_str()),
            games: m.master_games.clamp(0, i32::MAX as i64) as i32,
            games_text: slint::SharedString::from(crate::board_ui::games_count_text(
                m.master_games,
            )),
            white_pct: m.white_pct,
            draw_pct: m.draw_pct,
            black_pct: m.black_pct,
            in_repertoire: m.in_repertoire,
            opening: slint::SharedString::from(m.opening_name.as_deref().unwrap_or_default()),
        })
        .collect()
}

pub(crate) fn explorer_status_text(report: &ExplorerReport) -> String {
    let master = report.moves.iter().filter(|m| m.master_games > 0).count();
    let rep = report.moves.iter().filter(|m| m.in_repertoire).count();
    if !report.tree_available && rep == 0 {
        "No master tree yet — use Build Opening Tree".to_string()
    } else {
        format!("{master} master moves · {rep} in repertoire")
    }
}

pub(crate) fn adopt_status_text(r: &AdoptMoveResult) -> String {
    let mut s = format!(
        "Added {} to repertoire ({} new move(s))",
        r.san, r.new_edges
    );
    if r.course_line_id.is_some() {
        s.push_str(", saved as a course line");
    }
    s
}

fn apply_result(app: &AppWindow, result_gen: u64, result: Result<ExplorerReport, String>) {
    if !is_current(result_gen, GEN.with(Cell::get)) {
        return;
    }
    let note = NOTE.with(|n| n.borrow_mut().take());
    let (entries, name, status) = match result {
        Ok(report) => (
            explorer_entries(&report),
            report.opening_name.clone().unwrap_or_default(),
            explorer_status_text(&report),
        ),
        Err(e) => (
            Vec::new(),
            String::new(),
            format!("Explorer unavailable: {e}"),
        ),
    };
    let status = match note {
        Some(n) => format!("{n} · {status}"),
        None => status,
    };
    app.set_explorer_moves(slint::ModelRc::from(Rc::new(slint::VecModel::from(
        entries,
    ))));
    app.set_explorer_opening_name(slint::SharedString::from(name));
    app.set_explorer_status(slint::SharedString::from(status));
}

/// Short-lived connection without engine discovery (the explorer never evaluates).
fn open_service(db_path: &str) -> Result<ForgeService, String> {
    db_manager::SqliteStore::new(db_path).map(|db| ForgeService::from_store(db, db_path, ""))
}

/// Query the explorer for `fen` on a background thread (own DB connection).
pub(crate) fn refresh(db_path: Arc<str>, weak: slint::Weak<AppWindow>, fen: String, color: String) {
    let generation = GEN.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    // Clear rows from the previous position at once so a stale row can never be
    // played or adopted against the new builder line.
    if let Some(app) = weak.upgrade() {
        app.set_explorer_moves(slint::ModelRc::from(Rc::new(slint::VecModel::<
            ExplorerMoveEntry,
        >::default())));
        app.set_explorer_status(slint::SharedString::from("Loading explorer…"));
    }
    std::thread::spawn(move || {
        let result = open_service(&db_path).and_then(|svc| svc.explore_position(&fen, &color));
        let _ = weak.upgrade_in_event_loop(move |app| apply_result(&app, generation, result));
    });
}

/// Adopt `uci` (played after the staged builder line) into the repertoire.
pub(crate) fn adopt_move(
    ctx: &AppCtx,
    weak: &slint::Weak<AppWindow>,
    app: &AppWindow,
    uci: String,
) {
    let (busy, path, side) = {
        let st = lock_state(&ctx.state);
        (
            st.adopt_explorer_busy.clone(),
            st.builder_staged_uci.clone(),
            st.builder_color.clone(),
        )
    };
    if busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
        app.set_explorer_status(slint::SharedString::from("Adoption already running…"));
        return;
    }
    let guard = BusyGuard(busy);
    // Only the Builder's own chapter picker applies here: the Import page's
    // target may belong to the other side's course.
    let chapter = app.get_builder_target_chapter_id().to_string();
    let chapter = (!chapter.is_empty()).then_some(chapter);
    app.set_explorer_status(slint::SharedString::from("Adding move to repertoire…"));

    let (db_path, state, refresh_data, weak) = (
        ctx.db_path.clone(),
        ctx.state.clone(),
        ctx.refresh_data.clone(),
        weak.clone(),
    );
    std::thread::spawn(move || {
        let _guard = guard;
        let result = open_service(&db_path)
            .and_then(|mut svc| svc.adopt_explorer_move(&path, &uci, &side, chapter.as_deref()));
        let weak2 = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |app| {
            let (note, ok) = match &result {
                Ok(r) => (adopt_status_text(r), true),
                Err(e) => (format!("Adopt failed: {e}"), false),
            };
            NOTE.with(|n| *n.borrow_mut() = Some(note.clone()));
            let color = lock_state(&state).builder_color.clone();
            refresh(db_path, weak2, app.get_builder_fen().to_string(), color);
            if ok {
                refresh_data();
            } else {
                app.set_explorer_status(slint::SharedString::from(note));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::service::ExplorerMove;

    fn mv(uci: &str, games: i64, rep: bool) -> ExplorerMove {
        ExplorerMove {
            uci: uci.into(),
            san: "e4".into(),
            master_games: games,
            white_wins: 0,
            draws: 0,
            black_wins: 0,
            white_pct: 50.0,
            draw_pct: 25.0,
            black_pct: 25.0,
            in_repertoire: rep,
            repertoire_move_id: None,
            opening_name: Some("King's Pawn".into()),
            eco: None,
        }
    }

    fn report(tree: bool, moves: Vec<ExplorerMove>) -> ExplorerReport {
        ExplorerReport {
            fen: String::new(),
            side: "White".into(),
            opening_name: None,
            tree_available: tree,
            moves,
        }
    }

    #[test]
    fn status_without_tree_or_repertoire_prompts_build() {
        assert_eq!(
            explorer_status_text(&report(false, vec![])),
            "No master tree yet — use Build Opening Tree"
        );
    }

    #[test]
    fn status_counts_master_and_repertoire_moves() {
        let r = report(
            true,
            vec![
                mv("e2e4", 1200, true),
                mv("d2d4", 900, false),
                mv("a2a3", 0, true),
            ],
        );
        assert_eq!(explorer_status_text(&r), "2 master moves · 2 in repertoire");
        let r = report(false, vec![mv("a2a3", 0, true)]);
        assert_eq!(explorer_status_text(&r), "0 master moves · 1 in repertoire");
    }

    #[test]
    fn entries_carry_counts_text_and_opening() {
        let e = explorer_entries(&report(true, vec![mv("e2e4", 34_500, true)]));
        assert_eq!(e[0].games, 34_500);
        assert_eq!(e[0].games_text.as_str(), "34.5k");
        assert_eq!(e[0].opening.as_str(), "King's Pawn");
        assert!(e[0].in_repertoire);
    }

    #[test]
    fn generation_guard_accepts_only_latest() {
        assert!(is_current(3, 3));
        assert!(!is_current(2, 3));
    }

    #[test]
    fn adopt_status_mentions_course_line() {
        let r = AdoptMoveResult {
            move_id: 1,
            san: "Nf3".into(),
            child_fen: String::new(),
            new_edges: 2,
            course_line_id: Some("l".into()),
        };
        assert_eq!(
            adopt_status_text(&r),
            "Added Nf3 to repertoire (2 new move(s)), saved as a course line"
        );
    }
}
