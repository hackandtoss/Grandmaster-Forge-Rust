use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, Position};
use std::io::{self, BufRead, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

fn apply_position_command(cmd: &str) -> Chess {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let mut pos = Chess::default();
    let mut idx = 1usize;

    if tokens.get(idx) == Some(&"startpos") {
        idx += 1;
    } else if tokens.get(idx) == Some(&"fen") {
        idx += 1;
        let fen_start = idx;
        while idx < tokens.len() && tokens.get(idx) != Some(&"moves") {
            idx += 1;
        }
        let fen_str = tokens
            .get(fen_start..idx)
            .map(|slice| slice.join(" "))
            .unwrap_or_default();
        if let Ok(parsed) = fen_str.parse::<Fen>() {
            if let Ok(p) = parsed.into_position(CastlingMode::Standard) {
                pos = p;
            }
        }
    }

    if tokens.get(idx) == Some(&"moves") {
        idx += 1;
        for uci_str in tokens.get(idx..).unwrap_or(&[]) {
            if let Ok(uci) = uci_str.parse::<Uci>() {
                if let Ok(m) = uci.to_move(&pos) {
                    if let Ok(next) = pos.clone().play(&m) {
                        pos = next;
                    }
                }
            }
        }
    }

    pos
}

fn legal_sorted(pos: &Chess) -> Vec<String> {
    let mut legal: Vec<String> = pos
        .legal_moves()
        .into_iter()
        .map(|m| Uci::from_move(&m, CastlingMode::Standard).to_string())
        .collect();
    legal.sort();
    legal
}

/// A legal 1-2 ply PV starting with `first`.
fn build_pv(pos: &Chess, first: &str) -> Vec<String> {
    let mut pv = vec![first.to_string()];
    if let Ok(uci) = first.parse::<Uci>() {
        if let Ok(m) = uci.to_move(pos) {
            if let Ok(after) = pos.clone().play(&m) {
                if let Some(reply) = legal_sorted(&after).first() {
                    pv.push(reply.clone());
                }
            }
        }
    }
    pv
}

fn print_infos(pos: &Chess, legal: &[String], multipv: usize, depth: u32, bonus: i32) {
    for (i, uci_str) in legal.iter().take(multipv.min(legal.len())).enumerate() {
        let score = -15 * (i as i32) + bonus;
        println!(
            "info depth {depth} multipv {} score cp {score} pv {}",
            i + 1,
            build_pv(pos, uci_str).join(" ")
        );
    }
}

fn main() {
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            match line {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let mut multipv: usize = 1;
    let mut current_pos = Chess::default();
    let mut pending: Option<String> = None;

    loop {
        let line = match pending.take() {
            Some(l) => l,
            None => match rx.recv() {
                Ok(l) => l,
                Err(_) => break,
            },
        };
        let trimmed = line.trim();

        if trimmed == "uci" {
            println!("id name MockStockfish");
            println!("id author Antigravity");
            println!("uciok");
        } else if trimmed == "isready" {
            println!("readyok");
        } else if trimmed == "ucinewgame" {
            current_pos = Chess::default();
        } else if trimmed.starts_with("setoption name MultiPV value") {
            if let Some(val_str) = trimmed.split_whitespace().last() {
                if let Ok(val) = val_str.parse::<usize>() {
                    multipv = val.max(1);
                }
            }
        } else if trimmed.starts_with("position") {
            current_pos = apply_position_command(trimmed);
        } else if trimmed.starts_with("go") {
            let legal = legal_sorted(&current_pos);
            if legal.is_empty() {
                if current_pos.is_checkmate() {
                    println!("info depth 10 multipv 1 score mate 0");
                } else {
                    println!("info depth 10 multipv 1 score cp 0");
                }
                println!("bestmove (none)");
            } else if trimmed.split_whitespace().any(|t| t == "infinite") {
                let mut depth = 1u32;
                let mut quit = false;
                loop {
                    print_infos(&current_pos, &legal, multipv, depth, depth as i32);
                    let _ = io::stdout().flush();
                    depth = (depth + 1).min(99);
                    match rx.recv_timeout(Duration::from_millis(30)) {
                        Ok(cmd) => match cmd.trim() {
                            "stop" => break,
                            "isready" => println!("readyok"),
                            "quit" => {
                                quit = true;
                                break;
                            }
                            _ => {}
                        },
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            quit = true;
                            break;
                        }
                    }
                }
                if quit {
                    break;
                }
                println!("bestmove {}", legal[0]);
            } else {
                print_infos(&current_pos, &legal, multipv, 10, 0);
                println!("bestmove {}", legal[0]);
            }
        } else if trimmed == "quit" {
            break;
        }
        let _ = io::stdout().flush();
    }
}
