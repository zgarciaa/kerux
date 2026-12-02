//! Project tasks, run as `cargo xtask <task>`.

mod arch;

use std::process::ExitCode;

const USAGE: &str = "usage: cargo xtask <task>

tasks:
  arch-check   check the crate dependency rule of docs/ROADMAP.md";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("arch-check") if args.len() == 1 => arch::main(),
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
