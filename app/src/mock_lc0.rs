//! Tiny UCI stand-in for lc0 used by tests: advertises backends, honours `--backend=`,
//! and answers Maia's one-node search with optional verbose policy statistics.
use std::io::{self, BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let backend = args
        .iter()
        .find_map(|a| a.strip_prefix("--backend=").map(str::to_string))
        .unwrap_or_default();
    let emit_verbose_stats = !args
        .iter()
        .any(|arg| arg.starts_with("--weights=no-verbose"));
    let mut verbose_move_stats = false;
    let stdin = io::stdin();
    let mut out = io::stdout();
    let mut ply_count = 0usize;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let t = line.trim();
        if t == "uci" {
            let _ = writeln!(out, "id name MockLc0");
            let _ = writeln!(
                out,
                "option name Backend type combo default blas var blas var cuda var onnx-dml"
            );
            let _ = writeln!(out, "uciok");
        } else if t == "isready" {
            let _ = writeln!(out, "readyok");
        } else if t.starts_with("setoption name VerboseMoveStats value ") {
            verbose_move_stats = t.ends_with("true");
        } else if t.starts_with("position") {
            ply_count = t
                .split_whitespace()
                .skip_while(|w| *w != "moves")
                .count()
                .saturating_sub(1);
        } else if t.starts_with("go") {
            let mv = if t != "go nodes 1" {
                "a1a1"
            } else if backend == "cuda" {
                "d2d4"
            } else if ply_count == 0 {
                "e2e4"
            } else {
                "e7e5"
            };
            if t == "go nodes 1" && emit_verbose_stats && verbose_move_stats {
                let (first, second) = if backend == "cuda" {
                    ("d2d4", "e2e4")
                } else if ply_count == 0 {
                    ("e2e4", "d2d4")
                } else {
                    ("e7e5", "c7c5")
                };
                let _ = writeln!(out, "info string {first} (322 ) N: 0 (+ 0) (P: 62.50%)");
                let _ = writeln!(out, "info string {second} (181) N: 0 (+ 0) (P: 37.50%)");
            }
            let _ = writeln!(out, "bestmove {mv}");
        } else if t == "quit" {
            break;
        }
        let _ = out.flush();
    }
}
