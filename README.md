# Grandmaster Forge

A Rust desktop chess training platform combining ideas from Lichess, Chess.com, AIMchess, ChessReps, and ChessIgma — course-based opening repertoire builder, per-move-edge FSRS spaced-repetition drills, play vs a book-driven bot, game review with engine analysis, weakness profiling, puzzles, and Lichess + Chess.com sync.

---

## Product Vision

Grandmaster Forge is a local-first chess trainer: fast, private, and built around the user's own games. The long-term goal is not just to store opening lines, but to identify repeated tactical failures, explain them with deterministic chess geometry, and feed those exact positions back into spaced repetition.

Core rules:
- Use `shakmaty` for board legality, SAN/UCI, FEN, and position handling; do not invent a custom board model.
- Treat repertoires as a transposition-aware position graph, not a move tree.
- Use Stockfish/UCI for evaluation truth. Use heuristics for human-readable tactical labels. Do not use LLMs for move evaluation or chess explanations.
- Keep UI work responsive; engine analysis and sync work stay off the UI path.
- Prefer the current SQLite/rusqlite store until a measured bottleneck justifies a database migration.

Near-term direction: add a tactical scrutinizer on top of the existing game-review and mistake-tree pipeline. The learning scheduler migrated from SM-2 to FSRS in 2026-07; a future step is fitting FSRS parameters to the user's own `review_events` history.

---

## Features

### Opening Courses & Repertoire Builder
- Browse real course cards backed by `courses`, with progress derived from child named-line statuses
- Repertoires that predate course metadata are backfilled once at startup: every root-to-leaf path with a user move becomes a named line in the side's Uncategorized course (idempotent; skipped for sides that already have course lines)
- Open a course to see its chapters and named lines marked `Undiscovered`, `Learning`, `Learned`, `Mastered`, `Review Due`, or `Weak` (repeated recent failures or a bot-play deviation on a required move)
- Interactive 8×8 builder with two-click move entry, undo, reset, and White/Black selection
- Name and save lines into a selected course/chapter; an `Uncategorized <side> Repertoire / Main` chapter is created on demand when no target is chosen
- "Suggest from Last PGN" extracts the first 15 opening moves from the most recently imported game (SAN→UCI via shakmaty) and pre-loads them for editing
- Course list is grouped: **Continue** (the course you worked on most recently, pinned on top), **In progress** (started courses), **Not started** (A–Z). A course counts as started once any of its lines has been opened in Learn or Practice (`line_progress`); cards show a Started / Not started chip and "X/N lessons · Y/N practiced"
- Started courses sort Newest first by default; change it with the sort control on the Repertoire screen or Settings → Gameplay → Repertoire Order (Newest / Oldest / A–Z / Most Due). Persisted as `course_sort`; the last opened course is stored as `last_course_id`
- "Last activity" is the newest `line_progress.updated_at` of the course's lines. Shared move data (FSRS, review events) no longer decides started/recency, because move edges are shared across courses
- Course cards show an image, title, side chip, progress bar, and one line of meta (lines · due · last activity)
- Card image: a bot avatar matched automatically from the bot personas' preferred courses/openings, otherwise a mini-board of the course's signature position (longest shared move prefix of its lines, capped at 10 plies). Change it per course with "Change icon" in the course header (stored as `course_avatar:<course_id>`; "Auto" reverts)
- Line rows show a #number badge, title, move preview, and a colored status chip
- Lines titled "Line N: Unnamed Line" (or raw moves) are named on display from an offline opening-name table (`forge_core::opening_names`, ~275 Lichess-style names, longest SAN prefix match). If that adds nothing over the course name, the row shows "Line N · <last two moves>"; repeated generated names are told apart by their last moves. Display-only: titles in the database are never rewritten
- Shared `ActionButton` component (primary / secondary / warning / ghost) with SVG icons is used for buttons across the app

