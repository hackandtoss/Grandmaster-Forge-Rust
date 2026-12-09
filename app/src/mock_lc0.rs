//! Tiny UCI stand-in for lc0 used by tests: advertises backends, honours `--backend=`,
//! and only answers `go nodes 1` (Maia's intended setting).
use std::io::{self, BufRead, Write};

fn main() {
    let backend = std::env::args()
        .find_map(|a| a.strip_prefix("--backend=").map(str::to_string))
        .unwrap_or_default();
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
            let _ = writeln!(out, "bestmove {mv}");
        } else if t == "quit" {
            break;
        }
        let _ = out.flush();
    }
}
