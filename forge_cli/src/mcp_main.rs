fn main() {
    dotenvy::dotenv().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut db_path = std::env::var("FORGE_DB").unwrap_or_else(|_| "forge.db".to_string());
    let mut stockfish: Option<String> = None;

    let mut i = 0usize;
    while let Some(arg) = args.get(i) {
        match arg.as_str() {
            "--db" => {
                if let Some(v) = args.get(i + 1) {
                    db_path = v.clone();
                    i += 2;
                    continue;
                }
            }
            "--stockfish" => {
                if let Some(v) = args.get(i + 1) {
                    stockfish = Some(v.clone());
                    i += 2;
                    continue;
                }
            }
            "-h" | "--help" => {
                eprintln!(
                    "forge-mcp — Grandmaster Forge MCP stdio server\n\n\
                     Usage: forge-mcp [--db <PATH>] [--stockfish <PATH>]\n\n\
                     Speaks Model Context Protocol (JSON-RPC 2.0) over newline-delimited stdin/stdout."
                );
                return;
            }
            _ => {}
        }
        i += 1;
    }

    let mut service = match forge_core::service::ForgeService::open(&db_path, stockfish.as_deref())
    {
        Ok(s) => s,
        Err(e) => {
            eprintln!("forge-mcp: failed to open database '{db_path}': {e}");
            std::process::exit(1);
        }
    };

    if let Err(e) = forge_cli::mcp::serve_stdio(&mut service) {
        eprintln!("forge-mcp error: {e}");
        std::process::exit(1);
    }
}
