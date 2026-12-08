# Learn / Practice / Drill modes, progress reset, UI polish — design

Date: 2026-12-07 · Branch: `feat/repertoire-drill-ux`

## Why

Line status used to come from the move-level FSRS data, which is shared by every course
that contains the same position. Opening one course therefore made most other courses look
"In progress". Progress is now tracked per line in `line_progress`, and training is split into
three modes with clear completion rules.

## Data (db_manager, done in the contract commit)

- `line_progress(line_id PK, lesson_done_at, practice_done_at, lesson_runs, practice_runs, updated_at)`
- `drill_records(course_id PK, best_streak, updated_at)`
- `SqliteStore` API: `touch_line_progress`, `record_line_run(line_id, LineRunKind::{Lesson,Practice}, clean, now)`,
  `line_progress`, `line_progress_for_course`, `course_learning_summaries`, `drillable_line_ids`,
  `reset_line_progress`, `reset_course_progress`, `reset_all_learning_progress`,
  `drill_best_streak`, `record_drill_streak`.
- `line_status_label(Option<&LineProgress>)` -> `"New" | "Lesson done" | "Practiced"`.
- Shared FSRS move data is never reset. Practice and Drill still grade FSRS as before (it feeds
  "Review Due"). Learn does not grade FSRS.

## Modes (repertoire_ctrl)

`drill-mode` is `learn | practice | drill`. Selecting a line picks the mode automatically:
Learn if its lesson is not done, otherwise Practice. `drill-practice-unlocked` = lesson done.
`set-drill-mode("practice")` is refused (stays in learn, with a coach message) while locked.

### Learn
- Walks the user through every move. Before each of the user's moves the coach card explains
  the move to play (`coach_move` explanation, SAN named), the from-square is highlighted and,
  if `show-drill-arrows` is on, the arrow is drawn. `drill-guided = true` throughout.
- Opponent moves are auto-played with a short note ("Opponent replies Nf6 — ...").
- A wrong move is not played: the piece stays, the coach says why that move is not the lesson
  move (`explain_deviation`) and shows the right one again. The run is marked as having a mistake.
- End of line: `record_line_run(Lesson, clean = no mistakes)`.
  - clean -> `drill-complete-kind = "lesson-clean"`, lesson done, practice unlocked. Card offers
    **Start Practice** (primary) and **Repeat Lesson**.
  - not clean -> `"lesson-retry"`: "Finish the lesson without a mistake to complete it", **Repeat Lesson**.
- `touch_line_progress` when a lesson or practice run starts (marks the course started).

### Practice
- Locked until the lesson is done. No walk-through: coach card only names the opponent's move.
- Hint button (if hints enabled) still gives the 3-level hint; using it makes the run not clean.
- Wrong move: the move **is played on the board** (not reset), the coach explains why it is the
  wrong continuation (`explain_deviation`), and **Try Again** restores the position (existing
  `drill-wrong-move` / `drill-retry` flow).
- Second wrong move on the same ply: after Try Again the coach switches to lesson phase for that
  move (`drill-guided = true`, highlight + explanation + arrow if enabled) until the right move is
  played; then guidance turns off for the next move.
- End of line: `record_line_run(Practice, clean = no mistakes and no hints)`.
  `"practice-clean"` (Practiced) offers **Practice Again** / **Next Line**; `"practice-retry"` says
  "Complete it without a mistake to mark it practiced" and offers **Practice Again** / **Next Line**.

### Drill
- `start-course-drill()`: every lesson-done line of the selected course (`drillable_line_ids`),
  randomly shuffled, played back to back. `drill-queue-label` = "Line i of n".
- No walk-through. Wrong move: played on the board, explanation, **Try Again**; streak resets to 0.
- Streak = correct moves in a row. `drill-streak` (current), `drill-streak-round-best` (this
  round), `drill-streak-best` (all-time per course, `record_drill_streak`). Streaks do not reset
  between lines of the same round.
- Drill never calls `record_line_run`; drills don't count toward practice.
- End of queue: `"drill-done"` card with round best / best and **Drill Again**.
- Empty pool: coach message "Finish at least one lesson in this course to unlock Drill."

### Progress bar above the board
`drill-ply-marks` has one entry per ply of the current line: 0 pending, 1 correct (user move
right first time), 2 missed (user move needed a retry/guidance), 3 opponent move played,
4 current ply. `drill-progress-label` e.g. "Learn · Move 3 of 7 · 1 mistake",
"Practice · Move 5 of 7 · clean", "Drill · Line 2 of 9 · Move 4 of 6".

## Course catalog (course_catalog / course_ctrl / dashboard_ctrl)

- **Started** = the course has at least one `line_progress` row (`summary.touched > 0`).
  Last activity = `summary.last_activity`. FSRS / review_events no longer decide "started".
- Groups: CONTINUE (current), IN PROGRESS (other started), NOT STARTED. A started card shows a
  "Started" chip and the trackers; not-started cards show "Not started".
- Card tracker: `lessons_done / line_total` lessons, `practiced / line_total` practiced
  (OpeningLineEntry `lessons_done`, `practiced`, `line_total`).
- Course detail rows: `status` = `line_status_label` (New / Lesson done / Practiced).
- Selected course header: `selected-course-lessons-done`, `-practiced`, `-line-total`,
  `-drillable`; `selected-course-progress` text "3/15 lessons · 1/15 practiced".
- Resets (all ask for confirmation in the UI first):
  - `reset-line-progress(line_id)` — line row menu / drill header "Reset line".
  - `reset-course-progress(course_id)` — course header "Reset progress".
  - `reset-all-progress()` — Settings → Training → "Reset all learning progress".
  After a reset the catalog, detail rows, trackers and (if the reset line is loaded) the drill
  state are refreshed; a loaded line goes back to Learn.

## UI (repertoire_page.slint / repertoire_widgets.slint)

- Mode selector (segmented control: Learn · Practice · Drill) at the top of the drill column.
  Practice shows a lock icon and is disabled until `drill-practice-unlocked`. Drill shows the
  pool size (`selected-course-drillable`) and is disabled when 0.
- Progress bar strip directly above the board, width = board width: one segment per ply
  colored by `drill-ply-marks` (pending #3f3f46, correct #22c55e, missed #f59e0b, opponent
  #52525b, current #8b5cf6) plus `drill-progress-label`.
- Drill mode: streak tracker chips "Streak 4 · Round best 9 · Best 12" above the board.
- Coach card: bigger and scales with the board: width = board width, avatar and font sizes
  derived from `board-max-size` (e.g. font = clamp(board/34, 13px, 18px), avatar = board/9).
  Guided state (`drill-guided`) shows a "Lesson" badge.
- Completion card variants per `drill-complete-kind` (see Modes).
- Reset buttons with a confirm overlay ("Reset progress for this line? This can't be undone.").
- Mini-board pieces on course cards are drawn larger (card board ~76px, pieces fill each square).
- Every screen uses `ActionButton` (widgets.slint) with primary / secondary / warning / ghost
  variants instead of ad-hoc rectangles+TouchArea buttons.