### Import Lines (PGN variations + Lichess studies)
- Paste multi-game PGN with nested variations — a recursive walker flattens every branch into normalized-FEN move edges
- Choose an existing course/chapter or leave the target at Uncategorized for PGN and Lichess study imports
- Imported game mainlines store ordered references to existing `repertoire_moves`; course metadata does not create a second chess graph
- Every imported variation edge is tagged with the repertoire side and remains available to the graph-based drill engine

### Explorer Adopt
- Browse the Lichess opening explorer from any board position
- "Adopt" a master/community move to graft it straight into your repertoire tree as a new edge

### FSRS Spaced Repetition Drills
- FSRS memory state (stability, difficulty, last review) lives on each **move edge** of the repertoire tree (one card per position→move), not per whole line, scheduled by `rs-fsrs` (long-term scheduler, deterministic)
- Ratings are automatic — no self-grading buttons: correct → Good, correct but hesitant (over the Hard threshold, 15 s by default) → Hard, wrong move → Again
- Again collapses stability so the edge returns soon and resets the rep count — a single wrong branch reschedules just that edge, not the entire line
- Daily queue shows only edges due today, sorted by due date; SM-2 state from older databases is converted at startup without changing any due date

### Color-Aware Drill Engine
- Black repertoire lines: engine auto-plays White's first move before waiting for your reply
- White repertoire lines: you move first as normal

### Learn / Practice / Drill
- **Learn** walks you through a line: the coach names and explains each move before you play it (highlight, plus an arrow if Show Hint Arrows is on). A wrong move isn't played; the coach explains why and shows the right move again. The lesson is complete only when you finish the line with every move right
- **Practice** unlocks after the lesson. No walk-through: a wrong move is played on the board with an explanation of why it's the wrong continuation, and **Try Again** puts it back. Miss the same move twice and the coach switches to lesson mode for that move until you play it. A line is marked Practiced after a run with no mistakes and no hints
- **Drill** plays every lesson-done line of the course in a random shuffle, or with **Weak spots** first: the lines you missed most recently in Practice or Drill (switching the order restarts the drill). Streak tracker: current streak (correct moves in a row; resets on a miss), best this round, and all-time best per course (`drill_records`). Drills don't count toward Practice
- A progress strip above the board shows one segment per move (correct / missed / opponent / current) and the run summary
- **Line reviews**: each practiced line is scheduled for review on a 1 → 3 → 7 → 14 → 30 → 60 → 120 day ladder. A clean Practice run when the line is due moves it up the ladder; a run with a mistake or hint brings it back tomorrow. Lines show "Review due" or "Review in N days", courses show "· N due", and **Review Due (N)** starts with the due lines. The completion card says when the next review is
- Smart Session (Review Due, Learn New, Mistakes) skips lines whose due moves an earlier line in the same session already covers, so lines that share an opening trunk don't drill the same moves over and over; skipped lines only fill spare slots
- In a Smart Session, a lesson finished with a mistake runs again before the session moves on; the next line comes once the lesson is done without a mistake
- Line status: New → Lesson done → Practiced → Review due. **Reset line**, **Reset progress** (course) and Settings → **Reset all learning progress** start lessons and practice over after a confirmation. Shared FSRS review data is kept

