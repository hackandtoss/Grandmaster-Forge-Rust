//! Parallel batch analysis: analyze many stored games with several Stockfish workers whose
//! combined thread usage stays inside the global thread budget.
//!
//! Each worker runs the same `ForgeService::analyze_game_with_progress` code as single-game
//! analysis, so a game's results mean exactly the same thing; only the scheduling differs.

use crate::service::{ForgeService, ANALYSIS_CANCELLED};
use engine_controller::budget::{self, EngineRole};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchProgress {
    pub done: usize,
    pub failed: usize,
    pub total: usize,
    pub workers: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BatchReport {
    pub analyzed: usize,
    pub failed: Vec<(String, String)>,
    pub cancelled: bool,
    pub workers: usize,
    pub threads_per_worker: usize,
}

/// Ids of stored games that have positions but no analysis yet (newest first, at most `limit`).
pub fn unanalyzed_game_ids(svc: &ForgeService, limit: usize) -> Result<Vec<String>, String> {
    Ok(svc
        .list_games(usize::MAX)?
        .into_iter()
        .filter(|g| g.total_plies > 0 && g.analyzed_plies == 0)
        .take(limit)
        .map(|g| g.id)
        .collect())
}

/// Analyze `ids` at `depth` with up to `max_workers` parallel engines.
///
/// The worker count comes from the performance budget (see `budget::plan_batch_workers`);
/// each worker gets `budget / workers` Stockfish threads. `cancel` stops cleanly between
/// plies. `on_progress` may be called from any worker thread.
pub fn analyze_games_parallel(
    db_path: &str,
    stockfish_path: &str,
    ids: &[String],
    depth: u32,
    max_workers: usize,
    cancel: &Arc<AtomicBool>,
    on_progress: &(dyn Fn(BatchProgress) + Sync),
) -> BatchReport {
    let cap = budget::current_budget().threads;
    let (workers, threads) = budget::plan_batch_workers(cap, ids.len(), max_workers);
    let mut report = BatchReport {
        workers,
        threads_per_worker: threads,
        ..Default::default()
    };
    if ids.is_empty() {
        return report;
    }
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let failures: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let total = ids.len();
    let emit = |failed: usize| {
        on_progress(BatchProgress {
            done: done.load(Ordering::SeqCst),
            failed,
            total,
            workers,
        })
    };
    emit(0);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let mut svc = match ForgeService::open_existing(db_path, Some(stockfish_path)) {
                    Ok(s) => s,
                    Err(e) => {
                        failures
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push(("(database)".to_string(), e));
                        return;
                    }
                };
                svc.cancel = Some(cancel.clone());
                budget::with_role(EngineRole::Batch { threads }, || loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(id) = ids.get(i) else { break };
                    match svc.analyze_game(id, depth) {
                        Ok(_) => {
                            done.fetch_add(1, Ordering::SeqCst);
                        }
                        Err(e) if e == ANALYSIS_CANCELLED => break,
                        Err(e) => {
                            done.fetch_add(1, Ordering::SeqCst);
                            failures
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .push((id.clone(), e));
                        }
                    }
                    let failed = failures.lock().unwrap_or_else(|p| p.into_inner()).len();
                    emit(failed);
                });
            });
        }
    });

    report.failed = failures.into_inner().unwrap_or_else(|p| p.into_inner());
    report.analyzed = done
        .load(Ordering::SeqCst)
        .saturating_sub(report.failed.len());
    report.cancelled = cancel.load(Ordering::Relaxed);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_batch_reports_plan_without_spawning() {
        let cancel = Arc::new(AtomicBool::new(false));
        let r = analyze_games_parallel("nope.db", "nope", &[], 8, 4, &cancel, &|_| {});
        assert_eq!(r.analyzed, 0);
        assert!(r.workers >= 1 && r.threads_per_worker >= 1);
    }

    #[test]
    fn bad_database_is_reported_not_panicked() {
        let cancel = Arc::new(AtomicBool::new(false));
        let ids = vec!["g1".to_string()];
        let r = analyze_games_parallel(
            "/definitely/not/a/dir/x.db",
            "nope",
            &ids,
            8,
            2,
            &cancel,
            &|_| {},
        );
        assert_eq!(r.analyzed, 0);
        assert!(!r.failed.is_empty());
    }

    #[test]
    fn cancelled_flag_stops_before_work() {
        let dir = std::env::temp_dir().join(format!("gf-batch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("t.db");
        let svc = ForgeService::open(db.to_str().unwrap(), Some("mock")).unwrap();
        drop(svc);
        let cancel = Arc::new(AtomicBool::new(true));
        let ids = vec!["a".to_string(), "b".to_string()];
        let r = analyze_games_parallel(db.to_str().unwrap(), "mock", &ids, 8, 2, &cancel, &|_| {});
        assert!(r.cancelled);
        assert_eq!(r.analyzed, 0);
        assert!(r.failed.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
