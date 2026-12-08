# Roadmap: what Grandmaster Forge is missing for studying, training and improving

Written 2026-12-08, after the learning loop (line reviews, weak-spots drill, Continue card,
training log, backups), puzzle levels/themes and the updater landed.

## Where the app stands

Strong already: course-based repertoire with Learn / Practice / Drill, spaced line reviews and
per-move FSRS, weak-spots drill, branch quizzing, PGN and Lichess-study import, master opening tree
with adopt-into-repertoire, human-like bots (book prep, rating-bracket openings, Maia, weakness
sparring), game review with accuracy, motif tagging and mistake trees, weakness profiler, Lichess
and Chess.com sync, FSRS puzzles with levels/themes and a real puzzle rating, an endgame trainer,
daily backups, and a source updater.

What is thin: the app mostly reacts to what you choose to do. It does not yet tell you where your
repertoire has holes, turn your own game mistakes into exercises outside the repertoire, show
whether you are improving over weeks, or train calculation and visualization directly.

## Recommended next five (best value for the effort)

| # | Feature | Why it matters | Builds on | Effort |
|---|---------|----------------|-----------|--------|
| 1 | **Repertoire gap finder** | Lists positions in your repertoire where a reply that opponents at your rating actually play (Lichess explorer frequency) has no prepared answer, sorted by how often you will meet it, with "Add from master tree" in one click. The biggest cause of "I left book on move 6". | `explorer_lichess` rating-bracket stats, repertoire graph, Explorer Adopt | Medium |
| 2 | **Puzzles from your own games** | Every analysed blunder or missed win in your synced games becomes a puzzle (position before the mistake, engine line as the solution, motif from the Scrutinizer as the theme) in the FSRS puzzle queue, so you re-solve your own errors until they stick. | Game review analysis, tactical motifs, puzzle scheduler (theme filter "From my games") | Low-medium |
| 3 | **Progress screen** | Trends over weeks: puzzle rating, game accuracy by phase, lines practiced vs due, review pass rate, blunders per game, time spent training; a streak and a weekly goal. Shows whether the training works and keeps motivation up. | `training_events`, `review_events`, accuracy, puzzle rating history | Medium |
| 4 | **Daily plan** | A time-boxed session ("20 minutes"): due line reviews first, then 10 puzzles on your weakest theme, one endgame drill, one game to review; one Start button that walks through it and ticks items off. Turns the Daily Training Focus into an actual routine. | Continue card, review-due queue, weakness profiler, puzzle theme filter, endgame trainer | Medium |
| 5 | **Timed puzzle modes + visualization** | Puzzle Rush (3/5 minutes) and Streak (one miss ends it) for pattern speed; a coordinates trainer; blindfold puzzles (pieces hidden after a few seconds) for calculation. Cheap now that the puzzle bank can be filled by theme and level. | Puzzle bank and board | Low |

## Worth doing after that

- **Model games per line**: master and your own games that reached a repertoire line's end
  position, playable on the board, so you learn the middlegame plans behind the moves.
- **Play out from the line's end**: one click from a finished line into a game against a bot of
  your rating from that position, to practise the plans rather than only the moves.
- **Personal move notes**: your own comment on any repertoire move, shown in Learn and Practice and
  kept through re-imports.
- **Tablebase-checked endgames**: verify endgame drills against the Lichess 7-piece tablebase so a
  drawn defence or a winning technique is judged perfectly, and add "hold the draw" drills.
- **Opening results by line**: win/draw/loss and average accuracy per repertoire line from your
  synced games, including where you or your opponent left book, so you know which lines to
  repair or drop.
- **Time management insights**: from clock data in synced games, where your time goes (opening vs
  critical moments) and how often you blunder under 30 seconds.
- **Lichess puzzle sync**: report solved puzzles back (`POST /api/puzzle/batch/{angle}`) so your
  Lichess puzzle rating and history stay in step.

## Housekeeping found along the way

- Dependabot rebases its open PRs whenever `main` changes, and each rebase runs the "PR Fast"
  workflow; turn Actions or Dependabot version updates off if no Actions minutes may be used.
- The updater builds from the source folder; keep that checkout on `main` and committed, or use
  `scripts/update.ps1 -NoPull` to install what is checked out.
