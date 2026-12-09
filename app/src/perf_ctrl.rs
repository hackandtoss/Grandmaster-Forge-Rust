//! Settings -> Performance: hardware summary, profile/thread budget, GPU toggle for the
//! optional lc0/Maia engine, and parallel batch analysis of unreviewed games.

use crate::state::*;
use crate::ui::PerfBridge;
use crate::*;
use engine_controller::budget::{self, Budget, PerfSettings, Profile};
use engine_controller::hw::{self, HwInfo};
use forge_core::batch;
use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const KEY_PROFILE: &str = "perf_profile";
const KEY_CUSTOM: &str = "perf_custom_threads";
const KEY_GPU: &str = "perf_gpu_enabled";
const KEY_BACKEND: &str = "perf_gpu_backend";
const BATCH_DEPTH: u32 = 10;

/// Parse persisted settings (missing/garbled values fall back to the defaults).
pub(crate) fn settings_from_values(
    profile: Option<&str>,
    custom: Option<&str>,
    gpu: Option<&str>,
    backend: Option<&str>,
) -> PerfSettings {
    let d = PerfSettings::default();
    PerfSettings {
        profile: profile.and_then(Profile::parse).unwrap_or(d.profile),
        custom_threads: custom
            .and_then(|c| c.trim().parse::<usize>().ok())
            .map(|c| c.max(1))
            .unwrap_or(d.custom_threads),
        gpu_enabled: matches!(gpu.map(str::trim), Some("true" | "1")),
        gpu_backend: backend
            .map(str::trim)
            .filter(|b| !b.is_empty() && *b != "auto")
            .map(str::to_string),
    }
}

pub(crate) fn budget_text(profile: Profile, b: Budget) -> String {
    format!(
        "{}: up to {} engine thread{} and {} MB hash in total, shared by all running engines.",
        profile.label(),
        b.threads,
        if b.threads == 1 { "" } else { "s" },
        b.hash_mb
    )
}

pub(crate) fn gpu_note(hw: &HwInfo) -> String {
    match hw.best_gpu() {
        None => "No compatible GPU detected".to_string(),
        Some(g) => format!(
            "Run Maia on {} ({}). Off = CPU backend.",
            g.name,
            g.vendor.label()
        ),
    }
}

fn logical_cores() -> usize {
    hw::cached()
        .map(|h| h.logical_cores)
        .unwrap_or_else(|| HwInfo::fallback().logical_cores)
}

fn save(state: &Arc<Mutex<AppState>>, s: &PerfSettings) {
    let mut st = lock_state(state);
    let _ = st.db.set_setting(KEY_PROFILE, s.profile.as_str());
    let _ = st.db.set_setting(KEY_CUSTOM, &s.custom_threads.to_string());
    let _ = st
        .db
        .set_setting(KEY_GPU, if s.gpu_enabled { "true" } else { "false" });
    let _ = st
        .db
        .set_setting(KEY_BACKEND, s.gpu_backend.as_deref().unwrap_or("auto"));
}

/// Push current settings/hardware values into the UI (UI thread only; never blocks).
fn refresh_view(app: &AppWindow, state: &Arc<Mutex<AppState>>) {
    let bridge = app.global::<PerfBridge>();
    let s = budget::settings();
    let fallback = HwInfo::fallback();
    let hw_now = hw::cached();
    let hw_ref = hw_now.unwrap_or(&fallback);
    bridge.set_hw_summary(
        match hw_now {
            Some(h) => h.summary_line(),
            None => "Detecting hardware…".to_string(),
        }
        .into(),
    );
    bridge.set_profile(s.profile.as_str().into());
    bridge.set_custom_threads(
        s.custom_threads
            .min(budget::max_threads(hw_ref.logical_cores)) as i32,
    );
    bridge.set_max_threads(budget::max_threads(hw_ref.logical_cores) as i32);
    bridge.set_budget_text(budget_text(s.profile, budget::current_budget_nonblocking()).into());
    let has_gpu = hw_now.is_some_and(|h| h.has_gpu());
    bridge.set_gpu_available(has_gpu);
    bridge.set_gpu_enabled(has_gpu && s.gpu_enabled);
    bridge.set_gpu_note(gpu_note(hw_ref).into());

    // lc0 backend probing runs lc0 once, so do it off the UI thread.
    let install = lock_state(state).play_maia_install.clone();
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let line = match install.as_ref() {
            None => engine_controller::maia::settings_line(None, None, false),
            Some(i) => {
                let choice = engine_controller::maia::current_backend_choice(i);
                engine_controller::maia::settings_line(
                    Some(i),
                    Some(&choice),
                    budget::settings().gpu_enabled,
                )
            }
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = weak.upgrade() {
                app.global::<PerfBridge>().set_maia_line(line.into());
            }
        });
    });
}

