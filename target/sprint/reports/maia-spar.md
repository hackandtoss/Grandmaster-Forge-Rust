<summary>
Added Maia candidate acquisition by enabling lc0 VerboseMoveStats and parsing UCI moves with policy probabilities.
Malformed stats are ignored; if lc0 prints none, its validated bestmove becomes the sole candidate at probability 1.0.
Added deterministic weakness steering over only legal candidates whose policy meets max(5%, half the top policy).
Steering uses the existing deviation-position and opponent-UCI signals, sampling eligible target moves by their policy.
Only Maia + Spar Weaknesses uses this candidate flow; non-spar Maia continues through the existing bestmove path.
Extended mock lc0 and integration coverage, including the no-stats fallback path. Existing Spar Weak mode UI already works with Maia.
</summary>
<files>
engine_controller/src/maia.rs — candidate type, verbose policy parser and candidate search with bestmove fallback.
forge_core/src/bot.rs — plausible/legal Maia weakness selector and deterministic selection tests.
app/src/play_ctrl.rs — route only Maia Spar Weaknesses through candidate selection.
app/src/mock_lc0.rs — emit realistic candidate statistics when VerboseMoveStats is enabled; support absent-stat testing.
app/tests/mock_lc0.rs — integration tests for candidate output and no-stat bestmove fallback.
</files>
<schema>none</schema>
<tests>
New tests: parses_verbose_move_stats_with_spacing_and_mate_tokens; maia_spar_selects_plausible_weakness_target_deterministically; maia_spar_ignores_below_floor_steering_candidate; mock_lc0_candidate_call_returns_verbose_policy_moves; candidate_call_falls_back_to_bestmove_without_verbose_stats.
All Cargo commands below used `$env:CARGO_TARGET_DIR="D:\Grandmaster-Forge-Rust\target\pool-maia"; $env:CARGO_BUILD_JOBS="4"` from the sprint worktree.
PASS — `cargo fmt --all -- --check`.
PASS — `cargo clippy -p engine_controller -p forge_core -p app --all-targets -- -D warnings`.
PASS — `cargo test -p engine_controller` (39 passed).
PASS — `cargo test -p forge_core` (300 passed).
PASS — `cargo test -p app` (143 passed, 2 ignored; mock-lc0 integration tests 5 passed).
PASS — `cargo check -p app`.
PASS — `git diff --check`.
The first dedicated-pool app test build timed out during compilation; rerunning the same command completed successfully. No other cargo jobs were left running when requested to use the dedicated pool.
</tests>
<ui_changes>None. The existing Bot Mode “Spar Weak” control selects SparWeaknesses; selecting Maia in the same custom-engine tab now retains policy-based weakness steering.</ui_changes>
<risks>
The candidate search still requests `go nodes 1` to preserve current Maia latency; the returned policy list is whatever VerboseMoveStats that lc0 build emits for that search, not an exhaustive legal-move policy. A fallback candidate has probability 1.0 and therefore cannot be steered elsewhere. Existing bestmove API and behavior for non-spar play are unchanged.
</risks>
<unrelated_findings>none</unrelated_findings>
