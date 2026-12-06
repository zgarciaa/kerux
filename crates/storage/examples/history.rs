//! Times the SQLite history (Phase 1, milestone 12): `history <new-file>
//! [entries]` records that many generated entries (default 10,000, a 2 KB
//! response each), opens the file again and reads the first page of 50,
//! unfiltered and with filters. The last filter matches nothing, so it scans
//! every entry.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

use kerux_core::history::{Entry, Filter, StatusFilter};
use kerux_core::{History, HistoryError, PreparedRequest, Response};
use kerux_storage::SqliteHistory;

const METHODS: [&str; 4] = ["GET", "POST", "PUT", "DELETE"];
const STATUSES: [u16; 5] = [200, 201, 204, 404, 500];

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().map(PathBuf::from);
    let entries = args.next().map(|n| n.to_string_lossy().parse());
    let (Some(path), None | Some(Ok(_))) = (path, &entries) else {
        eprintln!("usage: history <new-file> [entries]");
        return ExitCode::from(2);
    };
    if path.exists() {
        eprintln!("{} exists", path.display());
        return ExitCode::from(2);
    }
    match run(&path, entries.and_then(Result::ok).unwrap_or(10_000)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &std::path::Path, entries: u32) -> Result<(), HistoryError> {
    let history = SqliteHistory::open(path, entries)?;
    let generated: Vec<Entry> = (0..entries).map(entry).collect();
    let start = Instant::now();
    for entry in generated {
        history.record(entry);
    }
    let queued = start.elapsed();
    history.flush()?;
    println!(
        "record {entries}: {} (queued in {})",
        ms(start.elapsed()),
        ms(queued)
    );
    drop(history);

    let start = Instant::now();
    let history = SqliteHistory::open(path, entries)?;
    println!("open: {}", ms(start.elapsed()));
    let filter = |url: &str, method: Option<&str>, status| Filter {
        url: url.into(),
        method: method.map(Into::into),
        status,
    };
    for (name, filter) in [
        ("first page", filter("", None, None)),
        (
            "first page, filtered",
            filter("ITEMS", Some("POST"), Some(StatusFilter::Class(4))),
        ),
        ("no match", filter("nowhere", None, None)),
    ] {
        let start = Instant::now();
        let page = history.page(&filter, None, 50)?;
        println!("{name}: {} ({} entries)", ms(start.elapsed()), page.len());
    }
    Ok(())
}

fn entry(n: u32) -> Entry {
    let pick = |len: usize| n as usize % len;
    let mut request = PreparedRequest::new(
        METHODS[pick(METHODS.len())],
        format!("http://127.0.0.1:8787/v1/items/{n}?page={}", n % 7),
    );
    request.headers = vec![("Accept".into(), "application/json".into())];
    let response = Response {
        status: STATUSES[pick(STATUSES.len())],
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: vec![b'x'; 2048],
        ..Response::default()
    };
    Entry::new(&request, &Ok(response), SystemTime::now())
}

fn ms(elapsed: Duration) -> String {
    format!("{:.2} ms", elapsed.as_secs_f64() * 1000.0)
}
