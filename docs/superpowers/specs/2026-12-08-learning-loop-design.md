# Learning loop: line reviews, weak spots, readable log, Continue, shortcuts, backups

Date: 2026-12-08. Branch: `feat/learning-loop`. Builds on the Learn / Practice / Drill design
(2026-12-07). Nothing is pushed; no GitHub Actions.

## Goals

1. **Practice feeds Review.** A practiced line comes back for review on a schedule
   (1, 3, 7, 14, 30, 60, 120 days). Rows show "Review due" / "Review in 3 days".
   Review Due sessions put due lines first.
2. **Readable Training Log and a Continue card** on the Dashboard.
3. **Keyboard shortcuts** on the Repertoire drill screen.
4. **Drill: Weak spots** order: lines with Practice/Drill mistakes, weakest first.
5. **Automatic backups**: daily on startup, before every reset, and on demand.

## Contract (already on `feat/learning-loop`; do not change signatures)

### Database (`db_manager`)

`line_progress` gains `review_due_at` (YYYY-MM-DD), `review_interval_days`, `review_passes`,
`mistakes_total`, `last_mistakes` (migrated with ALTER TABLE). `LineProgress` has the same
fields plus `review_due_in_days(today)` and `review_due(today)`.

| API | Meaning |
|---|---|
| `record_line_mistakes(line, mistakes, now)` | After every finished **Practice or Drill** run (not Learn). |
| `schedule_line_review(line, clean, today)` | After every **Practice** run, after `record_line_run`. No-op until practiced. Clean + due (or unscheduled) moves up the ladder; clean but early keeps it; not clean resets to 1 day. |
| `due_review_line_ids(course?, today)` | Due practiced lines, oldest due first. Already merged into `get_smart_session_lines("review_due")` (due lines come first). |
| `course_review_due_counts(today)` | course id -> due line count. |
| `weak_line_ids(course)` | Lesson-done lines with mistakes, weakest first. |
| `last_active_line()` | `ActiveLineRef { course_id, course_title, line_id, line_title, progress }`. |
| `recent_training_log(limit)` | `TrainingLogRow`s, newest first, with line/course titles for `line_run` events. Per-move `repertoire_drill` rows are excluded. |
| `backup_to(path)` | `VACUUM INTO` a new file. |
| `line_status_label_on(p, today)` | "New" / "Lesson done" / "Practiced" / "Review due". |
| `line_review_text(p, today)` | "Review due" / "Review tomorrow" / "Review in N days" / "". |
| `LINE_RUN_EVENT` = `"line_run"`, `line_run_outcome(mode, clean, review)` | One training event per finished run, target = line id. Outcomes: Lesson complete, Lesson retry, Practiced, Practice retry, Review passed, Review missed, Drill clean, Drill missed. |

Dates: `today` is `forge_core::tree::local_now_str()` (YYYY-MM-DD); timestamps are
`tree::utc_timestamp_str()`.

### UI properties (`app.slint`, bound into the pages)

- `OpeningLineEntry.review_due: int`; `CourseDetailEntry.review: string` (status may now be "Review due").
- `HistoryEntry` gains `title`, `detail`, `tone` (good | bad | neutral).
- `selected-course-review-due: int`, `selected-course-weak: int`.
- `drill-order: string` ("shuffle" | "weak"), read by the controller in `start-course-drill`.
- `drill-next-review: string` ("Next review in 3 days" or "").
- Dashboard: `continue-visible`, `continue-title`, `continue-detail`, `continue-action`, callback `continue-last-line()`.
- Settings: `last-backup-label`, callbacks `backup-now()`, `open-backups-folder()`.
- `app/src/backup.rs`: `backup_dir(db_path)`, `snapshot_before_reset(db, db_path, label)`, `wire(app, ctx)` (stubs).

### Keyboard shortcuts (done in `app.slint`)

Repertoire screen: Space/Enter = Try Again, Start Practice, Next Line, Practice/Drill Again or
Start (whichever applies); H = hint (Practice/Drill); R = restart; N or Right = next line;
F = flip; 1 / 2 / 3 = Learn / Practice / Drill.

## Workers and file ownership (touch only your files)

| Worker | Files |
|---|---|
| rctl (Claude) | `app/src/repertoire_ctrl.rs`, `app/src/state.rs`, `app/src/util.rs` |
| rui (Claude) | `app/ui/repertoire_page.slint`, `app/ui/repertoire_widgets.slint`, new icons under `app/ui/icons/` |
| catalog (DSH Luna) | `app/src/course_catalog.rs`, `app/src/course_ctrl.rs` |
| dash (DSH Flash) | `app/src/dashboard_ctrl.rs`, `app/ui/dashboard_page.slint` |
| backup (DSH Flash) | `app/src/backup.rs`, `app/ui/settings_modal.slint` |

