//! Share from Game Review: copy the PGN or the current FEN, or save the game as a GIF.

use crate::*;
use shakmaty::fen::Fen;
use shakmaty::uci::Uci;
use shakmaty::{CastlingMode, Chess, EnPassantMode, Position};
use std::path::{Path, PathBuf};

const SQUARE: u32 = 60;
const LIGHT: [u8; 3] = [0xee, 0xee, 0xd2];
const DARK: [u8; 3] = [0x76, 0x96, 0x56];
const LAST_LIGHT: [u8; 3] = [0xf6, 0xf6, 0x69];
const LAST_DARK: [u8; 3] = [0xba, 0xca, 0x2b];
/// GIF delays are in hundredths of a second.
const MOVE_DELAY: u16 = 80;
const LAST_DELAY: u16 = 400;

/// The classic piece set, built into the binary for drawing GIF frames.
fn piece_svg(piece: char) -> Option<&'static [u8]> {
    Some(match piece {
        'K' => include_bytes!("../ui/pieces/wK.svg"),
        'Q' => include_bytes!("../ui/pieces/wQ.svg"),
        'R' => include_bytes!("../ui/pieces/wR.svg"),
        'B' => include_bytes!("../ui/pieces/wB.svg"),
        'N' => include_bytes!("../ui/pieces/wN.svg"),
        'P' => include_bytes!("../ui/pieces/wP.svg"),
        'k' => include_bytes!("../ui/pieces/bK.svg"),
        'q' => include_bytes!("../ui/pieces/bQ.svg"),
        'r' => include_bytes!("../ui/pieces/bR.svg"),
        'b' => include_bytes!("../ui/pieces/bB.svg"),
        'n' => include_bytes!("../ui/pieces/bN.svg"),
        'p' => include_bytes!("../ui/pieces/bP.svg"),
        _ => return None,
    })
}

pub(crate) fn copy_text(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text.to_string()))
        .map_err(|e| e.to_string())
}

/// One GIF frame: the position and the move that led to it (board indices, a8 = 0).
pub(crate) struct Frame {
    pub(crate) fen: String,
    pub(crate) last_move: Option<(usize, usize)>,
}

/// Every position of the game, from the stored positions (FEN before each move + the move).
pub(crate) fn game_frames(positions: &[db_manager::PositionRecord]) -> Vec<Frame> {
    let mut frames = Vec::new();
    let Some(first) = positions.first() else {
        return frames;
    };
    frames.push(Frame {
        fen: first.fen.clone(),
        last_move: None,
    });
    for p in positions {
        let Some(pos) = p
            .fen
            .parse::<Fen>()
            .ok()
            .and_then(|f| f.into_position::<Chess>(CastlingMode::Standard).ok())
        else {
            break;
        };
        let Some(m) = p
            .played_move
            .parse::<Uci>()
            .ok()
            .and_then(|u| u.to_move(&pos).ok())
        else {
            break;
        };
        let after = pos.play(&m).map_err(|_| ()).ok();
        let Some(after) = after else {
            break;
        };
        frames.push(Frame {
            fen: Fen::from_position(after, EnPassantMode::Legal).to_string(),
            last_move: crate::board_ui::uci_to_indices(&p.played_move)
                .map(|(f, t)| (f as usize, t as usize)),
        });
    }
    frames
}

