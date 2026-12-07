# Agent Notes

- Use `shakmaty` for board legality, FEN, SAN, and UCI. Do not add a custom board model.
- Repertoire data is a transposition-aware graph: `repertoire_nodes` plus `repertoire_moves`. Do not rebuild it as a tree.
- Course work should add metadata over the graph: Course -> Chapter -> Named Line -> existing graph path.
- Use Stockfish/UCI for evaluation truth. Do not use LLMs for chess evaluation or move explanations.
- Coach text should be short deterministic templates from engine results and chess geometry.
- FSRS (`forge_core::fsrs`, rs-fsrs) is the only scheduler: repertoire move edges store FSRS state; puzzles derive their FSRS card by replaying `review_events` (`forge_core::puzzle_sched`). Do not reintroduce SM-2; `opening_lines` / `srs_*` columns survive only so old databases migrate.
- GUI layout: Slint markup lives in `app/ui/*.slint` (compiled by `app/build.rs`, SVG pieces embedded from `app/ui/pieces/`); Rust controllers live in `app/src/*_ctrl.rs`, each with `wire(&AppWindow, &AppCtx)`. Background threads open their own WAL connection (`util::open_thread_db` / `ForgeService::open_existing`) and never hold the `AppState` mutex across DB, engine, or network work.
- Live analysis runs through `app/src/analysis_worker.rs` (cancellable `StockfishEngine::analyze_streaming`); engine discovery is `engine_controller::discover_stockfish`.
- Keep normalized FEN as canonical position identity. Add Zobrist only as a measured cache/index.
- First implementation order:
  1. course metadata and derived line status;
  2. course UI/import routing;
  3. normalized review events.
- Keep `PROJECT_TRACKER.md`, `.env`, runtime DBs, Graphify output, and AI tool folders local-only.
