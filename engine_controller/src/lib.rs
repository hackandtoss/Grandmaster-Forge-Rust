pub mod budget;
pub mod hw;
pub mod maia;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// How long the UCI handshake may take before a binary is considered hung.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// Bounded wait for `uciok` while probing a candidate binary.
const PROBE_TIMEOUT: Duration = Duration::from_secs(12);
/// Poll interval for the stop flag while a streaming search is running.
const STOP_POLL: Duration = Duration::from_millis(25);
/// Max wait for `bestmove` after `stop` has been sent.
const STOP_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
/// A live engine that prints nothing for this long during a search is treated as hung:
/// it is killed so callers (CLI, MCP loop, analysis threads) never block forever.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveClass {
    Book,
    Brilliant,
    Best,
    Great,
    Excellent,
    Good,
    Miss,
    Mistake,
    Blunder,
}

pub type MistakeClass = MoveClass;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Score {
    Centipawns(i32),
    Mate(i32),
}

impl Score {
    /// Convert a side-to-move UCI score into a bounded centipawn value.
    /// `Mate(0)` means the side to move is already checkmated (-10_000).
    /// Positive mate distances are clamped so large mate counts never flip sign.
    pub fn to_cp_side_to_move(self) -> i32 {
        match self {
            Score::Centipawns(cp) => cp,
            Score::Mate(0) => -10_000,
            Score::Mate(m) if m > 0 => 10_000 - (m.min(99) * 50),
            Score::Mate(m) => -10_000 - (m.max(-99) * 50),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variation {
    pub multipv: u32,
    pub depth: u32,
    pub score: Score,
    pub pv: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisResult {
    pub bestmove: String,
    pub variations: Vec<Variation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalysisConfig {
    pub depth: u32,
    pub multipv: u32,
}

/// Extra limits for one search on top of [`AnalysisConfig`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchLimits {
    /// Stop after this many milliseconds even if the depth was not reached.
    pub movetime_ms: Option<u64>,
    /// Search only these root moves (UCI), e.g. to score the move that was played.
    pub searchmoves: Vec<String>,
}

/// The `go` command for a search: `go depth D [movetime T] [searchmoves m1 m2 ...]`.
pub fn go_command(depth: u32, limits: &SearchLimits) -> Result<String, String> {
    let mut cmd = format!("go depth {}", depth.max(1));
    if let Some(ms) = limits.movetime_ms.filter(|ms| *ms > 0) {
        cmd.push_str(&format!(" movetime {ms}"));
    }
    if !limits.searchmoves.is_empty() {
        if limits
            .searchmoves
            .iter()
            .any(|m| m.is_empty() || !m.chars().all(|c| c.is_ascii_alphanumeric()))
        {
            return Err("invalid searchmoves".to_string());
        }
        cmd.push_str(" searchmoves ");
        cmd.push_str(&limits.searchmoves.join(" "));
    }
    Ok(cmd)
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            depth: 20,
            multipv: 3,
        }
    }
}

#[derive(Debug, Clone)]
struct VariationBuilder {
    multipv: u32,
    depth: u32,
    score: Score,
    pv: Vec<String>,
}

/// One completed search depth: all MultiPV lines of that depth, sorted by `multipv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveInfo {
    pub depth: u32,
    pub variations: Vec<Variation>,
}

/// Static description of a discovered/probed engine binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineInfo {
    pub path: String,
    pub name: String,
    pub is_mock: bool,
}

pub struct StockfishEngine {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    name: String,
    /// Exact non-empty `id name` identity reported during the UCI handshake, when available.
    engine_id: Option<String>,
    /// Thread-budget lease; released when the engine is dropped.
    _lease: Option<budget::ThreadLease>,
}

/// Read engine stdout on a dedicated thread so callers can wait with timeouts.
fn spawn_reader(stdout: ChildStdout) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf).trim().to_string();
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });
    rx
}

