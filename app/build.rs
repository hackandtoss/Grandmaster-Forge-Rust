fn main() {
    // Embed every `@image-url(...)` (the bundled SVG pieces) into the binary so
    // the app needs no runtime file or network access to draw the board.
    // slint-build emits `cargo:rerun-if-changed` for each .slint and image file
    // it resolves, so editing a piece SVG or any UI module triggers a rebuild.
    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    if let Err(e) = slint_build::compile_with_config("ui/app.slint", config) {
        panic!("failed to compile Slint UI: {e}");
    }

    // Updater: remember which commit and source folder this build came from.
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let git = |args: &[&str]| -> String {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    println!(
        "cargo:rustc-env=FORGE_GIT_COMMIT={}",
        git(&["rev-parse", "HEAD"])
    );
    println!(
        "cargo:rustc-env=FORGE_GIT_DATE={}",
        git(&["log", "-1", "--format=%cs"])
    );
    println!("cargo:rustc-env=FORGE_REPO_DIR={}", repo.display());
    // The reflog changes on every commit, checkout, merge and pull.
    let reflog = repo.join(".git").join("logs").join("HEAD");
    if reflog.exists() {
        println!("cargo:rerun-if-changed={}", reflog.display());
    }

    // Windows: give the .exe its icon and name (Explorer, taskbar, shortcuts).
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/forge.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/forge.ico")
            .set("ProductName", "Grandmaster Forge")
            .set("FileDescription", "Grandmaster Forge");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the Windows icon: {e}");
        }
    }
}