fn update_settings(
    app: &AppWindow,
    state: &Arc<Mutex<AppState>>,
    f: impl FnOnce(&mut PerfSettings),
) {
    let mut s = budget::settings();
    f(&mut s);
    budget::set_settings(s.clone());
    save(state, &s);
    refresh_view(app, state);
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    // Load persisted settings before any engine is created.
    {
        let st = lock_state(&ctx.state);
        let get = |k: &str| st.db.get_setting(k).ok().flatten();
        let s = settings_from_values(
            get(KEY_PROFILE).as_deref(),
            get(KEY_CUSTOM).as_deref(),
            get(KEY_GPU).as_deref(),
            get(KEY_BACKEND).as_deref(),
        );
        budget::set_settings(s);
    }
    hw::start_background_detect();
    refresh_view(app, &ctx.state);

    // Poll until the background detection finishes, then refresh once and stop.
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        let timer = std::rc::Rc::new(slint::Timer::default());
        let timer_in = timer.clone();
        timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(400),
            move || {
                if hw::cached().is_some() {
                    timer_in.stop();
                    if let Some(app) = weak.upgrade() {
                        // The thread pool was sized from the fallback until now.
                        budget::set_settings(budget::settings());
                        refresh_view(&app, &state);
                    }
                }
            },
        );
        std::mem::forget(timer); // keep the timer alive for the app's lifetime
    }

    let bridge = app.global::<PerfBridge>();
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        bridge.on_set_profile(move |p| {
            let (Some(app), Some(profile)) = (weak.upgrade(), Profile::parse(p.as_str())) else {
                return;
            };
            update_settings(&app, &state, |s| s.profile = profile);
        });
    }
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        bridge.on_set_custom_threads(move |n| {
            let Some(app) = weak.upgrade() else { return };
            let max = budget::max_threads(logical_cores());
            update_settings(&app, &state, |s| {
                s.custom_threads = (n.max(1) as usize).min(max);
            });
        });
    }
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        bridge.on_toggle_gpu(move || {
            let Some(app) = weak.upgrade() else { return };
            if !hw::cached().is_some_and(|h| h.has_gpu()) {
                return;
            }
            update_settings(&app, &state, |s| s.gpu_enabled = !s.gpu_enabled);
            // A Maia engine started with the old backend must restart.
            let maia = lock_state(&state).play_maia_engine.clone();
            *maia.lock().unwrap_or_else(|e| e.into_inner()) = None;
        });
    }

    let cancel: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
    {
        let cancel = cancel.clone();
        bridge.on_cancel_batch(move || {
            if let Some(flag) = cancel.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                flag.store(true, Ordering::Relaxed);
            }
        });
    }
    {
        let weak = app.as_weak();
        let state = ctx.state.clone();
        let refresh = ctx.refresh_data.clone();
        bridge.on_start_batch(move || {
            let Some(app) = weak.upgrade() else { return };
            let bridge = app.global::<PerfBridge>();
            if bridge.get_batch_busy() {
                return;
            }
            bridge.set_batch_busy(true);
            bridge.set_batch_progress(0.0);
            bridge.set_batch_text("Looking for unreviewed games…".into());
            let flag = Arc::new(AtomicBool::new(false));
            *cancel.lock().unwrap_or_else(|e| e.into_inner()) = Some(flag.clone());
            let (db_path, sf_path) = {
                let st = lock_state(&state);
                (st.db_path.to_string(), st.stockfish_path.clone())
            };
            let weak = weak.clone();
            let refresh = refresh.clone();
            std::thread::spawn(move || {
                let finish = |text: String, weak: slint::Weak<AppWindow>, refresh: RefreshFn| {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = weak.upgrade() {
                            let b = app.global::<PerfBridge>();
                            b.set_batch_busy(false);
                            b.set_batch_text(text.into());
                        }
                        refresh();
                    });
                };
                let ids =
                    forge_core::service::ForgeService::open_existing(&db_path, Some(&sf_path))
                        .and_then(|svc| batch::unanalyzed_game_ids(&svc, 500));
                let ids = match ids {
                    Ok(ids) => ids,
                    Err(e) => return finish(format!("Could not list games: {e}"), weak, refresh),
                };
                if ids.is_empty() {
                    return finish(
                        "All games already have an engine review.".into(),
                        weak,
                        refresh,
                    );
                }
                let progress_weak = weak.clone();
                let report = batch::analyze_games_parallel(
                    &db_path,
                    &sf_path,
                    &ids,
                    BATCH_DEPTH,
                    8,
                    &flag,
                    &move |p| {
                        let weak = progress_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = weak.upgrade() {
                                let b = app.global::<PerfBridge>();
                                b.set_batch_progress(p.done as f32 / p.total.max(1) as f32);
                                b.set_batch_text(
                                    format!(
                                        "Analyzed {} of {} games ({} workers)",
                                        p.done, p.total, p.workers
                                    )
                                    .into(),
                                );
                            }
                        });
                    },
                );
                let text = if report.cancelled {
                    format!("Cancelled after {} game(s).", report.analyzed)
                } else if report.failed.is_empty() {
                    format!(
                        "Done: {} game(s) analyzed with {} worker(s) x {} thread(s).",
                        report.analyzed, report.workers, report.threads_per_worker
                    )
                } else {
                    format!(
                        "Done: {} analyzed, {} failed ({}).",
                        report.analyzed,
                        report.failed.len(),
                        report.failed[0].1
                    )
                };
                finish(text, weak, refresh);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_parse_with_fallbacks() {
        let d = settings_from_values(None, None, None, None);
        assert_eq!(d, PerfSettings::default());
        let s = settings_from_values(Some("max"), Some("6"), Some("true"), Some("onnx-dml"));
        assert_eq!(s.profile, Profile::Max);
        assert_eq!(s.custom_threads, 6);
        assert!(s.gpu_enabled);
        assert_eq!(s.gpu_backend.as_deref(), Some("onnx-dml"));
        let s = settings_from_values(Some("zzz"), Some("0"), Some("no"), Some("auto"));
        assert_eq!(s.profile, Profile::Balanced);
        assert_eq!(s.custom_threads, 1);
        assert!(!s.gpu_enabled);
        assert_eq!(s.gpu_backend, None);
    }

    #[test]
    fn budget_text_pluralises() {
        let one = budget_text(
            Profile::Light,
            Budget {
                threads: 1,
                hash_mb: 64,
            },
        );
        assert!(one.contains("1 engine thread and 64 MB"), "{one}");
        let many = budget_text(
            Profile::Max,
            Budget {
                threads: 15,
                hash_mb: 1872,
            },
        );
        assert!(many.starts_with("Max: up to 15 engine threads"), "{many}");
    }

    #[test]
    fn gpu_note_without_gpu() {
        let mut hw = HwInfo::fallback();
        hw.gpus.clear();
        assert_eq!(gpu_note(&hw), "No compatible GPU detected");
    }
}