### rctl
- In `finish_line` (Practice): after `record_line_run`, call `schedule_line_review(line, clean, today)`
  and `record_line_mistakes(line, run_mistakes, now)`. Remember at line load whether the line's
  review was due (`run_was_review` in state) so the outcome can say Review passed / missed.
- Drill: when each drill line finishes, `record_line_mistakes(line, mistakes on that line, now)`.
  Drill still never calls `record_line_run`.
- Every finished run (Learn, Practice, each Drill line) inserts one training event:
  kind `LINE_RUN_EVENT`, target = line id, outcome = `line_run_outcome(...)`,
  score_delta 10 when clean else 0. Keep the existing per-move `repertoire_drill` events.
- Set `drill-next-review` after a Practice run ("Next review tomorrow" / "Next review in N days";
  from the returned `LineProgress`), clear it when a line loads or the mode changes. On a review,
  the completion message says "Review passed" or "Review missed — it comes back tomorrow."
- `start_course_drill`: `drill-order == "weak"` uses `weak_line_ids(course)` in that order (no
  shuffle); if empty, show "No weak spots yet — lines you miss in Practice or Drill show up here."
  and stay put. "shuffle" keeps today's behaviour.
- Review Due sessions: a due practiced line loads in Practice mode.
- Unit-test pure helpers.

### rui
- `LineStatusChip`: "Review due" in amber. Line rows show `entry.review` as small grey text when not empty.
- Course header tracker: append " · N due" when `selected-course-review-due > 0`; the Review Due
  button reads "Review Due (N)" when N > 0.
- `CourseCard`: a small "N due" chip when `review_due > 0`.
- Drill mode: an order switch "Shuffle | Weak spots (N)" bound to `drill-order`; Weak spots is
  disabled when `selected-course-weak == 0`.
- Completion card: show `drill-next-review` under the message when not empty (keep the fixed height).
- A one-line shortcut hint under the action bar: "Space start/next · H hint · R restart · N next · F flip · 1 2 3 modes".
- No layout jumps: keep fixed-height rows.

### catalog
- `detail_entries`: status = `line_status_label_on`, review = `line_review_text` (today = local date).
- `OpeningLineEntry.review_due` from `course_review_due_counts(today)` (query once per refresh).
- Set `selected-course-review-due` and `selected-course-weak` (`weak_line_ids(course).len()`)
  wherever `selected-course-lessons-done` is set.
- Reset handlers (line, course, all): call `crate::backup::snapshot_before_reset(&st.db, &db_path, label)`
  first with label reset-line / reset-course / reset-all; on Err log and continue. Status text
  adds " (backup saved)" when it worked.
- Tests for the status/review mapping.

### dash
- Training log from `recent_training_log(50)`. Pure `format_log_entry(&TrainingLogRow) -> (title, detail, tone)`
  with unit tests. `line_run`: title = line title (or "Deleted line"), detail = "{course} · {Lesson|Practice|Review|Drill}",
  tone good for Lesson complete / Practiced / Review passed / Drill clean, bad for retry / missed.
  Other kinds: readable kind names; targets like "d4 d2d4" show only the SAN.
- Log rows show title, detail, date, outcome coloured by tone, and the score delta.
- Continue card from `last_active_line()`: title = line title; detail = "{course} · {status}"
  (`line_status_label_on`); action = Start Lesson (lesson not done), Review (review due),
  Practice (not practiced), else Drill. Primary `ActionButton`, near the top of the Dashboard.
- `continue-last-line` handler: re-query, **drop the state lock**, then `invoke_select_screen("repertoire")`,
  `invoke_select_course(course)`, `invoke_select_repertoire_line(line)`, `invoke_set_drill_mode(learn|practice|drill)`.

### backup
- `snapshot_before_reset`: create `backup_dir`, write `forge-YYYYMMDD-HHMMSS-<label>.db` via `backup_to`.
- `wire`: on startup make one `daily` backup per day in a background thread with its own
  `SqliteStore::new(db_path)`; update `last-backup-label` through `slint::invoke_from_event_loop`.
- Prune: keep the newest 7 `daily`, 10 `manual`, 10 reset snapshots; never touch other files.
- `backup-now` (label manual), `open-backups-folder` (explorer on Windows, open/xdg-open elsewhere).
- `last-backup-label`: "Last backup: YYYY-MM-DD HH:MM · N kept" or "No backups yet".
- Settings: a Backups row next to "Reset all learning progress" with the label, "Back up now"
  (secondary) and "Open folder" (ghost). The reset-all confirm text adds "A backup is saved first."
- Unit tests for naming and pruning in a temp dir.

## Rules for every worker
- Work only in your worktree and only on your files. Commit to your branch. Never push, never open a PR, never use `gh`.
- Build with `CARGO_TARGET_DIR=D:/Grandmaster-Forge-Rust/target`; `cargo test -p app` and
  `cargo clippy -p app` must be clean before you commit.
