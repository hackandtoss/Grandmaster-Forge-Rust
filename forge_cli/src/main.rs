fn main() {
    dotenvy::dotenv().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(code) = forge_cli::cli::run(&args) {
        std::process::exit(code);
    }
}
