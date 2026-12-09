//! Source-build updater. The exe records the commit and source folder it was built
//! from (see build.rs). "Check for updates" fetches `origin/main` in that folder and
//! compares; "Update now" hands off to `scripts/update.ps1`, which waits for this
//! process to exit, pulls, rebuilds, reinstalls and relaunches. Nothing here touches
//! the source folder itself: the script refuses to pull over local changes.

use crate::*;
use std::path::{Path, PathBuf};
use std::process::Command;

const BUILD_COMMIT: &str = env!("FORGE_GIT_COMMIT");
const BUILD_DATE: &str = env!("FORGE_GIT_DATE");
const REPO_DIR: &str = env!("FORGE_REPO_DIR");

/// Result of comparing this build with `origin/main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdateCheck {
    UpToDate,
    Available { count: usize, subjects: Vec<String> },
    Unavailable(String),
}

/// "Version 0.1.0 · 364e212 (2026-12-08)".
pub(crate) fn version_label() -> String {
    let short: String = BUILD_COMMIT.chars().take(7).collect();
    match (short.is_empty(), BUILD_DATE.is_empty()) {
        (true, _) => format!("Version {}", env!("CARGO_PKG_VERSION")),
        (false, true) => format!("Version {} · {short}", env!("CARGO_PKG_VERSION")),
        (false, false) => format!(
            "Version {} · {short} ({BUILD_DATE})",
            env!("CARGO_PKG_VERSION")
        ),
    }
}

/// The source folder this exe was built from, if it is still a git checkout with the updater.
fn repo_dir() -> Option<PathBuf> {
    let p = PathBuf::from(REPO_DIR);
    (p.join(".git").exists() && p.join("scripts").join("update.ps1").is_file()).then_some(p)
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd
        .output()
        .map_err(|e| format!("git is not available: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Fetch `origin/main` and compare it with the commit this build came from.
pub(crate) fn check() -> UpdateCheck {
    if BUILD_COMMIT.is_empty() {
        return UpdateCheck::Unavailable("This build has no version information.".into());
    }
    let Some(repo) = repo_dir() else {
        return UpdateCheck::Unavailable(format!(
            "Updates need the source folder this app was built from ({REPO_DIR})."
        ));
    };
    if let Err(e) = git(&repo, &["fetch", "--quiet", "origin", "main"]) {
        return UpdateCheck::Unavailable(format!("Could not reach GitHub: {e}"));
    }
    let remote = match git(&repo, &["rev-parse", "origin/main"]) {
        Ok(r) => r,
        Err(e) => return UpdateCheck::Unavailable(e),
    };
    if remote == BUILD_COMMIT {
        return UpdateCheck::UpToDate;
    }
    let range = format!("{BUILD_COMMIT}..origin/main");
    let count = git(&repo, &["rev-list", "--count", &range])
        .ok()
        .and_then(|n| n.parse::<usize>().ok());
    match count {
        // This build already contains everything on main (it is ahead of it).
        Some(0) => UpdateCheck::UpToDate,
        Some(count) => {
            let subjects = git(&repo, &["log", "--format=%s", "-n", "3", &range])
                .map(|s| s.lines().map(str::to_string).collect())
                .unwrap_or_default();
            UpdateCheck::Available { count, subjects }
        }
        // The build commit is unknown to this checkout: main moved on regardless.
        None => UpdateCheck::Available {
            count: 0,
            subjects: Vec::new(),
        },
    }
}

/// (status text, update available).
pub(crate) fn status_text(c: &UpdateCheck) -> (String, bool) {
    match c {
        UpdateCheck::UpToDate => ("You're up to date.".into(), false),
        UpdateCheck::Unavailable(msg) => (msg.clone(), false),
        UpdateCheck::Available { count, subjects } => {
            let head = match count {
                0 => "An update is available".to_string(),
                1 => "1 update available".to_string(),
                n => format!("{n} updates available"),
            };
            if subjects.is_empty() {
                (format!("{head}."), true)
            } else {
                let more = if *count > subjects.len() { "; …" } else { "" };
                (format!("{head}: {}{more}", subjects.join("; ")), true)
            }
        }
    }
}

/// Start `scripts/update.ps1` in its own window; it waits for this process to exit.
fn launch_update() -> Result<(), String> {
    let repo = repo_dir().ok_or_else(|| format!("Source folder not found: {REPO_DIR}"))?;
    let script = repo.join("scripts").join("update.ps1");
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .args(["-WaitPid", &std::process::id().to_string(), "-Relaunch"])
        .current_dir(&repo);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE: show build progress
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start the updater: {e}"))
}

fn start_check(app_weak: slint::Weak<AppWindow>) {
    if let Some(app) = app_weak.upgrade() {
        if app.get_update_busy() {
            return;
        }
        app.set_update_busy(true);
    }
    std::thread::spawn(move || {
        let (text, available) = status_text(&check());
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = app_weak.upgrade() {
                app.set_update_busy(false);
                app.set_update_status(text.into());
                app.set_update_available(available);
            }
        });
    });
}

pub fn wire(app: &AppWindow, _ctx: &AppCtx) {
    app.set_app_version_label(version_label().into());
    {
        let app_weak = app.as_weak();
        app.on_check_for_updates(move || start_check(app_weak.clone()));
    }
    {
        let app_weak = app.as_weak();
        app.on_install_update(move || match launch_update() {
            Ok(()) => {
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                if let Some(app) = app_weak.upgrade() {
                    app.set_update_status(e.into());
                }
            }
        });
    }
    // Quiet check shortly after startup; the sidebar shows a chip if main moved on.
    let app_weak = app.as_weak();
    let _ = slint::Timer::single_shot(std::time::Duration::from_secs(8), move || {
        start_check(app_weak)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_texts() {
        assert_eq!(
            status_text(&UpdateCheck::UpToDate),
            ("You're up to date.".into(), false)
        );
        assert_eq!(
            status_text(&UpdateCheck::Available {
                count: 1,
                subjects: vec!["feat: x".into()]
            }),
            ("1 update available: feat: x".into(), true)
        );
        assert_eq!(
            status_text(&UpdateCheck::Available {
                count: 5,
                subjects: vec!["a".into(), "b".into(), "c".into()]
            }),
            ("5 updates available: a; b; c; …".into(), true)
        );
        assert_eq!(
            status_text(&UpdateCheck::Available {
                count: 0,
                subjects: vec![]
            }),
            ("An update is available.".into(), true)
        );
        assert_eq!(
            status_text(&UpdateCheck::Unavailable("offline".into())),
            ("offline".into(), false)
        );
    }

    #[test]
    fn version_label_names_the_build() {
        let v = version_label();
        assert!(
            v.starts_with(&format!("Version {}", env!("CARGO_PKG_VERSION"))),
            "{v}"
        );
    }
}