fn file_stem_of(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

#[cfg(windows)]
pub(crate) fn configure_hidden_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub(crate) fn configure_hidden_window(_cmd: &mut Command) {}

/// Builds a UCI `position` command for a game that starts at `start_fen` (or the standard
/// start) followed by `moves_uci`. Rejects input containing line breaks.
pub fn position_command(start_fen: Option<&str>, moves_uci: &[String]) -> Result<String, String> {
    if moves_uci.iter().any(|m| m.contains(['\n', '\r'])) {
        return Err("invalid UCI move containing newline".to_string());
    }
    let base = match start_fen {
        Some(fen) => {
            if fen.contains(['\n', '\r']) {
                return Err("invalid FEN containing newline".to_string());
            }
            format!("position fen {fen}")
        }
        None => "position startpos".to_string(),
    };
    Ok(if moves_uci.is_empty() {
        base
    } else {
        format!("{base} moves {}", moves_uci.join(" "))
    })
}

impl StockfishEngine {
    /// Start an engine using the role set by [`budget::with_role`] (default: `Quick`).
    pub fn new(binary_path: &str) -> Result<Self, String> {
        Self::new_with_role(
            binary_path,
            budget::role_override().unwrap_or(budget::EngineRole::Quick),
        )
    }

    /// The single Stockfish creation point: leases threads from the global budget and
    /// applies `Threads` and `Hash` for the user's performance profile.
    pub fn new_with_role(binary_path: &str, role: budget::EngineRole) -> Result<Self, String> {
        let mut cmd = Command::new(binary_path);
        configure_hidden_window(&mut cmd);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to start Stockfish: {e}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Stockfish stdin was unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Stockfish stdout was unavailable".to_string())?;

        let mut engine = Self {
            child,
            stdin,
            lines: spawn_reader(stdout),
            name: file_stem_of(binary_path),
            engine_id: None,
            _lease: None,
        };

        engine.send_command("uci")?;
        engine.wait_for_line_exact("uciok")?;
        if !is_mock_name(&engine.name) {
            let (lease, hash_mb) = budget::lease_for(role);
            let threads = lease.threads();
            let _ = engine.send_command(&format!("setoption name Threads value {threads}"));
            let _ = engine.send_command(&format!("setoption name Hash value {hash_mb}"));
            engine._lease = Some(lease);
        }
        engine.send_command("isready")?;
        engine.wait_for_line_exact("readyok")?;

        Ok(engine)
    }

    pub fn analyze_fen(
        &mut self,
        fen: &str,
        cfg: AnalysisConfig,
    ) -> Result<AnalysisResult, String> {
        if fen.contains(['\n', '\r']) {
            return Err("invalid FEN containing newline".to_string());
        }
        self.analyze_position_cmd(&format!("position fen {fen}"), cfg)
    }

    /// [`Self::analyze_fen`] with a time cap and/or restricted root moves.
    pub fn analyze_fen_limited(
        &mut self,
        fen: &str,
        cfg: AnalysisConfig,
        limits: &SearchLimits,
    ) -> Result<AnalysisResult, String> {
        if fen.chars().any(|c| c.is_control()) {
            return Err("invalid FEN containing newline".to_string());
        }
        self.analyze_position_limited(&format!("position fen {fen}"), cfg, limits)
    }

    /// Analyze a position reached from the standard starting position by `moves_uci`.
    /// Passing full move history preserves repetition detection during live bot games.
    pub fn analyze_moves(
        &mut self,
        moves_uci: &[String],
        cfg: AnalysisConfig,
    ) -> Result<AnalysisResult, String> {
        self.analyze_moves_from(None, moves_uci, cfg)
    }

    /// Like [`Self::analyze_moves`], but the game may start from `start_fen` instead of the
    /// standard starting position (e.g. a bot game played out from a repertoire line).
    pub fn analyze_moves_from(
        &mut self,
        start_fen: Option<&str>,
        moves_uci: &[String],
        cfg: AnalysisConfig,
    ) -> Result<AnalysisResult, String> {
        let pos_cmd = position_command(start_fen, moves_uci)?;
        self.analyze_position_cmd(&pos_cmd, cfg)
    }

    fn analyze_position_cmd(
        &mut self,
        position_cmd: &str,
        cfg: AnalysisConfig,
    ) -> Result<AnalysisResult, String> {
        self.analyze_position_limited(position_cmd, cfg, &SearchLimits::default())
    }

    fn analyze_position_limited(
        &mut self,
        position_cmd: &str,
        cfg: AnalysisConfig,
        limits: &SearchLimits,
    ) -> Result<AnalysisResult, String> {
        let multipv = cfg.multipv.max(1);
        let go = go_command(cfg.depth, limits)?;
        self.drain_pending();
        self.send_command(&format!("setoption name MultiPV value {multipv}"))?;
        self.send_command("isready")?;
        self.wait_for_line_exact("readyok")?;

        self.send_command(position_cmd)?;
        self.send_command(&go)?;

        let mut bestmove = String::new();
        // Group variations by search depth so MultiPV lines are always taken from
        // one consistent depth (never mixing depth D multipv 1 with depth D-1 multipv 2).
        let mut by_depth: BTreeMap<u32, BTreeMap<u32, VariationBuilder>> = BTreeMap::new();

        loop {
            let buf = self
                .recv_line()
                .map_err(|e| format!("no bestmove from engine: {e}"))?;

            let line = buf.as_str();
            if line.starts_with("info ") {
                if let Some(v) = parse_info_line(line) {
                    let depth_map = by_depth.entry(v.depth).or_default();
                    let should_replace = match depth_map.get(&v.multipv) {
                        None => true,
                        Some(existing) => {
                            !v.pv.is_empty() || existing.pv.is_empty() || v.score == Score::Mate(0)
                        }
                    };
                    if should_replace {
                        depth_map.insert(v.multipv, v);
                    }
                }
                continue;
            }

            if line == "bestmove" || line.starts_with("bestmove ") {
                if let Some(token) = line.split_whitespace().nth(1) {
                    if token != "(none)" && token != "0000" {
                        bestmove = token.to_string();
                    }
                }
                break;
            }
        }

        // Prefer the deepest depth that reported all requested PVs (or at least multipv 1),
        // falling back to the deepest depth with multipv 1, then deepest overall.
        let chosen_map = by_depth
            .iter()
            .rev()
            .find(|(_, m)| m.contains_key(&1) && m.len() >= multipv as usize)
            .or_else(|| by_depth.iter().rev().find(|(_, m)| m.contains_key(&1)))
            .or_else(|| by_depth.iter().next_back())
            .map(|(_, m)| m.clone())
            .unwrap_or_default();

        let mut variations = chosen_map
            .into_values()
            .map(|v| Variation {
                multipv: v.multipv,
                depth: v.depth,
                score: v.score,
                pv: v.pv,
            })
            .collect::<Vec<_>>();
        variations.sort_by_key(|v| v.multipv);

        if bestmove.is_empty() && variations.is_empty() {
            return Err("engine did not report a valid bestmove".to_string());
        }

        Ok(AnalysisResult {
            bestmove,
            variations,
        })
    }

    /// Engine name from the `id name` handshake line (file stem if none was seen).
    pub fn engine_name(&self) -> &str {
        &self.name
    }

    /// Engine identity from the UCI `id name` handshake line, if the engine supplied one.
    pub fn engine_id(&self) -> Option<&str> {
        self.engine_id.as_deref()
    }

    /// Streaming search. Runs `go infinite` (or `go depth max_depth`), calls `on_update`
    /// once per completed depth (all MultiPV lines of that depth), and returns promptly
    /// once `stop` is set by sending `stop` and draining to `bestmove`, leaving the engine
    /// ready for the next position. Returns the last emitted `LiveInfo`.
    pub fn analyze_streaming(
        &mut self,
        fen: &str,
        multipv: u32,
        max_depth: Option<u32>,
        stop: &AtomicBool,
        on_update: &mut dyn FnMut(&LiveInfo),
    ) -> Result<Option<LiveInfo>, String> {
        if fen.contains(['\n', '\r']) {
            return Err("invalid FEN containing newline".to_string());
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let multipv = multipv.max(1);
        self.drain_pending();
        self.send_command(&format!("setoption name MultiPV value {multipv}"))?;
        self.send_command("isready")?;
        self.wait_for_line_exact("readyok")?;
        self.send_command(&format!("position fen {fen}"))?;
        match max_depth {
            Some(d) => self.send_command(&format!("go depth {}", d.max(1)))?,
            None => self.send_command("go infinite")?,
        }

        let mut by_depth: BTreeMap<u32, BTreeMap<u32, VariationBuilder>> = BTreeMap::new();
        let mut last: Option<LiveInfo> = None;
        let mut last_emitted_depth = 0u32;
        let mut stop_sent_at: Option<Instant> = None;

        loop {
            if stop_sent_at.is_none() && stop.load(Ordering::Relaxed) {
                self.send_command("stop")?;
                stop_sent_at = Some(Instant::now());
            }
            if let Some(t) = stop_sent_at {
                if t.elapsed() > STOP_DRAIN_TIMEOUT {
                    // Still searching: kill it so nobody can reuse a wedged engine.
                    let _ = self.child.kill();
                    return Err("engine did not answer stop with bestmove".to_string());
                }
            }
            let line = match self.lines.recv_timeout(STOP_POLL) {
                Ok(l) => l,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("engine exited during analysis".to_string())
                }
            };

            if line.starts_with("info ") {
                if stop_sent_at.is_some() {
                    continue;
                }
                let Some(v) = parse_info_line(&line) else {
                    continue;
                };
                let d = v.depth;
                let depth_map = by_depth.entry(d).or_default();
                let replace = match depth_map.get(&v.multipv) {
                    None => true,
                    Some(existing) => {
                        !v.pv.is_empty() || existing.pv.is_empty() || v.score == Score::Mate(0)
                    }
                };
                if replace {
                    depth_map.insert(v.multipv, v);
                }
                let complete =
                    d > last_emitted_depth && (1..=multipv).all(|k| depth_map.contains_key(&k));
                if complete {
                    let info = live_from(d, depth_map);
                    by_depth.retain(|k, _| *k > d);
                    last_emitted_depth = d;
                    on_update(&info);
                    last = Some(info);
                }
                continue;
            }

            if line == "bestmove" || line.starts_with("bestmove ") {
                if stop_sent_at.is_none() {
                    // Natural end (depth limit or fewer legal moves than MultiPV):
                    // emit the deepest depth not yet reported, with what exists.
                    let pending = by_depth
                        .iter()
                        .rev()
                        .find(|(d, m)| **d > last_emitted_depth && m.contains_key(&1))
                        .map(|(d, m)| live_from(*d, m));
                    if let Some(info) = pending {
                        on_update(&info);
                        last = Some(info);
                    }
                }
                return Ok(last);
            }
        }
    }

    /// Discard any stale lines left over from an earlier aborted exchange.
    fn drain_pending(&mut self) {
        while self.lines.try_recv().is_ok() {}
    }

    fn recv_line(&mut self) -> Result<String, String> {
        match self.lines.recv_timeout(SILENCE_TIMEOUT) {
            Ok(line) => Ok(line),
            Err(RecvTimeoutError::Timeout) => {
                let _ = self.child.kill();
                Err("engine stopped responding (killed)".to_string())
            }
            Err(RecvTimeoutError::Disconnected) => Err("engine output closed".to_string()),
        }
    }

    fn send_command(&mut self, command: &str) -> Result<(), String> {
        writeln!(self.stdin, "{command}")
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("failed sending command '{command}': {e}"))
    }

    fn wait_for_line_exact(&mut self, needle: &str) -> Result<(), String> {
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(l) => l,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("timed out waiting for engine '{needle}'"))
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("engine exited before '{needle}'"))
                }
            };
            if let Some(name) = line.strip_prefix("id name ") {
                let name = name.trim();
                if !name.is_empty() {
                    self.name = name.to_string();
                    self.engine_id = Some(name.to_string());
                }
            }
            if line == needle {
                return Ok(());
            }
        }
    }
}

