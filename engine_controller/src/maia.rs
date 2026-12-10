use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const MOVE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaiaWeights {
    pub elo: u32,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaiaInstallation {
    pub lc0_path: PathBuf,
    pub weights: Vec<MaiaWeights>,
}

/// One move from lc0's policy output, with probability in the range `0.0..=1.0`.
/// Policy probabilities are reported as fractions rather than percentages.
#[derive(Debug, Clone, PartialEq)]
pub struct MaiaCandidate {
    pub uci: String,
    pub probability: f64,
}

/// Parse one lc0 `VerboseMoveStats` line, such as `info string e2e4 (322 ) N: 0 (+ 0) (P: 31.25%)`.
/// Unrecognized lines, malformed probabilities, and invalid UCI-shaped moves are ignored.
pub fn parse_verbose_move_stats(line: &str) -> Option<MaiaCandidate> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let info_string = tokens
        .windows(2)
        .position(|pair| pair[0] == "info" && pair[1] == "string")?;
    let uci = *tokens.get(info_string + 2)?;
    if !is_valid_uci_move(uci) {
        return None;
    }

    let probability_percent = tokens.iter().enumerate().find_map(|(index, token)| {
        let value = token
            .strip_prefix("(P:")
            .or_else(|| token.strip_prefix("P:"))?;
        let value = if value.is_empty() {
            tokens.get(index + 1).copied().unwrap_or_default()
        } else {
            value
        };
        let value = value.trim_end_matches(['%', ')', '(']);
        value.parse::<f64>().ok()
    })?;
    if !probability_percent.is_finite() || !(0.0..=100.0).contains(&probability_percent) {
        return None;
    }
    Some(MaiaCandidate {
        uci: uci.to_string(),
        probability: probability_percent / 100.0,
    })
}

/// Extract the Elo rating from a supported Maia network filename.
///
/// Accepted names have the form `maia-1500.pb.gz`, `maia_1500.pb.gz`,
/// `maia1500.pb.gz`, or `maia-2-1500.pb.gz`. Ratings outside 1000..=2200
/// and names with any other suffix are ignored.
pub fn parse_maia_elo_from_filename(name: &str) -> Option<u32> {
    let filename = Path::new(name).file_name()?.to_str()?;
    let lower = filename.to_ascii_lowercase();
    let stem = lower.strip_suffix(".pb.gz")?;
    let remainder = stem.strip_prefix("maia")?;
    let remainder = remainder.strip_prefix("-2-").unwrap_or(remainder);
    let digits = remainder.trim_start_matches(['-', '_']);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let elo = digits.parse::<u32>().ok()?;
    (1000..=2200).contains(&elo).then_some(elo)
}

/// Find an lc0 executable and Maia network files in the supplied locations.
pub fn discover_maia_in(
    lc0_candidates: &[PathBuf],
    weight_dirs: &[PathBuf],
) -> Option<MaiaInstallation> {
    for lc0_path in lc0_candidates {
        if !lc0_path.is_file() {
            continue;
        }

        let mut weights = Vec::new();
        for directory in weight_dirs {
            let Ok(entries) = fs::read_dir(directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(filename) = path.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                let Some(elo) = parse_maia_elo_from_filename(filename) else {
                    continue;
                };
                if !weights
                    .iter()
                    .any(|weight: &MaiaWeights| weight.path == path)
                {
                    weights.push(MaiaWeights { elo, path });
                }
            }
        }
        weights.sort_by(|left, right| {
            left.elo
                .cmp(&right.elo)
                .then_with(|| left.path.cmp(&right.path))
        });
        if !weights.is_empty() {
            return Some(MaiaInstallation {
                lc0_path: lc0_path.clone(),
                weights,
            });
        }
    }
    None
}

