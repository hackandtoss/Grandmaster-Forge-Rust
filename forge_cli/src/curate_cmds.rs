//! CLI commands for text repair, course curation and study import.

use forge_core::service::ForgeService;
use forge_core::{curate, study_import, textfix};
use std::path::Path;

const VALUE_FLAGS: &[&str] = &["--side", "--title", "--index", "--pgn-dir", "--out"];

fn flag_values(args: &[String], flag: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if a == flag {
            if let Some(v) = args.get(i + 1) {
                out.push(v.clone());
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    flag_values(args, flag).into_iter().next()
}

fn first_positional(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if VALUE_FLAGS.contains(&a.as_str()) {
            i += 2;
        } else if a.starts_with("--") {
            i += 1;
        } else {
            return Some(a.as_str());
        }
    }
    None
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn json<T: serde::Serialize>(v: &T) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(v).map_err(|e| e.to_string())?
    );
    Ok(())
}

/// Returns `None` when `cmd` is not one of ours.
pub fn dispatch(
    svc: &mut ForgeService,
    as_json: bool,
    cmd: &str,
    sub: &[String],
) -> Option<Result<(), String>> {
    Some(match cmd {
        "repair-text" => repair_text(svc, as_json, sub),
        "curate-report" => curate_report(svc, sub),
        "curate-apply" => curate_apply(svc, as_json, sub),
        "import-study" => import_study(svc, as_json, sub),
        "import-study-dir" => import_study_dir(svc, as_json, sub),
        _ => return None,
    })
}

fn repair_text(svc: &mut ForgeService, as_json: bool, sub: &[String]) -> Result<(), String> {
    let mut sources = textfix::SourceTexts::default();
    let mut files = 0;
    for dir in flag_values(sub, "--pgn-dir") {
        files += sources.collect_dir(Path::new(&dir))?;
    }
    let dry = has_flag(sub, "--dry-run");
    let report = textfix::repair_database_text(&mut svc.db, &sources, dry)?;
    if as_json {
        return json(&serde_json::json!({
            "dry_run": dry,
            "source_files": files,
            "scanned": report.scanned,
            "changed": report.changed,
            "total_changed": report.total(),
        }));
    }
    println!(
        "{} {} value(s) of {} scanned ({} source PGN file(s) read).",
        if dry { "Would fix" } else { "Fixed" },
        report.total(),
        report.scanned,
        files
    );
    for (col, n) in &report.changed {
        println!("  {col}: {n}");
    }
    for (col, id, before, after) in &report.samples {
        println!("  [{col}] {id}: {before} -> {after}");
    }
    Ok(())
}

fn curate_report(svc: &mut ForgeService, sub: &[String]) -> Result<(), String> {
    let plan = curate::plan_from_db(&svc.db)?;
    let applied = curate::AppliedSummary::load(&svc.db)?;
    let md = curate::render_report(&plan, &applied);
    let out = flag_value(sub, "--out")
        .unwrap_or_else(|| "docs/content/course-reconciliation.md".to_string());
    let path = Path::new(&out);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create '{}': {e}", parent.display()))?;
    }
    std::fs::write(path, md).map_err(|e| format!("cannot write '{out}': {e}"))?;
    let gap: usize = plan.gaps.values().map(Vec::len).sum();
    println!(
        "Wrote {out}: {} families, {} missing lines in {} target courses, {} bulk-only groups, {} duplicates.",
        plan.families.len(),
        gap,
        plan.gaps.keys().map(|(t, _)| *t).collect::<std::collections::HashSet<_>>().len(),
        plan.new_courses.len(),
        plan.duplicates.len()
    );
    Ok(())
}