fn live_from(depth: u32, map: &BTreeMap<u32, VariationBuilder>) -> LiveInfo {
    let mut variations = map
        .values()
        .map(|v| Variation {
            multipv: v.multipv,
            depth: v.depth,
            score: v.score,
            pv: v.pv.clone(),
        })
        .collect::<Vec<_>>();
    variations.sort_by_key(|v| v.multipv);
    LiveInfo { depth, variations }
}

impl Drop for StockfishEngine {
    fn drop(&mut self) {
        if self.send_command("quit").is_err() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            return;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    return;
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PlayConfig {
    pub elo: Option<u32>,
    pub movetime_ms: u32,
}

impl Default for PlayConfig {
    fn default() -> Self {
        Self {
            elo: None,
            movetime_ms: 400,
        }
    }
}

/// A persistent engine process for playing full games (one `position … moves` per turn).
pub struct PlaySession {
    engine: StockfishEngine,
    movetime_ms: u32,
}

impl PlaySession {
    pub fn new(binary_path: &str, cfg: PlayConfig) -> Result<Self, String> {
        let mut engine = StockfishEngine::new(binary_path)?;
        if let Some(elo) = cfg.elo {
            engine.send_command("setoption name UCI_LimitStrength value true")?;
            engine.send_command(&format!(
                "setoption name UCI_Elo value {}",
                elo.clamp(1320, 3190)
            ))?;
        }
        engine.send_command("ucinewgame")?;
        engine.send_command("isready")?;
        engine.wait_for_line_exact("readyok")?;
        Ok(Self {
            engine,
            movetime_ms: cfg.movetime_ms,
        })
    }

    pub fn best_move_from(&mut self, moves_uci: &[String]) -> Result<String, String> {
        if moves_uci.iter().any(|m| m.contains(['\n', '\r'])) {
            return Err("invalid move containing newline".to_string());
        }
        let pos_cmd = if moves_uci.is_empty() {
            "position startpos".to_string()
        } else {
            format!("position startpos moves {}", moves_uci.join(" "))
        };
        self.engine.send_command(&pos_cmd)?;
        self.engine
            .send_command(&format!("go movetime {}", self.movetime_ms))?;
        loop {
            let buf = self
                .engine
                .recv_line()
                .map_err(|e| format!("engine failed during play: {e}"))?;
            let line = buf.as_str();
            if line == "bestmove" || line.starts_with("bestmove ") {
                let token = line
                    .split_whitespace()
                    .nth(1)
                    .ok_or_else(|| "malformed bestmove".to_string())?;
                if token == "(none)" || token == "0000" {
                    return Err("no legal moves (terminal position)".to_string());
                }
                return Ok(token.to_string());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Discovery and probing
// ---------------------------------------------------------------------------

fn push_unique(out: &mut Vec<PathBuf>, p: PathBuf) {
    if !out.contains(&p) {
        out.push(p);
    }
}

/// True for file names that look like a Stockfish binary (release zips use names such as
/// `stockfish-windows-x86-64-avx2.exe`).
fn is_stockfish_binary_name(name: &str, windows: bool) -> bool {
    let lower = name.to_ascii_lowercase();
    if !lower.starts_with("stockfish") {
        return false;
    }
    if windows {
        lower.ends_with(".exe")
    } else {
        !lower.contains('.')
    }
}

/// Shallow walk of `root` (up to `max_depth` directory levels below it) collecting files
/// whose names look like Stockfish binaries. Output order is deterministic.
fn stockfish_files_in(root: &Path, max_depth: usize, windows: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_stockfish_files(root, max_depth, windows, &mut out);
    out
}

fn collect_stockfish_files(dir: &Path, depth_left: usize, windows: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in &entries {
        if path.is_file() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if is_stockfish_binary_name(&name, windows) {
                out.push(path.clone());
            }
        }
    }
    if depth_left > 0 {
        for path in &entries {
            if path.is_dir() {
                collect_stockfish_files(path, depth_left - 1, windows, out);
            }
        }
    }
}

/// Windows-specific candidate locations, parameterised on the three well-known roots so the
/// directory walking is testable with temp dirs.
fn windows_candidates(
    userprofile: Option<&Path>,
    localappdata: Option<&Path>,
    program_files: Option<&Path>,
    program_data: &Path,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(up) = userprofile {
        push_unique(
            &mut out,
            up.join("scoop").join("shims").join("stockfish.exe"),
        );
        for p in stockfish_files_in(
            &up.join("scoop")
                .join("apps")
                .join("stockfish")
                .join("current"),
            2,
            true,
        ) {
            push_unique(&mut out, p);
        }
    }
    if let Some(la) = localappdata {
        let winget = la.join("Microsoft").join("WinGet");
        push_unique(&mut out, winget.join("Links").join("stockfish.exe"));
        if let Ok(rd) = std::fs::read_dir(winget.join("Packages")) {
            let mut pkgs: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
            pkgs.sort();
            for pkg in pkgs {
                let is_sf = pkg
                    .file_name()
                    .map(|n| {
                        n.to_string_lossy()
                            .to_ascii_lowercase()
                            .contains("stockfish")
                    })
                    .unwrap_or(false);
                if is_sf && pkg.is_dir() {
                    for p in stockfish_files_in(&pkg, 3, true) {
                        push_unique(&mut out, p);
                    }
                }
            }
        }
    }
    push_unique(
        &mut out,
        program_data
            .join("chocolatey")
            .join("bin")
            .join("stockfish.exe"),
    );
    for p in stockfish_files_in(
        &program_data
            .join("chocolatey")
            .join("lib")
            .join("stockfish")
            .join("tools"),
        3,
        true,
    ) {
        push_unique(&mut out, p);
    }
    if let Some(pf) = program_files {
        for p in stockfish_files_in(&pf.join("Stockfish"), 2, true) {
            push_unique(&mut out, p);
        }
    }
    if let Some(la) = localappdata {
        for p in stockfish_files_in(&la.join("Programs").join("Stockfish"), 2, true) {
            push_unique(&mut out, p);
        }
    }
    if let Some(up) = userprofile {
        for p in stockfish_files_in(&up.join("stockfish"), 2, true) {
            push_unique(&mut out, p);
        }
    }
    out
}

/// Candidate Stockfish locations in priority order (existence is not checked).
pub fn stockfish_candidate_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("STOCKFISH_PATH") {
        if !p.is_empty() {
            push_unique(&mut out, PathBuf::from(p));
        }
    }
    let exe = if cfg!(windows) {
        "stockfish.exe"
    } else {
        "stockfish"
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if !dir.as_os_str().is_empty() {
                push_unique(&mut out, dir.join(exe));
            }
        }
    }
    if cfg!(windows) {
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let program_data = var("ProgramData").unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let userprofile = var("USERPROFILE");
        let localappdata = var("LOCALAPPDATA");
        let program_files = var("ProgramFiles");
        for p in windows_candidates(
            userprofile.as_deref(),
            localappdata.as_deref(),
            program_files.as_deref(),
            &program_data,
        ) {
            push_unique(&mut out, p);
        }
        if program_data != Path::new(r"C:\ProgramData") {
            for p in windows_candidates(None, None, None, Path::new(r"C:\ProgramData")) {
                push_unique(&mut out, p);
            }
        }
    } else {
        for dir in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/games",
            "/usr/bin",
            "/snap/bin",
        ] {
            push_unique(&mut out, Path::new(dir).join("stockfish"));
        }
    }
    out
}

fn is_mock_name(s: &str) -> bool {
    s.to_ascii_lowercase().contains("mock")
}

/// First existing real (non-mock) Stockfish candidate.
pub fn discover_stockfish() -> Option<PathBuf> {
    stockfish_candidate_paths().into_iter().find(|p| {
        p.is_file()
            && !p
                .file_name()
                .map(|n| is_mock_name(&n.to_string_lossy()))
                .unwrap_or(false)
    })
}

/// Spawn `path`, run the UCI handshake with a bounded wait, then quit the engine.
pub fn probe_engine(path: &str) -> Result<EngineInfo, String> {
    let mut cmd = Command::new(path);
    configure_hidden_window(&mut cmd);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to start engine: {e}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("engine stdio was unavailable".to_string());
    };
    let rx = spawn_reader(stdout);
    let mut result = writeln!(stdin, "uci")
        .and_then(|_| stdin.flush())
        .map_err(|e| format!("failed sending uci: {e}"))
        .and_then(|_| {
            let deadline = Instant::now() + PROBE_TIMEOUT;
            let mut name: Option<String> = None;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(line) => {
                        if let Some(n) = line.strip_prefix("id name ") {
                            name = Some(n.trim().to_string());
                        }
                        if line == "uciok" {
                            return Ok(name);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        return Err("engine did not answer 'uci' in time".to_string())
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("engine exited before 'uciok'".to_string())
                    }
                }
            }
        });
    let _ = writeln!(stdin, "quit").and_then(|_| stdin.flush());
    let deadline = Instant::now() + Duration::from_millis(300);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let name = match result.as_mut() {
        Ok(n) => n.take().filter(|n| !n.is_empty()),
        Err(_) => None,
    };
    result.map(|_| {
        let name = name.unwrap_or_else(|| file_stem_of(path));
        let is_mock = is_mock_name(&name) || is_mock_name(path);
        EngineInfo {
            path: path.to_string(),
            name,
            is_mock,
        }
    })
}