/// Search conventional lc0 locations and Maia weight directories.
pub fn discover_maia() -> Option<MaiaInstallation> {
    let executable_names = if cfg!(windows) {
        ["lc0.exe", "lc0"]
    } else {
        ["lc0", "lc0.exe"]
    };
    let mut lc0_candidates = Vec::new();

    if let Some(configured) = std::env::var_os("LC0_PATH") {
        let configured = PathBuf::from(configured);
        if configured.is_dir() {
            for name in executable_names {
                lc0_candidates.push(configured.join(name));
            }
        } else {
            lc0_candidates.push(configured);
        }
    }

    // lc0 may live next to Stockfish (the app's engines folder).
    for sf in crate::stockfish_candidate_paths() {
        if let Some(dir) = sf.parent().filter(|d| !d.as_os_str().is_empty()) {
            for name in executable_names {
                lc0_candidates.push(dir.join(name));
            }
        }
    }

    // Check bundled local ./engines and executable-relative engines/ directories first.
    for local_dir in [PathBuf::from("./engines"), PathBuf::from("./weights")] {
        for name in executable_names {
            lc0_candidates.push(local_dir.join(name));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for candidate_dir in [
                dir.to_path_buf(),
                dir.join("engines"),
                dir.parent().map(|p| p.join("engines")).unwrap_or_default(),
                dir.parent()
                    .and_then(|p| p.parent())
                    .map(|p| p.join("engines"))
                    .unwrap_or_default(),
            ] {
                if !candidate_dir.as_os_str().is_empty() {
                    for name in executable_names {
                        lc0_candidates.push(candidate_dir.join(name));
                    }
                }
            }
        }
    }

    if let Some(path_value) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path_value) {
            for name in executable_names {
                lc0_candidates.push(directory.join(name));
            }
        }
    }

    if cfg!(windows) {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            let base = PathBuf::from(local_app_data);
            for name in executable_names {
                lc0_candidates.push(base.join("Microsoft/WinGet/Links").join(name));
                lc0_candidates.push(base.join("Programs/lc0").join(name));
            }
        }
        if let Some(scoop) = std::env::var_os("SCOOP") {
            for name in executable_names {
                lc0_candidates.push(PathBuf::from(&scoop).join("apps/lc0/current").join(name));
            }
        }
        if let Some(home) = home_directory() {
            for name in executable_names {
                lc0_candidates.push(home.join("scoop/apps/lc0/current").join(name));
            }
        }
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(program_files) = std::env::var_os(key) {
                let base = PathBuf::from(program_files);
                for folder in ["lc0", "Leela Chess Zero"] {
                    for name in executable_names {
                        lc0_candidates.push(base.join(folder).join(name));
                    }
                }
            }
        }
    } else {
        for directory in [
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/home/linuxbrew/.linuxbrew/bin"),
        ] {
            for name in executable_names {
                lc0_candidates.push(directory.join(name));
            }
        }
    }

    let mut weight_dirs = Vec::new();
    if let Some(configured) = std::env::var_os("MAIA_WEIGHTS_DIR") {
        weight_dirs.push(PathBuf::from(configured));
    }
    weight_dirs.push(PathBuf::from("./weights"));
    weight_dirs.push(PathBuf::from("./engines"));
    if let Some(home) = home_directory() {
        weight_dirs.push(home.join("maia"));
    }
    for lc0_path in &lc0_candidates {
        if let Some(parent) = lc0_path.parent() {
            weight_dirs.push(parent.to_path_buf());
            weight_dirs.push(parent.join("weights"));
            weight_dirs.push(parent.join("maia"));
            if let Some(grandparent) = parent.parent() {
                weight_dirs.push(grandparent.join("weights"));
                weight_dirs.push(grandparent.join("maia"));
            }
        }
    }

    deduplicate_paths(&mut lc0_candidates);
    deduplicate_paths(&mut weight_dirs);
    discover_maia_in(&lc0_candidates, &weight_dirs)
}

