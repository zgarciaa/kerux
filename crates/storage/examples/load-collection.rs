//! Times `FolderStorage::open` for `perf-bench --scenario load-collection`
//! (Phase 1, milestone 5): `load-collection <dir> [runs]` loads the
//! collection once to warm the OS file cache, then `runs` times (default
//! 10), and prints one `load_ms=<ms>` line per timed run after a
//! `requests=<n> errors=<n> warnings=<n>` line. Exits 1 if it cannot open
//! the collection.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use kerux_core::Storage;
use kerux_storage::FolderStorage;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(dir) = args.next().map(PathBuf::from) else {
        eprintln!("usage: load-collection <dir> [runs]");
        return ExitCode::from(2);
    };
    let runs: usize = match args.next().map(|n| n.to_string_lossy().parse()) {
        None => 10,
        Some(Ok(n)) if n > 0 => n,
        Some(_) => {
            eprintln!("runs must be a positive number");
            return ExitCode::from(2);
        }
    };
    let collection = match FolderStorage.open(&dir) {
        Ok(collection) => collection,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "requests={} errors={} warnings={}",
        collection.requests().len(),
        collection.errors().len(),
        collection.warnings.len()
    );
    drop(collection);
    for _ in 0..runs {
        let start = Instant::now();
        let collection = FolderStorage.open(&dir);
        let elapsed = start.elapsed();
        if let Err(err) = collection {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
        println!("load_ms={:.3}", elapsed.as_secs_f64() * 1000.0);
    }
    ExitCode::SUCCESS
}
