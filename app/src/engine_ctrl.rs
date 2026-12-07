//! Engine status indicator: probes the configured Stockfish on a background
//! thread and keeps `engine-*` UI properties plus the mock-engine banner in sync.

use crate::state::*;
use crate::*;
use engine_controller::{probe_engine, EngineInfo};
use forge_core::service::{engine_notice, find_stockfish_path};
use std::sync::atomic::{AtomicU64, Ordering};

const MOCK_NOTICE: &str = "No real Stockfish found — evaluations are placeholders. \
    Install Stockfish or set STOCKFISH_PATH in .env.";

pub(crate) fn path_is_mock(path: &str) -> bool {
    path.contains("mock-stockfish")
}

pub(crate) fn detecting_text() -> &'static str {
    "Detecting engine…"
}

/// UI status line for a finished probe.
pub(crate) fn engine_status_text(result: &Result<EngineInfo, String>) -> String {
    match result {
        Ok(info) if info.is_mock => "Mock engine".to_string(),
        Ok(info) => info.name.clone(),
        Err(e) => format!("Engine failed: {e}"),
    }
}

/// Persistent warning banner text: only for a mock engine.
pub(crate) fn engine_notice_text(path: &str, result: &Result<EngineInfo, String>) -> String {
    let mock = match result {
        Ok(info) => info.is_mock,
        Err(_) => path_is_mock(path),
    };
    if mock {
        engine_notice(path).unwrap_or_else(|| MOCK_NOTICE.to_string())
    } else {
        String::new()
    }
}

fn set_detecting(app: &AppWindow, path: &str) {
    app.set_engine_path(slint::SharedString::from(path));
    app.set_engine_is_mock(path_is_mock(path));
    app.set_engine_failed(false);
    app.set_engine_status_text(slint::SharedString::from(detecting_text()));
    app.set_engine_notice(slint::SharedString::from(
        engine_notice(path).unwrap_or_default(),
    ));
}

/// Probe `path` off the UI thread; stale results (superseded by a newer rescan) are dropped.
fn spawn_probe(
    app_weak: slint::Weak<AppWindow>,
    path: String,
    generation: u64,
    latest: Arc<AtomicU64>,
) {
    std::thread::spawn(move || {
        let result = probe_engine(&path);
        let _ = slint::invoke_from_event_loop(move || {
            if latest.load(Ordering::SeqCst) != generation {
                return;
            }
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let mock = match &result {
                Ok(info) => info.is_mock,
                Err(_) => path_is_mock(&path),
            };
            app.set_engine_is_mock(mock);
            app.set_engine_failed(result.is_err());
            app.set_engine_status_text(slint::SharedString::from(engine_status_text(&result)));
            app.set_engine_notice(slint::SharedString::from(engine_notice_text(
                &path, &result,
            )));
        });
    });
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let latest = Arc::new(AtomicU64::new(1));
    let path = lock_state(&ctx.state).stockfish_path.clone();
    set_detecting(app, &path);
    spawn_probe(app.as_weak(), path, 1, latest.clone());

    let state = ctx.state.clone();
    let app_weak = app.as_weak();
    app.on_engine_rescan(move || {
        let generation = latest.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(app) = app_weak.upgrade() {
            app.set_engine_status_text(slint::SharedString::from(detecting_text()));
        }
        let state = state.clone();
        let app_weak = app_weak.clone();
        let latest = latest.clone();
        std::thread::spawn(move || {
            let path = find_stockfish_path();
            lock_state(&state).stockfish_path = path.clone();
            let aw = app_weak.clone();
            let p = path.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = aw.upgrade() {
                    set_detecting(&app, &p);
                }
            });
            spawn_probe(app_weak, path, generation, latest);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, is_mock: bool) -> EngineInfo {
        EngineInfo {
            path: "x".into(),
            name: name.into(),
            is_mock,
        }
    }

    #[test]
    fn status_text_covers_real_mock_and_failure() {
        assert_eq!(
            engine_status_text(&Ok(info("Stockfish 17.1", false))),
            "Stockfish 17.1"
        );
        assert_eq!(engine_status_text(&Ok(info("Mock", true))), "Mock engine");
        assert_eq!(
            engine_status_text(&Err("failed to start engine: nope".into())),
            "Engine failed: failed to start engine: nope"
        );
    }

    #[test]
    fn notice_only_for_mock_engines() {
        assert_eq!(
            engine_notice_text("C:/sf/stockfish.exe", &Ok(info("Stockfish 17", false))),
            ""
        );
        assert!(
            engine_notice_text("C:/t/mock-stockfish.exe", &Ok(info("Mock", true)))
                .contains("placeholders")
        );
        assert!(engine_notice_text("/odd/path", &Ok(info("Mock", true))).contains("placeholders"));
        assert_eq!(engine_notice_text("/sf", &Err("boom".into())), "");
    }

    #[test]
    fn mock_detection_by_path() {
        assert!(path_is_mock("target/debug/mock-stockfish.exe"));
        assert!(!path_is_mock("stockfish.exe"));
    }
}