/// Pick the available Maia network whose rating is closest to `target_elo`.
/// Ties prefer the lower rating, then the lexicographically earlier path.
pub fn select_nearest_weights(weights: &[MaiaWeights], target_elo: u32) -> Option<&MaiaWeights> {
    weights.iter().min_by(|left, right| {
        left.elo
            .abs_diff(target_elo)
            .cmp(&right.elo.abs_diff(target_elo))
            .then_with(|| left.elo.cmp(&right.elo))
            .then_with(|| left.path.cmp(&right.path))
    })
}

/// Return a compact status suitable for a UI label.
pub fn maia_status_summary(install: Option<&MaiaInstallation>) -> String {
    let Some(install) = install else {
        return "Maia unavailable (install lc0 + maia-*.pb.gz or set LC0_PATH / MAIA_WEIGHTS_DIR)"
            .to_string();
    };
    let Some(minimum) = install.weights.iter().map(|weight| weight.elo).min() else {
        return "Maia unavailable (install lc0 + maia-*.pb.gz or set LC0_PATH / MAIA_WEIGHTS_DIR)"
            .to_string();
    };
    let Some(maximum) = install.weights.iter().map(|weight| weight.elo).max() else {
        return "Maia unavailable (install lc0 + maia-*.pb.gz or set LC0_PATH / MAIA_WEIGHTS_DIR)"
            .to_string();
    };
    if minimum == maximum {
        format!("Maia ready ({minimum})")
    } else {
        format!("Maia ready ({minimum}–{maximum})")
    }
}

/// Backend names that are safe to pass on the command line.
pub fn is_safe_backend_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Extract backend names from lc0's `uci` output (`option name Backend type combo ... var X ...`).
pub fn parse_backend_options(uci_lines: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for line in uci_lines {
        let lower = line.to_ascii_lowercase();
        if !lower.starts_with("option name backend type combo") {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (i, token) in tokens.iter().enumerate() {
            if *token == "var" {
                if let Some(name) = tokens.get(i + 1) {
                    if is_safe_backend_name(name) && !out.iter().any(|o| o == name) {
                        out.push((*name).to_string());
                    }
                }
            }
        }
    }
    out
}

/// Ask lc0 which backends this build contains (runs `uci`, bounded wait). Blocking: call
/// from a background thread.
pub fn probe_backends(lc0_path: &Path) -> Vec<String> {
    let mut cmd = Command::new(lc0_path);
    crate::configure_hidden_window(&mut cmd);
    let Ok(mut child) = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Vec::new();
    };
    let rx = spawn_reader(stdout);
    let _ = writeln!(stdin, "uci").and_then(|()| stdin.flush());
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut lines = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(l) if l == "uciok" => break,
            Ok(l) => lines.push(l),
            Err(_) => break,
        }
    }
    let _ = writeln!(stdin, "quit").and_then(|()| stdin.flush());
    let _ = child.kill();
    let _ = child.wait();
    parse_backend_options(&lines)
}

/// The backend decision for Maia/lc0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendChoice {
    /// Value for `--backend=` (`None` = let lc0 pick its default).
    pub name: Option<String>,
    pub uses_gpu: bool,
}

const CPU_BACKENDS: &[&str] = &["dnnl", "blas", "onnx-cpu", "eigen", "openblas"];
const GPU_BACKENDS: &[&str] = &[
    "cuda",
    "cuda-auto",
    "cuda-fp16",
    "cudnn",
    "cudnn-auto",
    "cudnn-fp16",
    "onnx-dml",
    "onnx-cuda",
    "onnx-trt",
    "opencl",
    "metal",
    "sycl",
];