### Drill Screen UX
- Drill title, mode selector, progress info, and a Coach card that scales with the board size sit above the board (it grows to fit a long explanation instead of spilling over)
- With no line loaded, the coach recommends what to do next, with a button (or Space) to start it. Inside a course: a line due for review, then a lesson done but not yet practiced, then the next new lesson, then a line with recent mistakes. In the course list: the course with the most reviews due, else the one you were working on, else the started course closest to done
- Course cards and the course header show the full course name on its own rows, with the chips below it
- Off-repertoire moves are shown on the board and explained: the move isn't in your repertoire. FSRS still records the lapse once. A **Try Again** button puts the piece back
- Playing a different move that *is* in your repertoire (but not the line being practiced) is shown the same way, without a penalty
- When a line is finished: **Practice Again** or **Next Line**. While a line is loaded, **Restart** and **Skip** are always available
- Keyboard shortcuts: **Space/Enter** start, retry or continue (whatever the main button does), **H** hint, **R** restart, **N** or **→** next line, **F** flip the board, **1/2/3** Learn / Practice / Drill
- Optional evaluation bar beside the board (Settings → Show Evaluation Bar, on by default). The instant estimate is refined in the background by real Stockfish; the mock engine shows the estimate only
- Captured pieces and material balance are shown above and below the board
- Hints (Settings → Enable Coaching Hints, on by default) are progressive: idea → highlight the piece → the move. Settings → Show Hint Arrows (off by default) controls whether the final hint draws an arrow on the board

### Branch Quizzing
- At the first ply of a drill, all lines sharing the same start position are loaded
- Any of your repertoire responses is accepted as correct
- Branch count displayed in the UI

### Play vs Book Bot
- Play a full game against a bot that follows *your* prepared repertoire while both sides are in book, branching uniformly at random among your stored opponent replies
- When the position leaves your prep, a Stockfish `PlaySession` takes over at your chosen Elo (clamped to a 1320 floor) — the UI flips between "In book (your prep)" and "Out of book (Stockfish)"
- Deviating from a known position grades every expected my-move edge as a lapse (FSRS Again) and records the deviation; play continues so you can finish the game
- Threefold repetition and the 50-move rule end the game as a draw ("Draw by threefold repetition", "Draw by the 50-move rule"), here and in the Endgame Trainer; positions repeat only within the current run of reversible moves
- Resign or reach game-over to get a summary (plies in book, where you left book, deviations due for review — scheduled by FSRS); "Review This Game" hands the game to Game Review for full engine analysis

### Game Review & Tactical Scrutinizer
- "Analyze Game" button runs (or re-runs) engine analysis for any stored game — including synced Lichess/Chess.com games, which previously had no analysis path
- The Review screen shows live analysis status and an explicit warning when only the bundled mock engine is available (no real Stockfish found): evaluations are placeholders until `STOCKFISH_PATH` points at a real engine
- Import PGN (multi-line paste supported); Stockfish analyses every position in a background thread
- Centipawn loss per ply, Chess.com-style move classification (`Book` / `Brilliant` / `Best` / `Great` / `Excellent` / `Good` / `Miss` / `Mistake` / `Blunder`), plus persisted engine best move
- Deterministic `shakmaty`-based Tactical Scrutinizer labels non-book mistakes across 7 motifs (`back_rank_weakness`, `fork`, `skewer`, `pin`, `overloaded_defender`, `hanging_piece`, `missed_forcing_move`, or `unclear`) with short geometric coach notes naming exact pieces and squares
- Every motif the scrutinizer finds is stored (`positions.tactical_motifs`), so the coach card reads "Theme: Fork · also: hanging piece"; the coach quotes the same detector and adds pawn-structure notes (isolated, doubled, passed and backward pawns, pawn islands) when a move changes them
- Each analysis is recorded as a run (`analysis_runs`: engine name and UCI id, depth, MultiPV, movetime cap, ply counts). The selected game shows "engine · depth · date" under its title; plies the engine failed on are marked and their old results cleared instead of left stale
- Move timeline displays SAN notation, post-move board visualization (auto-flipped for Black), Best Continuation, and Tactical Motif / Coach Note
- Worst user eval drop (>= 60 cp) generates a corrective repertoire tree and attaches a named, drillable line under `Game Mistakes (White/Black)`