fn curate_apply(svc: &mut ForgeService, as_json: bool, sub: &[String]) -> Result<(), String> {
    if has_flag(sub, "--undo") {
        let r = curate::undo_curation(&mut svc.db)?;
        println!(
            "Undone: {} line(s), {} chapter(s), {} course(s) removed; {} tag(s) restored.",
            r.lines, r.chapters, r.courses, r.tags_restored
        );
        return Ok(());
    }
    let plan = curate::plan_from_db(&svc.db)?;
    if has_flag(sub, "--dry-run") {
        let gap: usize = plan.gaps.values().map(Vec::len).sum();
        let new_lines: usize = plan.new_courses.iter().map(|c| c.lines.len()).sum();
        println!("Dry run (nothing written):");
        println!(
            "  {gap} line(s) would be added to specific courses in {} chapter(s)",
            plan.gaps.len()
        );
        for ((t, b), lines) in &plan.gaps {
            println!(
                "    + {:3} -> {} (from {})",
                lines.len(),
                plan.data.courses[*t].title,
                plan.data.courses[*b].title
            );
        }
        println!(
            "  {} new course(s) with {new_lines} line(s)",
            plan.new_courses.len()
        );
        for nc in &plan.new_courses {
            println!("    + {:3} -> {}", nc.lines.len(), nc.title);
        }
        println!(
            "  {} duplicate course(s) would be tagged",
            plan.duplicates.len()
        );
        for d in &plan.duplicates {
            println!(
                "    ~ {} ({} lines) duplicates {}",
                plan.data.courses[d.small].title,
                plan.data.courses[d.small].lines.len(),
                plan.data.courses[d.large].title
            );
        }
        return Ok(());
    }
    let r = curate::apply_plan(&mut svc.db, &plan)?;
    if as_json {
        return json(&serde_json::json!({
            "filled": r.filled,
            "new_courses": r.new_courses,
            "duplicates_tagged": r.duplicates_tagged,
            "lines_added": r.lines_added(),
            "lines_already_present": r.lines_already_present,
        }));
    }
    println!("Applied curation: {} line(s) added.", r.lines_added());
    for (id, title, lines, chapters) in &r.filled {
        println!("  filled {title} ({id}): +{lines} line(s), +{chapters} chapter(s)");
    }
    for (id, title, lines) in &r.new_courses {
        println!("  new course {title} ({id}): {lines} line(s)");
    }
    for (small, large) in &r.duplicates_tagged {
        println!("  tagged duplicate: {small} (of {large})");
    }
    if r.lines_already_present > 0 {
        println!(
            "  {} line(s) were already present.",
            r.lines_already_present
        );
    }
    Ok(())
}

fn print_study(r: &study_import::StudyImportResult) {
    println!(
        "{} ({}): {} chapter(s), {} line(s) ({} new), {} new move edge(s) -> course {}",
        r.title, r.side, r.chapters, r.lines, r.new_lines, r.new_edges, r.course_id
    );
    if r.removed_chapters + r.removed_lines > 0 {
        println!(
            "  removed {} chapter(s) and {} line(s) no longer in the study",
            r.removed_chapters, r.removed_lines
        );
    }
    for s in &r.skipped {
        println!("  skipped: {s}");
    }
}

fn import_study(svc: &mut ForgeService, as_json: bool, sub: &[String]) -> Result<(), String> {
    let input = first_positional(sub).ok_or(
        "usage: forge import-study <study id|url|file.pgn> [--side White|Black|auto] [--title T]",
    )?;
    let side = flag_value(sub, "--side").unwrap_or_else(|| "auto".to_string());
    let title = flag_value(sub, "--title");
    let r = study_import::import_study_input(&mut svc.db, input, &side, title.as_deref())?;
    if as_json {
        json(&r)
    } else {
        print_study(&r);
        Ok(())
    }
}

fn import_study_dir(svc: &mut ForgeService, as_json: bool, sub: &[String]) -> Result<(), String> {
    let dir =
        first_positional(sub).ok_or("usage: forge import-study-dir <dir> [--index file.json]")?;
    let mut index = Vec::new();
    for path in flag_values(sub, "--index") {
        index.extend(study_import::read_study_index(Path::new(&path))?);
    }
    let results = study_import::import_study_dir(&mut svc.db, Path::new(dir), &index)?;
    let mut failed = 0;
    for (file, res) in &results {
        match res {
            Ok(r) if !as_json => {
                print!("{file}: ");
                print_study(r);
            }
            Ok(_) => {}
            Err(e) => {
                failed += 1;
                eprintln!("{file}: FAILED: {e}");
            }
        }
    }
    if as_json {
        let rows: Vec<_> = results
            .iter()
            .map(|(f, r)| match r {
                Ok(r) => serde_json::json!({"file": f, "result": r}),
                Err(e) => serde_json::json!({"file": f, "error": e}),
            })
            .collect();
        json(&rows)?;
    }
    println!("{} file(s) processed, {failed} failed.", results.len());
    Ok(())
}
