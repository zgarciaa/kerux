//! Project tasks, run as `cargo xtask <task>`.

mod arch;
mod perf;
mod screenshot;

use xtask::server;

use std::process::ExitCode;

const USAGE: &str = "usage: cargo xtask <task>

tasks:
  arch-check     check the crate dependency rule of docs/ROADMAP.md
  perf-bench     measure the release build against the budget (--help)
  screenshot     capture the window in both themes and two scales (--help)
  bench-server   serve /hang, /json/<bytes> and /echo on 127.0.0.1 (--help)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("arch-check") if args.len() == 1 => arch::main(),
        Some("perf-bench") => perf::main(&args[1..]),
        Some("screenshot") => screenshot::main(&args[1..]),
        Some("bench-server") => {
            if args.get(1).is_some_and(|a| a == "-h" || a == "--help") {
                println!("usage: cargo xtask bench-server [--port <port>]");
                return ExitCode::SUCCESS;
            }
            server::main(&args[1..])
        }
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