/// Pick an lc0 backend. `available` is what the lc0 build reports (may be empty = unknown).
/// A manual `override_name` (anything but "auto") always wins.
pub fn select_backend(
    best_gpu: Option<&crate::hw::GpuInfo>,
    gpu_enabled: bool,
    available: &[String],
    override_name: Option<&str>,
) -> BackendChoice {
    if let Some(o) = override_name
        .map(str::trim)
        .filter(|o| !o.is_empty() && *o != "auto")
    {
        if is_safe_backend_name(o) {
            return BackendChoice {
                name: Some(o.to_string()),
                uses_gpu: GPU_BACKENDS.contains(&o),
            };
        }
    }
    let has = |n: &str| available.iter().any(|a| a == n);
    if gpu_enabled {
        if let Some(gpu) = best_gpu {
            let prefs: &[&str] = if gpu.vendor == crate::hw::GpuVendor::Nvidia {
                &[
                    "cuda-auto",
                    "cuda",
                    "cudnn-auto",
                    "cudnn",
                    // onnx-dml before onnx-cuda: the onnx builds ship without the CUDA
                    // provider DLLs, so onnx-cuda fails to load while DirectML works on
                    // any DX12 GPU.
                    "onnx-dml",
                    "onnx-cuda",
                ]
            } else {
                &["onnx-dml", "opencl"]
            };
            let pick = if available.is_empty() {
                // Backend list unknown: assume the builds lc0 ships for Windows.
                prefs
                    .iter()
                    .copied()
                    .find(|p| matches!(*p, "cuda" | "onnx-dml"))
            } else {
                prefs.iter().copied().find(|p| has(p))
            };
            if let Some(p) = pick {
                return BackendChoice {
                    name: Some(p.to_string()),
                    uses_gpu: true,
                };
            }
        }
    }
    BackendChoice {
        name: CPU_BACKENDS
            .iter()
            .copied()
            .find(|b| has(b))
            .map(str::to_string),
        uses_gpu: false,
    }
}

/// One-line Settings text about the Maia/lc0 setup.
pub fn settings_line(
    install: Option<&MaiaInstallation>,
    choice: Option<&BackendChoice>,
    gpu_enabled: bool,
) -> String {
    let Some(install) = install else {
        return "Maia (optional): lc0 not found. Put lc0.exe next to Stockfish in the engines \
folder and maia-1100..1900.pb.gz in engines/maia/ (see docs/gpu.md)."
            .to_string();
    };
    let ratings = maia_status_summary(Some(install));
    let backend = match choice {
        Some(c) if c.uses_gpu => format!("GPU backend {}", c.name.as_deref().unwrap_or("auto")),
        Some(c) => format!(
            "CPU backend{}{}",
            c.name
                .as_deref()
                .map(|n| format!(" {n}"))
                .unwrap_or_default(),
            if gpu_enabled {
                " (no GPU backend available)"
            } else {
                ""
            }
        ),
        None => "backend pending".to_string(),
    };
    format!("{ratings} - {backend}")
}

type BackendCache = std::sync::Mutex<Vec<(PathBuf, Vec<String>)>>;

fn backend_cache() -> &'static BackendCache {
    static CACHE: std::sync::OnceLock<BackendCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// Backends of `lc0_path`, probing on first use (blocking: background threads only).
pub fn available_backends(lc0_path: &Path) -> Vec<String> {
    {
        let c = backend_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, v)) = c.iter().find(|(p, _)| p == lc0_path) {
            return v.clone();
        }
    }
    let v = probe_backends(lc0_path);
    backend_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((lc0_path.to_path_buf(), v.clone()));
    v
}

/// Backend for the current performance settings and detected hardware (blocking).
pub fn current_backend_choice(install: &MaiaInstallation) -> BackendChoice {
    let s = crate::budget::settings();
    let hw = crate::hw::get_blocking();
    let available = available_backends(&install.lc0_path);
    select_backend(
        hw.best_gpu(),
        s.gpu_enabled,
        &available,
        s.gpu_backend.as_deref(),
    )
}

/// A running lc0 process configured with one Maia weights file.
pub struct MaiaEngine {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

impl MaiaEngine {
    /// Start lc0, load the selected network, and complete the UCI readiness handshake.
    pub fn new(lc0_path: &Path, weights_path: &Path) -> Result<Self, String> {
        Self::new_with_backend(lc0_path, weights_path, None)
    }

