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

## Shipped on 2026-12-08

All five recommended features and the whole "worth doing after that" list are now in the app:
Opening Insights (repertoire gap finder, results by line, model games), puzzles from your own games,
the Progress page, Today's plan on the Dashboard, the Drills page (Puzzle Rush, Streak, Coordinates,
Visualization), personal move notes, Play from here, tablebase-checked endgames, time-management
insights, Lichess puzzle history sync, a 60,000-puzzle Lichess library import, Lichess study import,
course curation, and Performance settings (thread budget, hardware detection, optional Lc0/Maia GPU bots).

## Next candidates

- **Set-up-position chapters**: Lichess study chapters that start from a custom position ("From
  Position", 86 of 1,944 downloaded chapters, mostly endgame lessons such as Lucena/Philidor) are
  skipped by the study importer; route them into the Endgame Trainer or courses with a start FEN.
- **Report puzzle results to Lichess** (`POST /api/puzzle/batch/{angle}`), so the Lichess puzzle
  rating follows training done here.
- **Thin free study coverage**: Ruy Lopez, Trompowsky, Tarrasch and Petroff had no good free study.

## Housekeeping found along the way

- Dependabot rebases its open PRs whenever `main` changes, and each rebase runs the "PR Fast"
  workflow; turn Actions or Dependabot version updates off if no Actions minutes may be used.
- The updater builds from the source folder; keep that checkout on `main` and committed, or use
  `scripts/update.ps1 -NoPull` to install what is checked out.
