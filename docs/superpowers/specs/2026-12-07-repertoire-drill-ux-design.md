# Repertoire Browser and Drill UX

Date: 2026-12-07
Branch: feat/repertoire-drill-ux

## Problem

- The course list was a flat list with no sense of what to study next. Users wanted recent work surfaced first and started courses separated from untouched ones.
- Course cards were text-only, so courses were hard to tell apart at a glance.
- Lines were often titled generically ("Line N: Unnamed Line" or raw moves), and several lines in one course looked identical.
- In the drill, the board, coaching text, and wrong-move handling were disconnected. Off-repertoire moves were not explained, and there was no clear way to repeat or advance after a line.
- Hints and the evaluation bar had no settings, so users could not tune how much help the drill gave.

## Decisions

Repertoire browser
- Course list grouped into Continue (most recently worked course, pinned), In progress (started), and Not started (A–Z).
- Started courses sort Newest first by default. Options: Newest, Oldest, A–Z, Most Due. Stored as `course_sort`; last opened course as `last_course_id`.
- "Last activity" is the newest drill `review_event` for the course, attributed by `course_id` or, when no course was selected, through the event's `line_id`. FSRS review times are not used because move edges are shared across courses.
- Course cards: image, title, side chip, progress bar, one meta line (lines · due · last activity).
- Card image: auto-matched bot avatar (from bot personas' preferred courses/openings), else a mini-board of the signature position (longest shared move prefix, capped at 10 plies). Per-course override via "Change icon" (`course_avatar:<course_id>`; "Auto" reverts).
- Line names: display-only naming from an offline opening-name table (`forge_core::opening_names`, ~275 names, longest SAN prefix). Duplicates are split by last moves. Database titles are not rewritten.
- Shared `ActionButton` (primary / secondary / warning / ghost) and SVG icons replace text arrows.

Drill
- Title, progress, and Coach guidance sit above the board.
- Off-repertoire moves are shown and explained; FSRS records one lapse. "Try Again" restores the piece. A different in-repertoire move gets the same display with no penalty.
- Line complete: Practice Again or Next Line. Restart and Skip are available while a line is loaded.
- Optional evaluation bar: instant estimate, refined by Stockfish in the background; mock engine shows the estimate only.
- Captured pieces and material balance above and below the board.
- Hints are progressive (idea → highlight piece → move). The final hint may draw an arrow.

## Data and Settings

| Key | Type | Default | Purpose |
|---|---|---|---|
| `course_sort` | app setting | Newest | Sort order for started courses (Newest, Oldest, A–Z, Most Due) |
| `last_course_id` | app setting | none | Course used for the Continue group |
| `course_avatar:<course_id>` | app setting | Auto | Per-course card image override |
| `show_drill_arrows` | app setting | off | Draw the final hint arrow on the drill board |
| `show_eval_bar` | app setting | on | Show the evaluation bar beside the drill board |
| `hints_enabled` | app setting | on | Enable progressive coaching hints |

Last activity is read from the existing `review_events` table. No schema change is required.

## Non-goals

- No rewriting of course, line, or chapter titles in the database. Naming is display-only.
- The opening-name table is offline and partial. Lines outside it keep their stored titles or the move-suffix fallback. Generated names drop an opening family the course title already names ("Alapin Variation" in an "Alapin Sicilian" course).
- No new evaluation depth or engine changes beyond refining the estimate in the background.
- No change to FSRS scheduling rules.

## Testing

Unit tests:
- `opening_names`: legality of table entries and longest-prefix matching.
- `course_catalog`: group ordering (Continue, In progress, Not started), sort modes, labels, generated line naming, and duplicate splitting by last moves.
- `db_manager`: `course_last_activity` attributes review events by `course_id` or `line_id`; shared-edge FSRS reviews are ignored.
- Drill: next-line advancement and capture/material calculation.

Manual UI check:
- Open the Repertoire screen with started and untouched courses. Confirm the grouping, sort control, card meta line, and icon override.
- Open a course with generic line titles. Confirm the named rows and the "Line N · <last two moves>" fallback.
- In the drill, play an off-repertoire move, confirm the explanation and Try Again, then finish a line and check Practice Again and Next Line.
- Toggle Show Evaluation Bar, Enable Coaching Hints, and Show Hint Arrows in Settings and confirm each takes effect.