### Your own reviews
- Engine analysis and your review are tracked apart: a game is "In progress" once you open it and "Reviewed" when you have stepped onto each of your mistakes and reached the last move, finished the checklist, or pressed Mark reviewed (Reopen undoes it)
- The game list filters To review / Reviewed / All, with counts
- The review card's Checklist walks your Misses, Mistakes and Blunders and asks for a better move before showing it; the result (found first time, without a hint) is stored with the game
- A "What I learned" note per game; the Dashboard's "From your reviews" card lists recent notes and the mistake themes that repeat across reviewed games
- Finishing a review puts that game's own puzzles first in the Puzzle Trainer (tagged "From your game review"), making them from the game first if it was never scanned
- The coach card, hints and live lines sit right of the board; each move's rating badge sits on the piece that moved
- **Share**: copy the game's PGN, copy the FEN of the position on the board, or save the whole game as an animated GIF in your Downloads folder

### Mistake Trees
- Recurring blunders are grouped by the position they occur in, not treated as one-off errors
- Each mistake position becomes a corrective node in the repertoire tree so the fix is drilled like any other line

### Accuracy Scoring
- Chess.com formula: `103.1668 × e^(−0.04354 × ACPL) − 3.1669` clamped to [0, 100]
- Phase-aware breakdown uses one shared rule (`forge_core::phase`) across accuracy, clock stats, weakness insights, mistake patterns and puzzle tags: the opening ends once non-pawn material is 48 or less or six pieces have left the home ranks, and the endgame starts at 14 or less. Within a game the phase never goes backwards
- Per-game accuracy stored in DB for historical tracking

### Weakness Profiler
- Aggregates positions across all games to find ECO openings with highest average centipawn loss
- Detects recurring blunder move-number clusters
- Flags endgame weakness when endgame accuracy < 70%
- Dashboard shows top training priority

### Tactical Learning Loop
- Engine review finds the positions where the user's evaluation drops and persists the best move alongside tactical metadata on `positions`
- The deterministic `tactical.rs` scrutinizer labels motifs (`hanging_piece`, `fork`, `pin`, `skewer`, `overloaded_defender`, `back_rank_weakness`, `missed_forcing_move`, or `unclear`) using `shakmaty` geometry
- Tactical tags feed directly into Game Review notes, `Game Mistakes` drillable course lines, and the Dashboard's Weakness Focus banner
- Weakness aggregation uses deterministic counts/rates (motif frequency, clustered move-number mistakes, opening-phase ECO losses, endgame accuracy); `linfa` remains deferred until enough labeled positions exist to justify clustering

### Lichess Sync
- Streams up to 50 recent games via Lichess NDJSON API in a background thread
- Deduplication via the per-source `game_sync` ledger — already-synced games are skipped
- Status shown in UI; `LICHESS_API_KEY` / `LICHESS_USERNAME` loaded from `.env`