/// Convert a side-to-move centipawn evaluation to Lichess/Chess.com expected
/// win percentage in `[0.0, 100.0]`.
pub fn win_percent_cp(cp: i32) -> f32 {
    let c = f64::from(cp.clamp(-10_000, 10_000));
    let wp = 50.0 + 50.0 * (2.0 / (1.0 + (-0.00368208 * c).exp()) - 1.0);
    wp.clamp(0.0, 100.0) as f32
}

/// Full positional and engine context for Chess.com/Lichess-grade move classification.
#[derive(Debug, Clone, Copy)]
pub struct MoveClassificationContext {
    pub best_cp_stm: i32,
    pub played_cp_stm: i32,
    pub second_best_cp_stm: Option<i32>,
    pub played_is_best: bool,
    pub is_book: bool,
    pub is_material_sacrifice: bool,
    pub is_checkmate: bool,
    pub is_only_legal_move: bool,
}

/// Classify a move using win-probability loss, uniqueness gap vs 2nd-best line,
/// and genuine material sacrifice criteria.
pub fn classify_move_rich(ctx: MoveClassificationContext) -> MoveClass {
    if ctx.is_book {
        return MoveClass::Book;
    }

    let win_before = win_percent_cp(ctx.best_cp_stm);
    let win_after = win_percent_cp(ctx.played_cp_stm);
    let win_loss = (win_before - win_after).max(0.0);
    let uniqueness_win = ctx
        .second_best_cp_stm
        .map(|s| (win_before - win_percent_cp(s)).max(0.0))
        .unwrap_or(0.0);

    // Brilliant (!!): genuine non-forced, non-checkmate material sacrifice that is
    // uniquely best in a real fight (second-best move not already crushing, >=8% win gap),
    // OR the #1 tactical piece sacrifice beating every alternative by >=120 centipawns
    // (such as a deflection/discovered-attack sacrifice winning the opponent's queen,
    // while still excluding routine forced mates >= +9000).
    let second_cp = ctx.second_best_cp_stm;
    let cp_gap_over_second = second_cp
        .map(|s| ctx.best_cp_stm.saturating_sub(s))
        .unwrap_or(0);
    let sharp_unique_sacrifice = second_cp.is_some_and(|s| s < 650) && uniqueness_win >= 8.0;
    let decisive_top_sacrifice =
        ctx.played_is_best && second_cp.is_some_and(|s| s < 1_200) && cp_gap_over_second >= 120;

    if !ctx.is_only_legal_move
        && !ctx.is_checkmate
        && ctx.is_material_sacrifice
        && (ctx.played_is_best || win_loss <= 1.5)
        && ctx.best_cp_stm < 9_000
        && ctx.played_cp_stm > -100
        && (sharp_unique_sacrifice || decisive_top_sacrifice)
    {
        return MoveClass::Brilliant;
    }

    // Great (!): critical only-good-move that saves the game or seizes a decisive edge.
    if !ctx.is_only_legal_move
        && !ctx.is_checkmate
        && ctx.played_is_best
        && ctx.best_cp_stm < 9_000
        && second_cp.is_some_and(|s| s < 600)
        && ctx.best_cp_stm > -150
        && uniqueness_win >= 12.0
    {
        return MoveClass::Great;
    }

    if ctx.played_is_best || win_loss <= 1.5 {
        MoveClass::Best
    } else if win_loss <= 4.0 {
        MoveClass::Excellent
    } else if win_loss <= 7.5 {
        MoveClass::Good
    } else if win_loss <= 13.5
        || (ctx.best_cp_stm >= 250 && (-100..=80).contains(&ctx.played_cp_stm) && win_loss > 7.5)
    {
        MoveClass::Miss
    } else if win_loss <= 22.0 {
        MoveClass::Mistake
    } else {
        MoveClass::Blunder
    }
}

