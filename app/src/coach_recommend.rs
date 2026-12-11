//! What the coach suggests on the Repertoire page when nothing is loaded: the line to play
//! next inside a course, or the course to open from the catalog.

/// One suggestion: the item to open (a line id or a course id), a short button label and
/// the coach's sentence.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Recommendation {
    pub id: String,
    pub label: String,
    pub text: String,
}

/// A line row of the selected course, as the course detail list shows it.
pub struct LineRow<'a> {
    pub id: &'a str,
    pub title: &'a str,
    /// `New` | `Lesson done` | `Practiced` | `Review due` (db_manager::line_status_label_on).
    pub status: &'a str,
}

/// The next line to play in a course, in this order: a line due for review (reviews keep
/// what is learned), a line whose lesson is done but not yet practiced (play it from
/// memory while it is fresh), the next new lesson, then a practiced line with recent
/// mistakes. `None` when every line is practiced and nothing is weak or due.
pub fn recommend_line(rows: &[LineRow<'_>], weak_ids: &[String]) -> Option<Recommendation> {
    let first = |status: &str| rows.iter().find(|r| r.status == status);
    let lessons_done = rows.iter().filter(|r| r.status != "New").count();
    let pick = |r: &LineRow<'_>, label: &str, text: String| Recommendation {
        id: r.id.to_string(),
        label: label.to_string(),
        text,
    };
    if let Some(r) = first("Review due") {
        return Some(pick(
            r,
            "Review it",
            format!(
                "{} is due for review. Playing it today keeps it in your memory.",
                r.title
            ),
        ));
    }
    if let Some(r) = first("Lesson done") {
        return Some(pick(
            r,
            "Practice it",
            format!(
                "You've done the lesson for {}. Practice it from memory while it's fresh.",
                r.title
            ),
        ));
    }
    if let Some(r) = first("New") {
        let text = if lessons_done == 0 {
            format!(
                "Start with {}, the first lesson. I'll walk you through every move.",
                r.title
            )
        } else {
            format!(
                "Next lesson: {}. I'll walk you through every move.",
                r.title
            )
        };
        return Some(pick(r, "Start lesson", text));
    }
    if let Some(r) = rows.iter().find(|r| weak_ids.iter().any(|w| w == r.id)) {
        return Some(pick(
            r,
            "Practice it",
            format!(
                "Every line is practiced. {} has had mistakes lately; play it again.",
                r.title
            ),
        ));
    }
    None
}

/// Text when every line of a course is practiced and nothing needs work.
pub const ALL_PRACTICED: &str =
    "Every line is practiced. Run a Drill to play them all from memory.";

/// A course card of the catalog.
#[derive(Clone, Copy)]
pub struct CourseRow<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub is_current: bool,
    pub review_due: u32,
    pub lessons_done: u32,
    pub line_total: u32,
}

/// The course to open next: the one with the most lines due for review, else the course
/// last worked on while it has lessons left, else the started course with the fewest
/// lessons left. `None` when no course is started.
pub fn recommend_course(rows: &[CourseRow<'_>]) -> Option<Recommendation> {
    let open = |c: &CourseRow<'_>, text: String| Recommendation {
        id: c.id.to_string(),
        label: "Open course".to_string(),
        text,
    };
    let left = |c: &CourseRow<'_>| c.line_total.saturating_sub(c.lessons_done);
    let lessons = |n: u32| if n == 1 { "lesson" } else { "lessons" };
    if let Some(c) = rows
        .iter()
        .filter(|c| c.review_due > 0)
        .max_by_key(|c| c.review_due)
    {
        let n = c.review_due;
        return Some(open(
            c,
            format!(
                "{} has {n} {} due for review. Start there.",
                c.name,
                if n == 1 { "line" } else { "lines" }
            ),
        ));
    }
    if let Some(c) = rows.iter().find(|c| c.is_current && left(c) > 0) {
        let n = left(c);
        return Some(open(
            c,
            format!(
                "Pick up {} where you left off: {n} {} to go.",
                c.name,
                lessons(n)
            ),
        ));
    }
    rows.iter()
        .filter(|c| c.lessons_done > 0 && left(c) > 0)
        .min_by_key(|c| left(c))
        .map(|c| {
            let n = left(c);
            open(
                c,
                format!("Keep going with {}: {n} {} to go.", c.name, lessons(n)),
            )
        })
}

/// Text when no course is started yet.
pub const NO_COURSE_STARTED: &str =
    "Pick a course to start, or press Learn New and I'll choose lines for you.";

#[cfg(test)]
mod tests {
    use super::*;

    fn line<'a>(id: &'a str, status: &'a str) -> LineRow<'a> {
        LineRow {
            id,
            title: id,
            status,
        }
    }

    #[test]
    fn a_due_review_comes_first_then_practice_then_a_new_lesson() {
        let rows = [
            line("a", "New"),
            line("b", "Lesson done"),
            line("c", "Review due"),
        ];
        assert_eq!(recommend_line(&rows, &[]).unwrap().id, "c");
        assert_eq!(recommend_line(&rows[..2], &[]).unwrap().id, "b");
        let r = recommend_line(&rows[..1], &[]).unwrap();
        assert_eq!((r.id.as_str(), r.label.as_str()), ("a", "Start lesson"));
        assert!(r.text.starts_with("Start with a, the first lesson"));
    }

    #[test]
    fn a_new_lesson_after_others_is_the_next_lesson() {
        let rows = [line("a", "Practiced"), line("b", "New")];
        let r = recommend_line(&rows, &[]).unwrap();
        assert_eq!(r.id, "b");
        assert!(r.text.starts_with("Next lesson: b."));
    }

    #[test]
    fn when_all_are_practiced_a_weak_line_is_suggested_or_nothing() {
        let rows = [line("a", "Practiced"), line("b", "Practiced")];
        assert_eq!(recommend_line(&rows, &["b".to_string()]).unwrap().id, "b");
        assert_eq!(recommend_line(&rows, &[]), None);
    }

    fn course<'a>(id: &'a str, cur: bool, due: u32, done: u32, total: u32) -> CourseRow<'a> {
        CourseRow {
            id,
            name: id,
            is_current: cur,
            review_due: due,
            lessons_done: done,
            line_total: total,
        }
    }

    #[test]
    fn course_with_most_reviews_due_then_the_current_one_then_the_closest_to_done() {
        let rows = [
            course("cur", true, 0, 2, 10),
            course("due1", false, 1, 5, 5),
            course("due3", false, 3, 5, 5),
            course("near", false, 0, 8, 9),
        ];
        assert_eq!(recommend_course(&rows).unwrap().id, "due3");
        assert_eq!(recommend_course(&[rows[0], rows[3]]).unwrap().id, "cur");
        let r = recommend_course(&[
            course("far", false, 0, 1, 9),
            course("near", false, 0, 8, 9),
        ])
        .unwrap();
        assert_eq!(r.id, "near");
        assert!(r.text.contains("1 lesson to go"));
        assert_eq!(recommend_course(&[course("x", false, 0, 0, 9)]), None);
    }
}