    /// Like [`MaiaEngine::new`] but forces an lc0 `--backend` (e.g. `cuda`, `onnx-dml`).
    pub fn new_with_backend(
        lc0_path: &Path,
        weights_path: &Path,
        backend: Option<&str>,
    ) -> Result<Self, String> {
        let mut weights_argument = OsString::from("--weights=");
        weights_argument.push(weights_path.as_os_str());
        let mut cmd = Command::new(lc0_path);
        crate::configure_hidden_window(&mut cmd);
        if let Some(b) = backend.filter(|b| is_safe_backend_name(b)) {
            cmd.arg(format!("--backend={b}"));
        }
        let mut child = cmd
            .arg(weights_argument)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("failed to start lc0: {error}"))?;

        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("lc0 stdin was unavailable".to_string());
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("lc0 stdout was unavailable".to_string());
        };
        let mut engine = Self {
            child,
            stdin,
            lines: spawn_reader(stdout),
        };
        let handshake_deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        engine.send_command("uci")?;
        engine.wait_for_line("uciok", handshake_deadline)?;
        engine.send_command("setoption name Threads value 1")?;
        engine.send_command("isready")?;
        engine.wait_for_line("readyok", handshake_deadline)?;
        Ok(engine)
    }

    /// Ask lc0 for the Maia policy's one-node choice after the supplied UCI moves.
    pub fn best_move_from(&mut self, moves_uci: &[String]) -> Result<String, String> {
        self.best_move_from_start(None, moves_uci)
    }

    /// Return Maia's policy candidates for a game position. When this lc0 build does not emit
    /// verbose move statistics, the legal `bestmove` is returned with probability `1.0`.
    pub fn candidate_moves_from_start(
        &mut self,
        start_fen: Option<&str>,
        moves_uci: &[String],
    ) -> Result<Vec<MaiaCandidate>, String> {
        if start_fen.is_some_and(|f| f.contains(['\n', '\r'])) {
            return Err("invalid FEN containing newline".to_string());
        }
        if moves_uci
            .iter()
            .any(|move_text| !is_valid_uci_move(move_text))
        {
            return Err("invalid UCI move in position history".to_string());
        }

        let mut position = match start_fen {
            Some(fen) => format!("position fen {fen}"),
            None => String::from("position startpos"),
        };
        if !moves_uci.is_empty() {
            position.push_str(" moves");
            for move_text in moves_uci {
                position.push(' ');
                position.push_str(move_text);
            }
        }
        self.send_command("setoption name VerboseMoveStats value true")?;
        self.send_command("isready")?;
        self.wait_for_line("readyok", Instant::now() + HANDSHAKE_TIMEOUT)?;
        self.send_command(&position)?;
        self.send_command("go nodes 1")?;

        let deadline = Instant::now() + MOVE_TIMEOUT;
        let mut candidates: Vec<MaiaCandidate> = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let _ = self.send_command("stop");
                return Err("lc0 timed out while searching for Maia policy moves".to_string());
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    if let Some(candidate) = parse_verbose_move_stats(&line) {
                        if let Some(existing) = candidates
                            .iter_mut()
                            .find(|existing| existing.uci == candidate.uci)
                        {
                            existing.probability = candidate.probability;
                        } else {
                            candidates.push(candidate);
                        }
                    }
                    if let Some(rest) = line.strip_prefix("bestmove ") {
                        let best_move = rest.split_whitespace().next().unwrap_or_default();
                        if best_move.is_empty() || best_move == "(none)" || best_move == "0000" {
                            return Err("lc0 returned no legal best move".to_string());
                        }
                        if !is_valid_uci_move(best_move) {
                            return Err("lc0 returned an invalid UCI best move".to_string());
                        }
                        if candidates.is_empty() {
                            candidates.push(MaiaCandidate {
                                uci: best_move.to_string(),
                                probability: 1.0,
                            });
                        }
                        return Ok(candidates);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.send_command("stop");
                    return Err("lc0 timed out while searching for Maia policy moves".to_string());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("lc0 exited before returning a best move".to_string());
                }
            }
        }
    }

    /// Like [`Self::best_move_from`] for a game that began at `start_fen`.
    pub fn best_move_from_start(
        &mut self,
        start_fen: Option<&str>,
        moves_uci: &[String],
    ) -> Result<String, String> {
        if start_fen.is_some_and(|f| f.contains(['\n', '\r'])) {
            return Err("invalid FEN containing newline".to_string());
        }
        if moves_uci
            .iter()
            .any(|move_text| !is_valid_uci_move(move_text))
        {
            return Err("invalid UCI move in position history".to_string());
        }

        let mut position = match start_fen {
            Some(fen) => format!("position fen {fen}"),
            None => String::from("position startpos"),
        };
        if !moves_uci.is_empty() {
            position.push_str(" moves");
            for move_text in moves_uci {
                position.push(' ');
                position.push_str(move_text);
            }
        }
        self.send_command(&position)?;
        self.send_command("go nodes 1")?;

        let deadline = Instant::now() + MOVE_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let _ = self.send_command("stop");
                return Err("lc0 timed out while searching for a Maia move".to_string());
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    if let Some(rest) = line.strip_prefix("bestmove ") {
                        let best_move = rest.split_whitespace().next().unwrap_or_default();
                        if best_move.is_empty() || best_move == "(none)" || best_move == "0000" {
                            return Err("lc0 returned no legal best move".to_string());
                        }
                        if !is_valid_uci_move(best_move) {
                            return Err("lc0 returned an invalid UCI best move".to_string());
                        }
                        return Ok(best_move.to_string());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.send_command("stop");
                    return Err("lc0 timed out while searching for a Maia move".to_string());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("lc0 exited before returning a best move".to_string());
                }
            }
        }
    }

    fn send_command(&mut self, command: &str) -> Result<(), String> {
        writeln!(self.stdin, "{command}")
            .and_then(|()| self.stdin.flush())
            .map_err(|error| format!("failed to write to lc0: {error}"))
    }

    fn wait_for_line(&self, expected: &str, deadline: Instant) -> Result<(), String> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("lc0 timed out waiting for '{expected}'"));
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) if line == expected => return Ok(()),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("lc0 timed out waiting for '{expected}'"));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("lc0 exited before '{expected}'"));
                }
            }
        }
    }
}