/// Draw one position as RGBA pixels (8 * SQUARE on a side).
fn render_frame(
    frame: &Frame,
    flipped: bool,
    pieces: &std::collections::HashMap<char, resvg::usvg::Tree>,
) -> Option<Vec<u8>> {
    use resvg::tiny_skia::{Color, Paint, Pixmap, Rect, Transform};
    let side = SQUARE * 8;
    let mut pixmap = Pixmap::new(side, side)?;
    let board = crate::util::fen_to_pieces(&frame.fen);
    for index in 0..64usize {
        let view = if flipped { 63 - index } else { index };
        let (col, row) = ((view % 8) as u32, (view / 8) as u32);
        let light = ((index / 8) + (index % 8)) % 2 == 0;
        let last = frame
            .last_move
            .is_some_and(|(f, t)| f == index || t == index);
        let rgb = match (light, last) {
            (true, false) => LIGHT,
            (false, false) => DARK,
            (true, true) => LAST_LIGHT,
            (false, true) => LAST_DARK,
        };
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(rgb[0], rgb[1], rgb[2], 255));
        let rect = Rect::from_xywh(
            (col * SQUARE) as f32,
            (row * SQUARE) as f32,
            SQUARE as f32,
            SQUARE as f32,
        )?;
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        let piece = board.get(index).and_then(|s| s.chars().next());
        if let Some(tree) = piece.and_then(|c| pieces.get(&c)) {
            let size = tree.size();
            let scale = SQUARE as f32 / size.width().max(size.height());
            let transform = Transform::from_scale(scale, scale)
                .post_translate((col * SQUARE) as f32, (row * SQUARE) as f32);
            resvg::render(tree, transform, &mut pixmap.as_mut());
        }
    }
    Some(pixmap.take())
}

