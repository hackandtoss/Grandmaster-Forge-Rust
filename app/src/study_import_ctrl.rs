//! "Import Lichess study" field on the Import page.

use crate::state::*;
use crate::util::*;
use crate::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let db_path = ctx.db_path.clone();
    let refresh = ctx.refresh_data.clone();
    let app_weak = app.as_weak();
    let busy = Arc::new(AtomicBool::new(false));
    app.global::<StudyImportBridge>()
        .on_import_study(move |input, side| {
            let input = input.trim().to_string();
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let bridge = app.global::<StudyImportBridge>();
            if input.is_empty() {
                bridge.set_status("Enter a study id, URL or .pgn path.".into());
                return;
            }
            if busy.swap(true, Ordering::SeqCst) {
                bridge.set_status("Study import already running...".into());
                return;
            }
            bridge.set_status("Importing study...".into());
            let side = side.to_string();
            let db_path = db_path.clone();
            let weak = app_weak.clone();
            let busy = busy.clone();
            let refresh = refresh.clone();
            std::thread::spawn(move || {
                let result = open_thread_db(&db_path).and_then(|mut db| {
                    forge_core::study_import::import_study_input(&mut db, &input, &side, None)
                });
                busy.store(false, Ordering::SeqCst);
                let ok = result.is_ok();
                let msg = match result {
                    Ok(r) => format!(
                        "Imported \"{}\": {} chapters, {} lines ({} new).{}",
                        r.title,
                        r.chapters,
                        r.lines,
                        r.new_lines,
                        if r.skipped.is_empty() {
                            String::new()
                        } else {
                            format!(" Skipped: {}.", r.skipped.join("; "))
                        }
                    ),
                    Err(e) => format!("Study import failed: {e}"),
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = weak.upgrade() {
                        app.global::<StudyImportBridge>().set_status(msg.into());
                    }
                    if ok {
                        refresh();
                    }
                });
            });
        });
}
