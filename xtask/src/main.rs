//! Project tasks, run as `cargo xtask <task>`.

use std::process::ExitCode;

const USAGE: &str = "usage: cargo xtask <task>

tasks: none yet";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
