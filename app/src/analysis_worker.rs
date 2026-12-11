//! Background live-analysis worker: one thread owns a `StockfishEngine`, receives
//! position commands over a channel (latest wins) and streams MultiPV snapshots.
//! No UI types live here.

use engine_controller::{LiveInfo, Score, StockfishEngine};
use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Color, Position};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

const MAX_SAN_PLIES: usize = 10;
/// Live analysis stops on its own at this depth so an idle position does not burn a core forever.
const MAX_LIVE_DEPTH: u32 = 30;

#[derive(Debug, Clone, PartialEq)]
pub struct LiveLine {
    pub rank: u32,
    /// White-POV score: "+0.35", "-1.20", "0.00", "#3", "#-2".
    pub score_text: String,
    pub cp_white: Option<i32>,
    pub mate_white: Option<i32>,
    /// Numbered SAN, at most 10 plies.
    pub san_line: String,
    pub first_uci: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveSnapshot {
    pub fen: String,
    pub depth: u32,
    pub lines: Vec<LiveLine>,
    pub engine_name: String,
}

enum Cmd {
    SetPosition(String),
    Pause,
    Shutdown,
}

type StopSlot = Arc<Mutex<Arc<AtomicBool>>>;

pub struct AnalysisWorker {
    tx: Sender<Cmd>,
    stop: StopSlot,
    handle: Option<JoinHandle<()>>,
}

fn lock_slot(slot: &StopSlot) -> std::sync::MutexGuard<'_, Arc<AtomicBool>> {
    slot.lock().unwrap_or_else(|e| e.into_inner())
}

impl AnalysisWorker {
    pub fn spawn(
        engine_path: String,
        multipv: u32,
        on_update: impl Fn(LiveSnapshot) + Send + 'static,
        on_error: impl Fn(String) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop: StopSlot = Arc::new(Mutex::new(Arc::new(AtomicBool::new(false))));
        let slot = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            worker_loop(&engine_path, multipv.max(1), rx, slot, on_update, on_error);
        });
        Self {
            tx,
            stop,
            handle: Some(handle),
        }
    }

    /// Latest-wins: cancels the current search and analyzes `fen`.
    pub fn set_position(&self, fen: &str) {
        self.send(Cmd::SetPosition(fen.to_string()));
    }

    /// Stop searching but keep the engine process alive.
    pub fn pause(&self) {
        self.send(Cmd::Pause);
    }

    // Sending and raising the stop flag happen under the same lock the worker uses when it
    // drains the channel and installs a fresh flag, so a stop can never be lost or stale.
    fn send(&self, cmd: Cmd) {
        let guard = lock_slot(&self.stop);
        let _ = self.tx.send(cmd);
        guard.store(true, Ordering::Relaxed);
    }
}

impl AnalysisWorker {
    /// Tell the worker to stop and let it finish on its own, without waiting for it
    /// (for app exit, where waiting on another thread can hang).
    pub fn detach(mut self) {
        self.send(Cmd::Shutdown);
        self.handle.take();
    }
}