### Chess.com Sync
- Pulls your recent Chess.com monthly archives via the public API in a background thread
- Same `game_sync` dedup ledger keyed by source, so re-syncing only imports new games
- Uses `CHESSCOM_USERNAME` and a required `CHESSCOM_USER_AGENT` (Chess.com's API demands a contact User-Agent)

### Opening Tree (Master Games)
- BFS expansion of the Lichess master-games explorer up to configurable depth
- Minimum game threshold filters noise
- Nodes stored in `opening_tree` table with win/draw/loss counts

### Puzzle Training
- Dedicated Puzzle Trainer screen: interactive board, two-click move entry, per-move feedback against the stored solution line, and a "Show Solution" reveal (rendered as SAN)
- Puzzles are scheduled with FSRS: due reviews first, then new puzzles on your top weakness motif, then new puzzles closest to your level
- **Level** (Easiest / Easier / Normal / Harder / Hardest) aims new puzzles at your puzzle rating −600 / −300 / ±0 / +300 / +600, like Lichess; when nothing stored is close, the chip says "closest to your level"
- **Theme** picker lists every Lichess theme (tactics, named mates, mate-in-N, endgames, phase and length) with how many you have stored; a chosen theme restricts reviews and new puzzles alike. Level and theme are remembered between sessions
- **Fetch 50 … puzzles** pulls a batch for the chosen theme and level from `/api/puzzle/batch/{theme}` in one request (requires `LICHESS_API_KEY`; with a token Lichess only returns puzzles your account hasn't seen). The API returns the game PGN plus `initialPly`, so each FEN is derived by replaying the PGN with shakmaty
- Puzzle rating is Elo-style against the puzzle's rating (K 32 for the first 30 attempts, then 16): solving above your level gains more, missing an easy one costs more. The rating pill shows the last change and a session line counts solved/tried
- Theme names are shown in plain words ("Smothered mate", "Mate in 2"), and puzzles appear in the training log as "Fork puzzle", "Anastasia's mate puzzle", …
- Five built-in starter mate puzzles are seeded idempotently on launch so the trainer works before the first Lichess fetch
- Board auto-flips so the solver's side is at the bottom (Black-to-move puzzles render Black-down); Play vs Bot flips when you play Black — both screens have a manual "Flip Board" toggle
- A correct answer slower than the Hard threshold is graded Hard: 15 s for repertoire drills and 30 s for puzzles by default, adjustable from 5 to 120 s in Settings › Gameplay. Each graded drill and puzzle answer stores how long it took (`review_events.duration_ms`)
- Pass/fail is recorded once per puzzle to `training_events` (kind `puzzle`); the stored value is the updated puzzle rating, which feeds the dashboard's Training Rating stat
- Dashboard "Start Activity" routes the PuzzleRush recommendation to the Puzzle Trainer
- A timer and a try counter run on every puzzle; a wrong move stays on the board with a red cross until you press **Try again** (or Show Solution), and a solved puzzle shows a result card with a check on your last move
- Your move glides in first and the opponent's reply follows half a second later, so you see both
- Accuracy is counted per move: "2 of 3 moves right (67%)" on the result card; the stats line shows clean solves (no wrong move), move accuracy and average time
- Every finished puzzle is stored with its time, tries and right/wrong moves (`puzzle_solves`). A puzzle not solved on the first try goes on the missed list (`puzzle_misses`): it does not come back later in the same session (spaced repetition schedules it for another day), and **Retry missed puzzles** serves only those until you solve each one on the first try. Recording an attempt and refreshing the stats run off the UI thread, so the final or wrong move shows at once
- Dates in the trainer read MM/DD/YY

### Dashboard: Continue card & Training Log
- **Continue** picks up the line you worked on last and offers the right next step (Learn, Practice, Review or Drill) in one click
- **Recent Training Log** shows one readable row per finished run ("1.d4 · Practice", line title, coloured outcome such as Practiced, Review passed or Drill missed) instead of raw per-move events

### Player Stats
- Your ratings side by side: Chess.com (bullet, blitz, rapid, daily, puzzles, Puzzle Rush) and Lichess (bullet, blitz, rapid, classical, correspondence, puzzles, Storm) from the public profile APIs, next to Forge's own puzzle rating. They refresh when older than six hours or on **Refresh ratings**, and one point per day is kept (`platform_ratings`, `platform_rating_history`)
- Forge puzzle stats (clean solves, move accuracy, average and fastest solve, missed puzzles waiting), success by puzzle theme, game stats (score, accuracy by phase, mistakes per game, mistake rate) and endgame mastery
- **Your skills**: Opening recall, Tactics, Endgame technique, Level positions, Converting an advantage and Defending, each as a success rate with an 80% likely range (Beta posterior from a flat prior). Below 20 tries a skill reads "Not enough evidence" and says how many more are needed
- The Games tile notes "N of M games analysed below depth 12" when your analyses were run at different depths
- **Mistake patterns**: your mistakes from reviewed games are clustered with k-means (move number, material on the board, the eval before the move from your side, and the loss; k = 2–5 picked by silhouette score, fixed seed). Each group gets a plain name ("Blunders in the middlegame when you're ahead"), its most common tactic and piece, and a button that opens an example in Game Review. In a study on real data (259 mistakes), k-means was both better separated and more stable than a Gaussian mixture fitted with EM or than DBSCAN/HDBSCAN, which labelled most mistakes as noise
- **When you make mistakes**: a small CART decision tree (Gini, depth 3, at least 40 moves per leaf) trained on every reviewed move of yours, labelled by whether the engine called it a mistake, using move number, material on the board, material balance, the eval before the move, the piece moved and captures. Its leaves are shown as plain rules ("Once trades have started …: 1 move in 4 is a mistake"), with an AUC measured by cross-validation grouped by game so you can see how much to trust it. It needs 500 moves from 20 games with 50 mistakes

### Drills, Progress and Today's plan

- **Drills** page: Puzzle Rush (3 min, 5 min, Survival), Puzzle Streak, a Coordinates trainer and
  Visualization (recall a position, follow moves without the board). Personal bests are kept.
- **Progress** page: headline numbers for the range (puzzle rating and change, puzzles solved, game
  accuracy, score, repertoire recall, training time), a puzzle-rating line and a game-accuracy line
  with hover tooltips, accuracy by phase as bars, results, weekly repertoire recall, a training-time
  heatmap with streaks, and time-management insights from clock data.
- **Today's plan** on the Dashboard builds a 10/20/40-minute session (due lines, weak-theme puzzles,
  an endgame, a game to review) and ticks items off from what you actually did. Each candidate gets a
  priority from explicit proxies: how often the problem shows up in your games × how many pawns it costs
  × how much has been forgotten (FSRS retrievability) ÷ minutes per item. No activity takes more than 60%
  of the time, puzzles are always included, and every step shows a grey "why" line.

### Opening Insights

The repertoire gap finder asks the Lichess explorer what players at your rating play and lists the
replies your repertoire has no answer for, ranked by how often you will meet them. The page also shows
results by line from your games and master model games for any position.

### Puzzle sources

- `forge import-puzzle-db --file lichess_db_puzzle.csv.zst` (or the button on the Puzzle page) imports a
  balanced sample of the free Lichess puzzle database (CC0), 60,000 puzzles by default.
- "Make puzzles from my games" turns your blunders and missed wins into puzzles; the Puzzle page can
  filter by source (All, Lichess, My games).
- "Sync my Lichess puzzle history" imports your past Lichess puzzle attempts (token scope puzzle:read).

### Study import and course curation

- `forge import-study <id|url|file.pgn>` and `forge import-study-dir <dir>` import Lichess studies as
  courses (one chapter per study chapter); the Import page has a field for it.
- `forge curate-report` / `forge curate-apply [--dry-run|--undo]` fill lines that bulk repertoires have
  but the matching specific course lacks, and create courses for openings only found in bulk courses.

### Move notes, Play from here, tablebase endgames

Attach your own note to any repertoire move; play a bot game from any repertoire position; the Endgame
Trainer checks positions with 7 or fewer pieces against the Lichess tablebase.

The Endgame Trainer puts your coach on the other side of the board (player cards above and below),
with the coach card and hints to the right and an optional eval bar (the tablebase's exact "M5" when
it knows). Takeback undoes your last move. Each of your moves is scored against the tablebase (how
much longer than the fastest mate it makes it) for an accuracy figure, and every attempt is stored
(`endgame_attempts`). A drill counts as mastered only when you pass it without hints or takebacks;
passing with help is shown separately.

### Performance and optional GPU

Settings -> Performance detects CPU cores, RAM and GPUs and sets an engine thread budget (Light,
Balanced, Max, Custom; never more than cores - 1) shared by every running engine, plus Stockfish hash.
With Lc0 and Maia weights installed (see `docs/gpu.md`), Play vs Bot offers human-like neural
opponents (Maia 1100-1900) that run on the GPU when one is detected. In **Spar Weak** mode Maia reads its
own move probabilities and, among the moves it finds plausible (at least 5% and half of its top choice),
prefers the ones that lead toward positions where you have gone wrong before.

### Database Backups
- A snapshot of the database (`VACUUM INTO`) is taken once a day at startup, before every progress reset, and on demand from Settings → **Back up now**; Settings shows when the last one was made and opens the folder
- Files live in `backups/` next to the database (`forge-YYYYMMDD-HHMMSS-<label>.db`); the newest 7 daily, 10 manual and 10 pre-reset snapshots are kept

---

## Architecture

```
Grandmaster-Forge-Rust/
├── app/                  # Slint desktop app — main binary, all UI and callbacks
│   └── src/
│       ├── main.rs       # slint! macro, AppState, all on_* callback wiring
│       ├── tree.rs       # Repertoire position graph: position_key, edge insert/walk, course routing, grade_edge
│       ├── fsrs.rs       # FSRS adapter (rs-fsrs, automatic drill ratings)
│       ├── accuracy.rs   # Chess.com accuracy formula, phase breakdown
│       ├── weakness.rs   # WeaknessReport builder
│       └── scraper.rs    # Async BFS opening tree (no Mutex across .await)
├── db_manager/           # SQLite schema, all CRUD, migrations
├── engine_controller/    # Stockfish UCI process management, multi-PV analysis, play sessions
├── pgn_processor/        # PGN parser, SAN extractor, recursive variation walker, mistake classifier
├── lichess_client/       # Lichess REST v2: games (NDJSON), puzzles, explorer, studies
├── chesscom_client/      # Chess.com public API: monthly archive game import
└── mastery_ui/           # Training-mode routing and recommendation logic
```

**Tech stack**
| Concern | Library |
|---|---|
| GUI | Slint 1.6 |
| Chess logic | shakmaty 0.26 (FEN, SAN, UCI, position) |
| Database | rusqlite 0.31 (bundled SQLite) |
| HTTP / async | reqwest 0.12, tokio rt-multi-thread |
| NDJSON streaming | futures-util 0.3 |
| Environment | dotenvy 0.15 |

Planned learning upgrades:
- Fit FSRS parameters to the user's own `review_events` history (offline optimizer) once enough outcomes accumulate; default published parameters are used today.
- Zobrist hashes may be added as a cached/indexed position key if normalized-FEN lookups become a measured hot path; the semantic model remains "same position, same node."
- `linfa` may be added for weakness clustering after tactical labels are being collected consistently.

---

## Workspace Crates

| Crate | Role |
|---|---|
| `app` | Slint UI, AppState, all callback wiring |
| `db_manager` | SQLite schema, migrations, all CRUD methods |
| `engine_controller` | Stockfish UCI: spawn, analyze, parse scores |
| `pgn_processor` | PGN parse → `ParsedGame`, SAN move list, recursive variation walker, mistake detection |
| `lichess_client` | Games (NDJSON stream), puzzles, opening explorer, studies |
| `chesscom_client` | Chess.com public API: monthly archive game import |
| `mastery_ui` | `recommend_next_action()`, `UserSnapshot` training router |

---

## Database Schema

| Table | Purpose |
|---|---|
| `games` | Imported/synced games with accuracy columns |
| `positions` | Per-ply FEN, centipawn loss, mistake class |
| `repertoire_nodes` | Repertoire graph positions: normalized FEN + side (White/Black) |
| `repertoire_moves` | Move edges between nodes, each carrying shared due/reps plus FSRS memory state (stability/difficulty/last review) and is-my-move flag |
| `courses` | User-visible opening course metadata, side, source, tags, and thumbnail FEN |
| `course_chapters` | Ordered chapter metadata within a course |
| `course_lines` | Named course lines rooted at existing repertoire graph nodes |
| `course_line_moves` | Ordered references from named lines to existing `repertoire_moves`, including required-user-move flags |
| `opening_tree` | Master-game BFS tree nodes |
| `puzzles` | Puzzle positions with solution and difficulty |
| `training_events` | Log of every drill/puzzle/review outcome (legacy dashboard feed) |
| `line_progress` | Per-line Learn/Practice progress: lesson/practice completion times, run counts, last update (drives started courses, line status, trackers) |
| `drill_records` | Best drill streak per course |
| `review_events` | Normalized learning events: target type/id, rating, source, optional course/line/move context — shared shape for future FSRS, tactics, and endgames |
| `game_sync` | Per-source dedup ledger for synced game IDs (Lichess + Chess.com) |
| `analysis_runs` | One row per engine analysis of a game: engine, depth, MultiPV, movetime cap, timestamps, ply counts; `positions.analysis_run_id` links each ply to its latest run |
| `opening_lines` | *Legacy* — old repertoire lines; migrated into the tree (`repertoire_nodes`/`repertoire_moves`) on first startup, then retained as an empty legacy table (recreated empty each launch) and never written to again |

---

## Setup

```bash
# Prerequisites: Rust stable, and a real Stockfish for the Play-vs-Bot screen.
# Engine resolution order: STOCKFISH_PATH env var -> `stockfish` on PATH -> bundled mock engine.
# The mock engine is for development only; Play-vs-Bot needs a real Stockfish.

# Clone and build
git clone <repo>
cd Grandmaster-Forge-Rust
cargo build --release

# Create .env and fill in your local values
cp .env.example .env

# Run
cargo run --release -p app
```

### Install on Windows (Start menu + desktop shortcut)

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

Builds the release app and installs it for the current user in `%LOCALAPPDATA%\Programs\Grandmaster Forge`. The installer copies `.env` (so `FORGE_DB` keeps pointing at your database) and the `engines/` folder (Lc0 + Maia; use `-EnginesFrom <dir>` if they live elsewhere), then adds **Grandmaster Forge** to the Start menu and the desktop. Run it again after pulling updates; `-NoBuild` reuses the last build, and `-Uninstall` removes the app and shortcuts but leaves the database alone. The app icon lives in `app/assets/` (`forge.ico` is embedded in the .exe, `app_icon.png` is the window icon).

**Updates.** The exe records the commit and source folder it was built from. Settings → **Updates** shows the version and checks GitHub's `main` (also quietly shortly after startup; a sidebar chip appears when there is something new). **Update now** opens a window that waits for the app to close, fast-forwards `main` in the source folder, rebuilds, reinstalls and relaunches; it refuses to pull if the folder is on another branch or has uncommitted changes, and leaves the installed app untouched if anything fails. The Start menu entry **Update Grandmaster Forge** does the same, and `scripts\update.ps1 -NoPull` reinstalls whatever is checked out.

See [docs/ROADMAP.md](docs/ROADMAP.md) for what to build next.

---

## Environment

| Variable | Description |
|---|---|
| `LICHESS_API_KEY` | Personal Lichess API token (read:games scope) |
| `LICHESS_USERNAME` | Your Lichess username, used to sync your games/studies |
| `CHESSCOM_USERNAME` | Your Chess.com username, used to pull monthly archives |
| `CHESSCOM_USER_AGENT` | Contact User-Agent string required by the Chess.com public API (e.g. `Forge/1.0 you@example.com`) |
| `STOCKFISH_PATH` | Optional path to a Stockfish binary; otherwise the app tries `stockfish` on PATH |

---

## Tests

```bash
cargo test --workspace
# About 685 tests across the workspace: db_manager (incl. course metadata/batched progress, course last activity, FSRS stability mastery, review events, Weak lines, puzzle rating), app (tactical scrutinizer, fsrs, accuracy, weakness, tree, puzzles, drill next-line and captures), engine_controller, lichess_client (incl. NDJSON streaming, puzzle FEN derivation), chesscom_client, pgn_processor, mastery_ui, course_catalog, opening_names
```