impl Drop for MaiaEngine {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let let_flush = self.stdin.flush();
        let _ = let_flush;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_reader(stdout: std::process::ChildStdout) -> Receiver<String> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if sender.send(line.trim().to_string()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    receiver
}

fn is_valid_uci_move(move_text: &str) -> bool {
    let bytes = move_text.as_bytes();
    (bytes.len() == 4 || bytes.len() == 5)
        && (b'a'..=b'h').contains(&bytes[0])
        && (b'1'..=b'8').contains(&bytes[1])
        && (b'a'..=b'h').contains(&bytes[2])
        && (b'1'..=b'8').contains(&bytes[3])
        && (bytes.len() == 4 || matches!(bytes[4], b'q' | b'r' | b'b' | b'n'))
}

fn home_directory() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn deduplicate_paths(paths: &mut Vec<PathBuf>) {
    let mut unique = Vec::with_capacity(paths.len());
    for path in paths.drain(..) {
        if !unique.contains(&path) {
            unique.push(path);
        }
    }
    *paths = unique;
}

#[cfg(test)]
mod tests {
    use super::{
        discover_maia_in, maia_status_summary, parse_backend_options, parse_maia_elo_from_filename,
        parse_verbose_move_stats, select_backend, select_nearest_weights, settings_line,
        BackendChoice, MaiaInstallation, MaiaWeights,
    };
    use crate::hw::{GpuInfo, GpuVendor};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_TEMP_ID: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("maia-module-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("temporary test directory should be created");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn gpu(vendor: GpuVendor) -> GpuInfo {
        GpuInfo {
            vendor,
            name: "g".into(),
            vram_mb: Some(8192),
        }
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_verbose_move_stats_with_spacing_and_mate_tokens() {
        let parsed =
            parse_verbose_move_stats("info string e2e4 (322 ) N: 0 (+ 0) (P: 31.25%) WL: 0.5")
                .expect("move stats should parse");
        assert_eq!(parsed.uci, "e2e4");
        assert!((parsed.probability - 0.3125).abs() < f64::EPSILON);

        let parsed =
            parse_verbose_move_stats("info   string   e7e5 (19) N: 1 (+0) (P: 7.5%) score mate 3")
                .expect("irregular spacing and mate annotation should not hide policy");
        assert_eq!(parsed.uci, "e7e5");
        assert!((parsed.probability - 0.075).abs() < f64::EPSILON);
        assert!(parse_verbose_move_stats("info string e2e4 score mate 3").is_none());
        assert!(parse_verbose_move_stats("info string e2e4 (P: NaN%)").is_none());
    }

    #[test]
    fn parses_backend_combo_line() {
        let lines = names(&[
            "id name Lc0",
            "option name Threads type spin default 2 min 1 max 128",
            "option name Backend type combo default cuda-auto var cuda-auto var cuda var onnx-dml var blas",
        ]);
        assert_eq!(
            parse_backend_options(&lines),
            names(&["cuda-auto", "cuda", "onnx-dml", "blas"])
        );
    }

    #[test]
    fn backend_choice_by_vendor_and_toggle() {
        let all = names(&["cuda", "onnx-dml", "blas"]);
        let nv = gpu(GpuVendor::Nvidia);
        let amd = gpu(GpuVendor::Amd);
        let c = select_backend(Some(&nv), true, &all, None);
        assert_eq!((c.name.as_deref(), c.uses_gpu), (Some("cuda"), true));
        let c = select_backend(Some(&amd), true, &all, None);
        assert_eq!((c.name.as_deref(), c.uses_gpu), (Some("onnx-dml"), true));
        // GPU toggle off, or no GPU: CPU backend
        for c in [
            select_backend(Some(&nv), false, &all, None),
            select_backend(None, true, &all, None),
        ] {
            assert_eq!((c.name.as_deref(), c.uses_gpu), (Some("blas"), false));
        }
        // NVIDIA but this build only has DirectML
        let dml = names(&["onnx-dml"]);
        assert_eq!(
            select_backend(Some(&nv), true, &dml, None).name.as_deref(),
            Some("onnx-dml")
        );
        // NVIDIA with the onnx build (onnx-cuda listed but its DLLs are not shipped)
        let onnx = names(&["onnx-cpu", "onnx-cuda", "onnx-dml"]);
        assert_eq!(
            select_backend(Some(&nv), true, &onnx, None).name.as_deref(),
            Some("onnx-dml")
        );
        // unknown backend list: assume shipped builds; CPU leaves lc0 default
        assert_eq!(
            select_backend(Some(&nv), true, &[], None).name.as_deref(),
            Some("cuda")
        );
        assert_eq!(select_backend(None, false, &[], None).name, None);
        // manual override wins, "auto" and junk are ignored
        let o = select_backend(None, false, &all, Some("onnx-dml"));
        assert_eq!((o.name.as_deref(), o.uses_gpu), (Some("onnx-dml"), true));
        assert_eq!(
            select_backend(None, false, &all, Some("auto"))
                .name
                .as_deref(),
            Some("blas")
        );
        assert_eq!(
            select_backend(None, false, &all, Some("x; rm"))
                .name
                .as_deref(),
            Some("blas")
        );
    }

    #[test]
    fn settings_line_explains_missing_lc0() {
        assert!(settings_line(None, None, false).contains("engines/maia/"));
        let install = MaiaInstallation {
            lc0_path: PathBuf::from("lc0"),
            weights: vec![MaiaWeights {
                elo: 1100,
                path: PathBuf::from("maia-1100.pb.gz"),
            }],
        };
        let c = BackendChoice {
            name: Some("cuda".into()),
            uses_gpu: true,
        };
        assert_eq!(
            settings_line(Some(&install), Some(&c), true),
            "Maia ready (1100) - GPU backend cuda"
        );
    }

    #[test]
    fn parses_supported_maia_filename_forms_and_range() {
        for (name, expected) in [
            ("maia-1100.pb.gz", Some(1100)),
            ("maia_1500.pb.gz", Some(1500)),
            ("maia1500.pb.gz", Some(1500)),
            ("maia-2-1900.pb.gz", Some(1900)),
            ("Maia-2200.PB.GZ", Some(2200)),
            ("maia-999.pb.gz", None),
            ("maia-2201.pb.gz", None),
            ("maia-1500.pb", None),
            ("other-1500.pb.gz", None),
        ] {
            assert_eq!(parse_maia_elo_from_filename(name), expected, "{name}");
        }
    }

    #[test]
    fn selects_closest_rating_and_prefers_lower_on_ties() {
        let weights = vec![
            MaiaWeights {
                elo: 1400,
                path: PathBuf::from("1400.pb.gz"),
            },
            MaiaWeights {
                elo: 1600,
                path: PathBuf::from("1600.pb.gz"),
            },
            MaiaWeights {
                elo: 1900,
                path: PathBuf::from("1900.pb.gz"),
            },
        ];
        assert_eq!(select_nearest_weights(&weights, 1510), Some(&weights[1]));
        assert_eq!(select_nearest_weights(&weights, 1500), Some(&weights[0]));
        assert_eq!(select_nearest_weights(&weights, 1800), Some(&weights[2]));
        assert_eq!(select_nearest_weights(&[], 1500), None);
    }

    #[test]
    fn summarizes_available_rating_range_and_absence() {
        assert_eq!(
            maia_status_summary(None),
            "Maia unavailable (install lc0 + maia-*.pb.gz or set LC0_PATH / MAIA_WEIGHTS_DIR)"
        );
        let install = MaiaInstallation {
            lc0_path: PathBuf::from("lc0"),
            weights: vec![
                MaiaWeights {
                    elo: 1900,
                    path: PathBuf::from("1900.pb.gz"),
                },
                MaiaWeights {
                    elo: 1100,
                    path: PathBuf::from("1100.pb.gz"),
                },
            ],
        };
        assert_eq!(
            maia_status_summary(Some(&install)),
            "Maia ready (1100–1900)"
        );
    }

    #[test]
    fn discovers_lc0_and_weights_in_temporary_directories() {
        let temp = TempDir::new();
        let bin_dir = temp.0.join("bin");
        let weight_dir = temp.0.join("nets");
        fs::create_dir_all(&bin_dir).expect("binary directory should be created");
        fs::create_dir_all(&weight_dir).expect("weights directory should be created");
        let lc0 = bin_dir.join(if cfg!(windows) { "lc0.exe" } else { "lc0" });
        fs::write(&lc0, b"test executable placeholder").expect("lc0 placeholder should be written");
        fs::write(weight_dir.join("maia-1100.pb.gz"), b"network")
            .expect("network placeholder should be written");
        fs::write(weight_dir.join("not-a-network.pb.gz"), b"ignored")
            .expect("irrelevant placeholder should be written");

        let installation = discover_maia_in(std::slice::from_ref(&lc0), &[weight_dir]);
        assert_eq!(
            installation,
            Some(MaiaInstallation {
                lc0_path: lc0,
                weights: vec![MaiaWeights {
                    elo: 1100,
                    path: temp.0.join("nets/maia-1100.pb.gz"),
                }],
            })
        );
    }
}