/// Write the game as an animated GIF.
pub(crate) fn write_gif(frames: &[Frame], flipped: bool, path: &Path) -> Result<(), String> {
    if frames.is_empty() {
        return Err("no moves to draw".to_string());
    }
    let options = resvg::usvg::Options::default();
    let pieces: std::collections::HashMap<char, resvg::usvg::Tree> = "KQRBNPkqrbnp"
        .chars()
        .filter_map(|c| {
            let svg = piece_svg(c)?;
            resvg::usvg::Tree::from_data(svg, &options)
                .ok()
                .map(|t| (c, t))
        })
        .collect();
    let side = (SQUARE * 8) as u16;
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = gif::Encoder::new(std::io::BufWriter::new(file), side, side, &[])
        .map_err(|e| e.to_string())?;
    encoder
        .set_repeat(gif::Repeat::Infinite)
        .map_err(|e| e.to_string())?;
    for (i, frame) in frames.iter().enumerate() {
        let mut rgba = render_frame(frame, flipped, &pieces).ok_or("could not draw a frame")?;
        let mut out = gif::Frame::from_rgba_speed(side, side, &mut rgba, 20);
        out.delay = if i + 1 == frames.len() {
            LAST_DELAY
        } else {
            MOVE_DELAY
        };
        encoder.write_frame(&out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `Downloads\White-vs-Black.gif` (falls back to the user's home folder).
pub(crate) fn gif_path(white: &str, black: &str) -> PathBuf {
    let clean = |s: &str| -> String {
        let t: String = s
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if t.is_empty() {
            "Player".to_string()
        } else {
            t
        }
    };
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let downloads = home.join("Downloads");
    let dir = if downloads.is_dir() { downloads } else { home };
    let stem = format!("{}-vs-{}", clean(white), clean(black));
    let mut path = dir.join(format!("{stem}.gif"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{n}.gif"));
        n += 1;
    }
    path
}

pub fn wire(app: &AppWindow, ctx: &AppCtx) {
    let bridge = app.global::<ShareBridge>();

    {
        let state = ctx.state.clone();
        let app_weak = app.as_weak();
        bridge.on_copy_pgn(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let id = app.get_selected_game_id().to_string();
            let pgn = lock_state(&state)
                .db
                .get_game_by_id(&id)
                .ok()
                .flatten()
                .map(|g| g.pgn)
                .filter(|p| !p.trim().is_empty());
            let msg = match pgn.map(|p| copy_text(&p)) {
                Some(Ok(())) => "PGN copied to the clipboard.".to_string(),
                Some(Err(e)) => format!("Could not copy the PGN: {e}"),
                None => "This game has no PGN to copy.".to_string(),
            };
            app.global::<ShareBridge>().set_status(msg.into());
        });
    }

    {
        let app_weak = app.as_weak();
        bridge.on_copy_fen(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let idx = app.get_selected_move_index();
            let fen = if idx >= 0 {
                use slint::Model;
                app.get_selected_game_fens()
                    .row_data(idx as usize)
                    .map(|f| f.to_string())
            } else {
                Some(Chess::default())
                    .map(|c| Fen::from_position(c, EnPassantMode::Legal).to_string())
            };
            let msg = match fen.map(|f| copy_text(&f)) {
                Some(Ok(())) => "FEN of this position copied to the clipboard.".to_string(),
                Some(Err(e)) => format!("Could not copy the FEN: {e}"),
                None => "No position to copy.".to_string(),
            };
            app.global::<ShareBridge>().set_status(msg.into());
        });
    }

    {
        let db_path = ctx.db_path.clone();
        let app_weak = app.as_weak();
        bridge.on_save_gif(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let share = app.global::<ShareBridge>();
            if share.get_busy() {
                return;
            }
            let id = app.get_selected_game_id().to_string();
            let flipped = app.get_review_board_flipped();
            share.set_busy(true);
            share.set_status("Making the GIF…".into());
            let db_path = db_path.clone();
            let app_weak = app_weak.clone();
            std::thread::spawn(move || {
                let result = std::panic::catch_unwind(|| -> Result<PathBuf, String> {
                    let db = db_manager::SqliteStore::new(&db_path)?;
                    let game = db.get_game_by_id(&id)?.ok_or("game not found")?;
                    let positions = db.get_positions_for_game(&id)?;
                    let frames = game_frames(&positions);
                    let path = gif_path(&game.white, &game.black);
                    write_gif(&frames, flipped, &path)?;
                    Ok(path)
                })
                .unwrap_or_else(|_| Err("the GIF writer stopped unexpectedly".to_string()));
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(app) = app_weak.upgrade() else {
                        return;
                    };
                    let share = app.global::<ShareBridge>();
                    share.set_busy(false);
                    share.set_status(
                        match result {
                            Ok(p) => format!("GIF saved to {}", p.display()),
                            Err(e) => format!("Could not make the GIF: {e}"),
                        }
                        .into(),
                    );
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(ply: u32, fen: &str, mv: &str) -> db_manager::PositionRecord {
        db_manager::PositionRecord {
            id: format!("p{ply}"),
            game_id: "g".into(),
            ply,
            fen: fen.into(),
            played_move: mv.into(),
            centipawn_loss: None,
            mistake_class: None,
            best_move: None,
            tactical_theme: None,
            tactical_note: None,
            eval_cp: None,
            analysis_run_id: None,
        }
    }

    #[test]
    fn frames_follow_the_game_and_the_gif_is_written() {
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        let frames = game_frames(&[pos(1, start, "e2e4"), pos(2, after_e4, "e7e5")]);
        assert_eq!(frames.len(), 3);
        assert!(frames[0].last_move.is_none());
        assert_eq!(frames[1].fen, after_e4);
        // e2 = index 52, e4 = index 36 (a8 = 0).
        assert_eq!(frames[1].last_move, Some((52, 36)));

        let dir = std::env::temp_dir().join(format!("forge-gif-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("game.gif");
        write_gif(&frames, false, &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn gif_path_uses_safe_names() {
        let p = gif_path("Fhork", "Electric Mind/Games");
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("Fhork-vs-Electric_Mind_Games"));
        assert!(name.ends_with(".gif"));
    }
}

#[cfg(test)]
mod real_game {
    /// Manual check against a database copy: FORGE_TEST_DB=<copy> FORGE_TEST_GAME=<id>.
    #[test]
    #[ignore]
    fn gif_for_a_stored_game() {
        let db = db_manager::SqliteStore::new(&std::env::var("FORGE_TEST_DB").unwrap()).unwrap();
        let id = std::env::var("FORGE_TEST_GAME").unwrap();
        let positions = db.get_positions_for_game(&id).unwrap();
        let frames = super::game_frames(&positions);
        eprintln!("positions {} frames {}", positions.len(), frames.len());
        let path = std::env::temp_dir().join("forge-real-game.gif");
        let t = std::time::Instant::now();
        super::write_gif(&frames, true, &path).unwrap();
        eprintln!("wrote {} in {:?}", path.display(), t.elapsed());
    }
}