impl Drop for AnalysisWorker {
    fn drop(&mut self) {
        self.send(Cmd::Shutdown);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn worker_loop(
    engine_path: &str,
    multipv: u32,
    rx: Receiver<Cmd>,
    slot: StopSlot,
    on_update: impl Fn(LiveSnapshot),
    on_error: impl Fn(String),
) {
    let mut engine: Option<StockfishEngine> = None;
    while let Ok(first) = rx.recv() {
        // Coalesce: keep only the newest command; Shutdown always wins.
        let (cmd, flag) = {
            let mut guard = lock_slot(&slot);
            let mut cmd = first;
            while let Ok(next) = rx.try_recv() {
                if !matches!(cmd, Cmd::Shutdown) {
                    cmd = next;
                }
            }
            let fresh = Arc::new(AtomicBool::new(false));
            *guard = Arc::clone(&fresh);
            (cmd, fresh)
        };
        let fen = match cmd {
            Cmd::Shutdown => break,
            Cmd::Pause => continue,
            Cmd::SetPosition(fen) => fen,
        };

        let Some(pos) = parse_fen(&fen) else {
            on_error(format!("invalid FEN: {fen}"));
            continue;
        };
        if engine.is_none() {
            match StockfishEngine::new(engine_path) {
                Ok(e) => engine = Some(e),
                Err(err) => {
                    on_error(err);
                    continue;
                }
            }
        }
        let Some(eng) = engine.as_mut() else {
            continue;
        };
        let name = eng.engine_name().to_string();
        let result =
            eng.analyze_streaming(&fen, multipv, Some(MAX_LIVE_DEPTH), &flag, &mut |info| {
                if !flag.load(Ordering::Relaxed) {
                    on_update(snapshot_from(&fen, &pos, info, &name));
                }
            });
        if let Err(err) = result {
            // Drop the engine so the next position respawns it cleanly.
            engine = None;
            on_error(err);
        }
    }
}

fn parse_fen(fen: &str) -> Option<Chess> {
    let parsed: Fen = fen.parse().ok()?;
    parsed.into_position(CastlingMode::Standard).ok()
}

fn snapshot_from(fen: &str, pos: &Chess, info: &LiveInfo, engine_name: &str) -> LiveSnapshot {
    let black = pos.turn() == Color::Black;
    let lines = info
        .variations
        .iter()
        .map(|v| {
            let (cp_white, mate_white) = match v.score {
                Score::Centipawns(cp) => (Some(if black { -cp } else { cp }), None),
                Score::Mate(m) => (None, Some(if black { -m } else { m })),
            };
            LiveLine {
                rank: v.multipv,
                score_text: score_text(cp_white, mate_white),
                cp_white,
                mate_white,
                san_line: san_line(pos, &v.pv),
                first_uci: v.pv.first().cloned().unwrap_or_default(),
            }
        })
        .collect();
    LiveSnapshot {
        fen: fen.to_string(),
        depth: info.depth,
        lines,
        engine_name: engine_name.to_string(),
    }
}

/// "+0.35", "-1.20", "0.00", "#3", "#-2" (mate takes precedence).
pub fn score_text(cp: Option<i32>, mate: Option<i32>) -> String {
    if let Some(m) = mate {
        return format!("#{m}");
    }
    let cp = cp.unwrap_or(0);
    let abs = cp.unsigned_abs();
    let body = format!("{}.{:02}", abs / 100, abs % 100);
    match cp {
        0 => body,
        c if c > 0 => format!("+{body}"),
        _ => format!("-{body}"),
    }
}

/// Numbered SAN for up to 10 plies of `pv` from `pos`; stops at the first illegal move.
pub fn san_line(pos: &Chess, pv: &[String]) -> String {
    let mut pos = pos.clone();
    let mut out = String::new();
    let mut number = pos.fullmoves().get();
    for (i, token) in pv.iter().take(MAX_SAN_PLIES).enumerate() {
        let Some(mv) = token.parse::<Uci>().ok().and_then(|u| u.to_move(&pos).ok()) else {
            break;
        };
        let white = pos.turn() == Color::White;
        let san = SanPlus::from_move_and_play_unchecked(&mut pos, &mv);
        if !out.is_empty() {
            out.push(' ');
        }
        if white {
            out.push_str(&format!("{number}. {san}"));
        } else {
            if i == 0 {
                out.push_str(&format!("{number}... "));
            }
            out.push_str(&san.to_string());
            number += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};

    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    fn mock_path() -> Option<PathBuf> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("target")
            .join("debug")
            .join(if cfg!(windows) {
                "mock-stockfish.exe"
            } else {
                "mock-stockfish"
            });
        if p.is_file() {
            Some(p)
        } else {
            eprintln!("mock-stockfish not built; skipping");
            None
        }
    }

    fn pv(moves: &[&str]) -> Vec<String> {
        moves.iter().map(|m| m.to_string()).collect()
    }

    #[test]
    fn formats_scores() {
        assert_eq!(score_text(Some(35), None), "+0.35");
        assert_eq!(score_text(Some(-120), None), "-1.20");
        assert_eq!(score_text(Some(-5), None), "-0.05");
        assert_eq!(score_text(Some(0), None), "0.00");
        assert_eq!(score_text(Some(1234), None), "+12.34");
        assert_eq!(score_text(None, Some(3)), "#3");
        assert_eq!(score_text(None, Some(-2)), "#-2");
    }

    #[test]
    fn san_line_white_and_black_to_move() {
        let pos = parse_fen(START).expect("fen");
        assert_eq!(
            san_line(&pos, &pv(&["e2e4", "e7e5", "g1f3"])),
            "1. e4 e5 2. Nf3"
        );
        let after_e4 =
            parse_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1").expect("fen");
        assert_eq!(
            san_line(&after_e4, &pv(&["e7e5", "g1f3", "b8c6"])),
            "1... e5 2. Nf3 Nc6"
        );
    }

    #[test]
    fn san_line_truncates_at_illegal_and_caps_plies() {
        let pos = parse_fen(START).expect("fen");
        assert_eq!(san_line(&pos, &pv(&["e2e4", "e2e4", "g1f3"])), "1. e4");
        assert_eq!(san_line(&pos, &pv(&["zzzz"])), "");
        assert_eq!(san_line(&pos, &[]), "");
        let long = pv(&[
            "e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5a4", "g8f6", "e1g1", "f8e7", "f1e1",
            "b7b5",
        ]);
        let s = san_line(&pos, &long);
        assert_eq!(s, "1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 5. O-O Be7");
    }

    #[test]
    fn snapshot_is_white_pov() {
        let pos =
            parse_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1").expect("fen");
        let info = LiveInfo {
            depth: 7,
            variations: vec![
                engine_controller::Variation {
                    multipv: 1,
                    depth: 7,
                    score: Score::Centipawns(30),
                    pv: pv(&["e7e5"]),
                },
                engine_controller::Variation {
                    multipv: 2,
                    depth: 7,
                    score: Score::Mate(2),
                    pv: pv(&["c7c5"]),
                },
            ],
        };
        let snap = snapshot_from("f", &pos, &info, "E");
        assert_eq!(snap.lines[0].score_text, "-0.30");
        assert_eq!(snap.lines[0].first_uci, "e7e5");
        assert_eq!(snap.lines[1].score_text, "#-2");
        assert_eq!(snap.lines[1].mate_white, Some(-2));
    }

    #[test]
    fn worker_streams_supersedes_and_drops_quickly() {
        let Some(p) = mock_path() else { return };
        let (utx, urx) = mpsc::channel::<LiveSnapshot>();
        let (etx, erx) = mpsc::channel::<String>();
        let utx = Mutex::new(utx);
        let etx = Mutex::new(etx);
        let worker = AnalysisWorker::spawn(
            p.to_string_lossy().to_string(),
            2,
            move |s| {
                if let Ok(t) = utx.lock() {
                    let _ = t.send(s);
                }
            },
            move |e| {
                if let Ok(t) = etx.lock() {
                    let _ = t.send(e);
                }
            },
        );
        worker.set_position(START);
        let first = urx.recv_timeout(Duration::from_secs(5)).expect("snapshot");
        assert_eq!(first.fen, START);
        assert_eq!(first.lines.len(), 2);
        assert_eq!(first.engine_name, "MockStockfish");
        assert!(!first.lines[0].san_line.is_empty());

        let second_fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        worker.set_position(START);
        worker.set_position(second_fen);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got_second = false;
        while Instant::now() < deadline {
            match urx.recv_timeout(Duration::from_millis(200)) {
                Ok(s) if s.fen == second_fen => {
                    assert!(s.lines[0].san_line.starts_with("1... "));
                    got_second = true;
                    break;
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(got_second, "second position never analyzed");
        worker.pause();
        let t = Instant::now();
        drop(worker);
        let took = t.elapsed();
        eprintln!("worker drop took {took:?}");
        assert!(took < Duration::from_secs(2), "drop took {took:?}");
        assert!(erx.try_recv().is_err());
    }

    #[test]
    fn detach_does_not_wait_for_a_busy_worker() {
        let Some(p) = mock_path() else { return };
        let (tx, rx) = mpsc::channel::<()>();
        let tx = Mutex::new(tx);
        // Every update keeps the worker thread busy for two seconds, so waiting for
        // it (as a plain drop does) would take at least that long.
        let worker = AnalysisWorker::spawn(
            p.to_string_lossy().to_string(),
            1,
            move |_| {
                if let Ok(t) = tx.lock() {
                    let _ = t.send(());
                }
                std::thread::sleep(Duration::from_secs(2));
            },
            |_| {},
        );
        worker.set_position(START);
        rx.recv_timeout(Duration::from_secs(5))
            .expect("worker busy");
        let t = Instant::now();
        worker.detach();
        let took = t.elapsed();
        assert!(took < Duration::from_millis(500), "detach took {took:?}");
    }

    #[test]
    fn spawn_failure_reports_errors_and_stays_alive() {
        let (etx, erx) = mpsc::channel::<String>();
        let etx = Mutex::new(etx);
        let worker = AnalysisWorker::spawn(
            "definitely-not-a-real-binary-xyz".to_string(),
            1,
            |_| {},
            move |e| {
                if let Ok(t) = etx.lock() {
                    let _ = t.send(e);
                }
            },
        );
        worker.set_position(START);
        assert!(erx.recv_timeout(Duration::from_secs(3)).is_ok());
        worker.set_position(START);
        assert!(erx.recv_timeout(Duration::from_secs(3)).is_ok());
        worker.set_position("not a fen");
        let e = erx.recv_timeout(Duration::from_secs(3)).expect("fen error");
        assert!(e.contains("invalid FEN"));
        drop(worker);
    }
}
