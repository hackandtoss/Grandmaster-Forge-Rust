fn main() {
    // Embed every `@image-url(...)` (the bundled SVG pieces) into the binary so
    // the app needs no runtime file or network access to draw the board.
    // slint-build emits `cargo:rerun-if-changed` for each .slint and image file
    // it resolves, so editing a piece SVG or any UI module triggers a rebuild.
    let config =
        slint_build::CompilerConfiguration::new().embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    if let Err(e) = slint_build::compile_with_config("ui/app.slint", config) {
        panic!("failed to compile Slint UI: {e}");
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