pub fn classify_centipawn_loss(loss: i32) -> MoveClass {
    if loss >= 250 {
        MoveClass::Blunder
    } else if loss >= 120 {
        MoveClass::Mistake
    } else if loss >= 60 {
        MoveClass::Miss
    } else if loss >= 21 {
        MoveClass::Good
    } else if loss >= 1 {
        MoveClass::Excellent
    } else {
        MoveClass::Best
    }
}

pub fn classify_move(loss: i32, played_is_best: bool, _best_score: i32) -> MoveClass {
    if played_is_best || loss <= 0 {
        MoveClass::Best
    } else {
        classify_centipawn_loss(loss)
    }
}

pub fn classify_review_move(
    loss: i32,
    played_is_best: bool,
    best_score: i32,
    is_book: bool,
) -> MoveClass {
    if is_book {
        MoveClass::Book
    } else {
        classify_move(loss, played_is_best, best_score)
    }
}

fn parse_info_line(line: &str) -> Option<VariationBuilder> {
    let tokens = line.split_whitespace().collect::<Vec<_>>();
    if tokens.get(1) == Some(&"string") {
        return None;
    }
    let mut multipv = 1;
    let mut depth = 0;
    let mut score = None;
    let mut pv = Vec::new();

    let mut i = 0usize;
    while let Some(&tok) = tokens.get(i) {
        match tok {
            "string" => return None,
            "lowerbound" | "upperbound" => return None,
            "depth" => {
                let Some(val) = tokens.get(i + 1) else {
                    break;
                };
                depth = val.parse().ok()?;
                i += 2;
            }
            "multipv" => {
                let Some(val) = tokens.get(i + 1) else {
                    break;
                };
                multipv = val.parse().ok()?;
                i += 2;
            }
            "score" => {
                let (Some(&kind), Some(val)) = (tokens.get(i + 1), tokens.get(i + 2)) else {
                    break;
                };
                score = match kind {
                    "cp" => Some(Score::Centipawns(val.parse().ok()?)),
                    "mate" => Some(Score::Mate(val.parse().ok()?)),
                    _ => None,
                };
                i += 3;
            }
            "pv" => {
                if let Some(rest) = tokens.get(i + 1..) {
                    pv.extend(rest.iter().map(|t| (*t).to_string()));
                }
                break;
            }
            _ => i += 1,
        }
    }

    Some(VariationBuilder {
        multipv,
        depth,
        score: score?,
        pv,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn go_command_adds_time_cap_and_root_moves() {
        let none = super::SearchLimits::default();
        assert_eq!(super::go_command(24, &none).unwrap(), "go depth 24");
        let capped = super::SearchLimits {
            movetime_ms: Some(9000),
            searchmoves: vec!["e2e4".into(), "e7e8q".into()],
        };
        assert_eq!(
            super::go_command(20, &capped).unwrap(),
            "go depth 20 movetime 9000 searchmoves e2e4 e7e8q"
        );
        let bad = super::SearchLimits {
            searchmoves: vec!["e2e4 quit".into()],
            ..Default::default()
        };
        assert!(super::go_command(20, &bad).is_err());
    }

    use super::*;

    #[test]
    fn classifies_chesscom_style_move_labels() {
        assert_eq!(classify_review_move(30, true, 0, true), MoveClass::Book);
        assert_eq!(classify_centipawn_loss(0), MoveClass::Best);
        assert_eq!(classify_move(8, false, 0), MoveClass::Excellent);
        assert_eq!(classify_centipawn_loss(20), MoveClass::Excellent);
        assert_eq!(classify_centipawn_loss(59), MoveClass::Good);
        assert_eq!(classify_centipawn_loss(60), MoveClass::Miss);
        assert_eq!(classify_centipawn_loss(120), MoveClass::Mistake);
        assert_eq!(classify_centipawn_loss(250), MoveClass::Blunder);
    }

    #[test]
    fn legacy_classify_move_never_awards_fake_brilliant() {
        assert_eq!(classify_move(0, true, 9950), MoveClass::Best);
        assert_eq!(classify_move(0, true, 800), MoveClass::Best);
        assert_eq!(classify_move(0, true, 200), MoveClass::Best);
        assert_eq!(classify_move(0, false, 800), MoveClass::Best);
    }

    #[test]
    fn rich_classifier_enforces_strict_brilliant_and_great_rules() {
        // Routine checkmate when already crushing (+9950) is Best, never Brilliant.
        assert_eq!(
            classify_move_rich(MoveClassificationContext {
                best_cp_stm: 9950,
                played_cp_stm: 9950,
                second_best_cp_stm: Some(900),
                played_is_best: true,
                is_book: false,
                is_material_sacrifice: false,
                is_checkmate: true,
                is_only_legal_move: false,
            }),
            MoveClass::Best
        );

        // Routine rook check when already +9900 (even if sacrificial) is Best, never Brilliant.
        assert_eq!(
            classify_move_rich(MoveClassificationContext {
                best_cp_stm: 9900,
                played_cp_stm: 9900,
                second_best_cp_stm: Some(500),
                played_is_best: true,
                is_book: false,
                is_material_sacrifice: true,
                is_checkmate: false,
                is_only_legal_move: false,
            }),
            MoveClass::Best
        );

        // Genuine knight sacrifice at +150 where 2nd best is -80 (~21% win gap) IS Brilliant!
        assert_eq!(
            classify_move_rich(MoveClassificationContext {
                best_cp_stm: 150,
                played_cp_stm: 150,
                second_best_cp_stm: Some(-80),
                played_is_best: true,
                is_book: false,
                is_material_sacrifice: true,
                is_checkmate: false,
                is_only_legal_move: false,
            }),
            MoveClass::Brilliant
        );

        // Non-sacrificial only-good-move with >= 12% win uniqueness gap IS Great!
        assert_eq!(
            classify_move_rich(MoveClassificationContext {
                best_cp_stm: 120,
                played_cp_stm: 120,
                second_best_cp_stm: Some(-100),
                played_is_best: true,
                is_book: false,
                is_material_sacrifice: false,
                is_checkmate: false,
                is_only_legal_move: false,
            }),
            MoveClass::Great
        );

        // Forced only legal move is never Brilliant or Great.
        assert_eq!(
            classify_move_rich(MoveClassificationContext {
                best_cp_stm: 150,
                played_cp_stm: 150,
                second_best_cp_stm: Some(-200),
                played_is_best: true,
                is_book: false,
                is_material_sacrifice: true,
                is_checkmate: false,
                is_only_legal_move: true,
            }),
            MoveClass::Best
        );

        // +1050 -> +870 fluctuation while completely winning has ~1.9% win loss => Excellent.
        assert_eq!(
            classify_move_rich(MoveClassificationContext {
                best_cp_stm: 1050,
                played_cp_stm: 870,
                second_best_cp_stm: Some(900),
                played_is_best: false,
                is_book: false,
                is_material_sacrifice: false,
                is_checkmate: false,
                is_only_legal_move: false,
            }),
            MoveClass::Excellent
        );

        // Missing a winning tactic (+320 -> +20) is a Miss; throwing +300 into -400 is a Blunder.
        assert_eq!(
            classify_move_rich(MoveClassificationContext {
                best_cp_stm: 320,
                played_cp_stm: 20,
                second_best_cp_stm: Some(20),
                played_is_best: false,
                is_book: false,
                is_material_sacrifice: false,
                is_checkmate: false,
                is_only_legal_move: false,
            }),
            MoveClass::Miss
        );
        assert_eq!(
            classify_move_rich(MoveClassificationContext {
                best_cp_stm: 300,
                played_cp_stm: -400,
                second_best_cp_stm: Some(150),
                played_is_best: false,
                is_book: false,
                is_material_sacrifice: false,
                is_checkmate: false,
                is_only_legal_move: false,
            }),
            MoveClass::Blunder
        );
    }

    #[test]
    fn parses_uci_info_lines() {
        let line = "info depth 18 multipv 2 score cp -42 pv e2e4 e7e5 g1f3";
        let parsed = parse_info_line(line).expect("expected parse result");
        assert_eq!(parsed.multipv, 2);
        assert_eq!(parsed.depth, 18);
        assert_eq!(parsed.score, Score::Centipawns(-42));
        assert_eq!(parsed.pv, vec!["e2e4", "e7e5", "g1f3"]);
    }

    #[test]
    fn ignores_bounds_and_info_string() {
        assert!(parse_info_line("info string NNUE score cp 999").is_none());
        assert!(
            parse_info_line("info depth 18 multipv 1 score cp 250 lowerbound pv e2e4").is_none()
        );
        assert!(
            parse_info_line("info depth 18 multipv 1 score cp -100 upperbound pv e2e4").is_none()
        );
    }

    #[test]
    fn score_to_cp_is_monotone_and_never_flips_on_long_mates() {
        assert_eq!(Score::Mate(0).to_cp_side_to_move(), -10_000);
        assert!(Score::Mate(1).to_cp_side_to_move() > Score::Mate(5).to_cp_side_to_move());
        assert!(Score::Mate(105).to_cp_side_to_move() > 4_000);
        assert!(Score::Mate(-105).to_cp_side_to_move() < -4_000);
    }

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

    fn temp_root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf_engine_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("mkdir");
        d
    }

    #[test]
    fn name_matching_accepts_release_zip_names() {
        assert!(is_stockfish_binary_name(
            "stockfish-windows-x86-64-avx2.exe",
            true
        ));
        assert!(is_stockfish_binary_name("Stockfish.exe", true));
        assert!(!is_stockfish_binary_name("stockfish.zip", true));
        assert!(!is_stockfish_binary_name("readme.exe", true));
        assert!(is_stockfish_binary_name("stockfish-ubuntu-x86-64", false));
        assert!(!is_stockfish_binary_name("stockfish.tar", false));
    }

    #[test]
    fn walk_finds_nested_stockfish_within_depth() {
        let root = temp_root("walk");
        let nested = root.join("a").join("b");
        std::fs::create_dir_all(&nested).expect("mkdir");
        std::fs::write(nested.join("stockfish-windows-x86-64-avx2.exe"), b"x").expect("w");
        std::fs::write(nested.join("notes.txt"), b"x").expect("w");
        let deep = nested.join("c").join("d");
        std::fs::create_dir_all(&deep).expect("mkdir");
        std::fs::write(deep.join("stockfish.exe"), b"x").expect("w");
        let found = stockfish_files_in(&root, 3, true);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].ends_with("stockfish-windows-x86-64-avx2.exe"));
        assert_eq!(stockfish_files_in(&root, 4, true).len(), 2);
        assert!(stockfish_files_in(&root, 1, true).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_candidates_cover_scoop_winget_choco() {
        let root = temp_root("win");
        let up = root.join("user");
        let la = root.join("local");
        let pd = root.join("pdata");
        let scoop = up
            .join("scoop")
            .join("apps")
            .join("stockfish")
            .join("current");
        let winget = la
            .join("Microsoft")
            .join("WinGet")
            .join("Packages")
            .join("Stockfish.Stockfish_x")
            .join("sub");
        let choco = pd
            .join("chocolatey")
            .join("lib")
            .join("stockfish")
            .join("tools");
        for d in [&scoop, &winget, &choco] {
            std::fs::create_dir_all(d).expect("mkdir");
            std::fs::write(d.join("stockfish-windows-x86-64-avx2.exe"), b"x").expect("w");
        }
        let c = windows_candidates(Some(&up), Some(&la), None, &pd);
        for d in [&scoop, &winget, &choco] {
            assert!(c.iter().any(|p| p.starts_with(d)), "missing {d:?} in {c:?}");
        }
        assert!(c.contains(&up.join("scoop").join("shims").join("stockfish.exe")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discover_skips_mock_and_missing() {
        // Cannot assert a real engine exists; only that the result is never a mock.
        if let Some(p) = discover_stockfish() {
            assert!(!p.to_string_lossy().to_lowercase().contains("mock"));
        }
        assert!(!stockfish_candidate_paths().is_empty());
    }

    #[test]
    fn probe_reports_mock_and_rejects_garbage() {
        assert!(probe_engine("definitely-not-a-real-binary-xyz").is_err());
        let Some(p) = mock_path() else { return };
        let info = probe_engine(p.to_str().expect("utf8")).expect("probe");
        assert!(info.is_mock);
        assert_eq!(info.name, "MockStockfish");
        let eng = StockfishEngine::new(p.to_str().expect("utf8")).expect("engine");
        assert_eq!(eng.engine_name(), "MockStockfish");
        assert_eq!(eng.engine_id(), Some("MockStockfish"));
    }

    #[test]
    fn streaming_emits_depths_stops_fast_and_engine_is_reusable() {
        let Some(p) = mock_path() else { return };
        let mut eng = StockfishEngine::new(p.to_str().expect("utf8")).expect("engine");
        let stop = AtomicBool::new(false);
        let mut depths = Vec::new();
        let mut stop_at: Option<Instant> = None;
        let started = Instant::now();
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let res = eng
            .analyze_streaming(fen, 3, None, &stop, &mut |info| {
                assert_eq!(info.variations.len(), 3);
                assert_eq!(info.variations[0].multipv, 1);
                depths.push(info.depth);
                if depths.len() == 3 && stop_at.is_none() {
                    stop_at = Some(Instant::now());
                    stop.store(true, Ordering::Relaxed);
                }
            })
            .expect("stream");
        let latency = stop_at.map(|t| t.elapsed()).unwrap_or_default();
        eprintln!(
            "measured stop latency: {latency:?} (total {:?})",
            started.elapsed()
        );
        assert!(latency < Duration::from_millis(150), "latency {latency:?}");
        assert!(depths.windows(2).all(|w| w[1] > w[0]));
        assert!(res.is_some());

        // Engine is reusable for a bounded search on another position.
        let r = eng
            .analyze_fen(
                fen,
                AnalysisConfig {
                    depth: 5,
                    multipv: 2,
                },
            )
            .expect("reuse");
        assert!(!r.bestmove.is_empty());
        // And a second streaming search with an already-set stop returns immediately.
        assert_eq!(
            eng.analyze_streaming(fen, 1, None, &stop, &mut |_| {})
                .expect("pre-stopped"),
            None
        );
    }

    #[test]
    fn streaming_with_depth_limit_ends_naturally() {
        let Some(p) = mock_path() else { return };
        let mut eng = StockfishEngine::new(p.to_str().expect("utf8")).expect("engine");
        let stop = AtomicBool::new(false);
        let mut n = 0;
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let last = eng
            .analyze_streaming(fen, 2, Some(4), &stop, &mut |_| n += 1)
            .expect("stream");
        assert!(n >= 1);
        assert!(last.is_some());
    }

    #[test]
    fn play_session_returns_bestmove_from_mock() {
        // Build/locate mock-stockfish like app::find_stockfish_path does.
        let mut path = std::env::current_dir().unwrap();
        path.pop(); // workspace root from engine_controller/
        path.push("target");
        path.push("debug");
        path.push(if cfg!(windows) {
            "mock-stockfish.exe"
        } else {
            "mock-stockfish"
        });
        if !path.exists() {
            let _ = std::process::Command::new("cargo")
                .args(["build", "-p", "app", "--bin", "mock-stockfish"])
                .status();
        }
        if !path.exists() {
            eprintln!("mock-stockfish unavailable; skipping");
            return;
        }
        let mut session = PlaySession::new(
            path.to_str().unwrap(),
            PlayConfig {
                elo: Some(1500),
                movetime_ms: 50,
            },
        )
        .unwrap();
        let mv = session
            .best_move_from(&["e2e4".to_string(), "e7e5".to_string()])
            .unwrap();
        assert!(!mv.is_empty());
    }

    #[test]
    fn decisive_queen_winning_rook_sacrifice_is_brilliant_while_routine_mate_is_best() {
        // Real game Move 24: 24. Rxb7+!! Kxb7 25. Qxa2 (+1169 vs PV2 +1028)
        let sac = classify_move_rich(MoveClassificationContext {
            best_cp_stm: 1169,
            played_cp_stm: 1169,
            second_best_cp_stm: Some(1028),
            played_is_best: true,
            is_book: false,
            is_material_sacrifice: true,
            is_checkmate: false,
            is_only_legal_move: false,
        });
        assert_eq!(sac, MoveClass::Brilliant);

        // Routine rook check when already forced mate is Best, NOT Brilliant.
        let routine_mate_check = classify_move_rich(MoveClassificationContext {
            best_cp_stm: 9900,
            played_cp_stm: 9900,
            second_best_cp_stm: Some(9800),
            played_is_best: true,
            is_book: false,
            is_material_sacrifice: false,
            is_checkmate: false,
            is_only_legal_move: false,
        });
        assert_eq!(routine_mate_check, MoveClass::Best);
    }
}
