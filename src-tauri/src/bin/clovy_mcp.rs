//! Keep the original stdio entry point unless an activity view was requested.
fn main() {
    #[cfg(any(unix, windows))]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let command = match args.first().map(String::as_str) {
            Some("--dir") => args.get(2),
            Some(arg) if arg.starts_with("--dir=") => args.get(1),
            _ => args.first(),
        };
        if command.is_some_and(|arg| arg == "activity") {
            std::process::exit(clovy_lib::mcp_server::report_cli::run(&args));
        }
    }
    std::process::exit(clovy_lib::mcp_server::stdio::run());
}
