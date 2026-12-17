//! The scenarios of Phase 2's screens (milestone 2): `collection`, `typing`
//! and `history`. They were written before the screens; until the app
//! answers an op, the lines that need it are `skipped`.
//!
//! What the app answers, each after the present of the frame that shows it:
//!
//! - `open <folder>`: opens the collection; `requests=<n>` in its tree.
//! - `reopened`: waits for the collection the app reopened at start;
//!   `requests=<n>` and `ms=<n>` from process creation to the frame that
//!   showed it (`startup` asks for it).
//! - `scroll-tree`: expands every folder and scrolls to the last row, one
//!   jump per frame.
//! - `body <file>`: shows the file as a JSON body in the editor, with focus;
//!   `bytes=<n>`.
//! - `type <text>`: types each character through GPUI's input path, once the
//!   frame of the previous one was presented; `keys=<n>`, the body's
//!   `bytes=<n>` after them, and `p50_us`,
//!   `p95_us` and `max_us` from key event to present (Q7).
//! - `history`: opens the panel; `entries=<n>` on the first page.
//! - `history-close`: closes it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::app::{BenchApp, NETWORK_OP_TIMEOUT, OP_TIMEOUT, Reply, SkipReason};
use super::budget::{self, Line, MIB};
use super::{
    MEM_EVERY, MEM_SAMPLES, Options, PRIVATE_NOTE, Report, frame_line, launch, storage_example,
};

/// Requests of the collection the idle and start budgets are measured with
/// (Q5).
const COLLECTION_REQUESTS: usize = 500;
/// The body `typing` types into (Q7).
const BODY_BYTES: usize = 1024 * 1024;
/// Keystrokes `typing` measures (Q7).
const KEYS: usize = 200;
/// 200 keystrokes take over 3 s at 60 frames per second, and far longer in
/// an editor that is over budget: that has to show as a number.
const TYPE_TIMEOUT: Duration = Duration::from_secs(120);
/// Entries in the database `history` opens.
const HISTORY_ENTRIES: usize = 10_000;

/// Generates the 500-request collection in `<target>/perf/`.
pub fn generate_collection(target: &Path, report: &mut Report) -> Result<PathBuf, String> {
    let dir = target
        .join("perf")
        .join(format!("nested-{COLLECTION_REQUESTS}"));
    xtask::fixtures::nested(&dir, COLLECTION_REQUESTS)
        .map_err(|err| format!("cannot generate {}: {err}", dir.display()))?;
    report.notes.push(format!(
        "collection: {} ({COLLECTION_REQUESTS} requests, 3 folder levels)",
        dir.display()
    ));
    Ok(dir)
}

/// A field that says how much the app shows must be what the scenario gave
/// it, or the scenario did not measure what it says. A skipped op passes.
fn expect_count(op: &str, reply: &Reply, key: &str, expected: usize) -> Result<(), String> {
    if !reply.is_ack() || reply.field(key) == Some(expected as f64) {
        return Ok(());
    }
    Err(format!(
        "`{op}` was acked with {key}={}, not {expected}",
        reply.text(key).unwrap_or("(none)")
    ))
}

/// Opens `dir`, the generated collection.
pub fn open_collection(
    app: &mut BenchApp,
    dir: &Path,
    report: &mut Report,
) -> Result<Reply, String> {
    let path = dir.display().to_string();
    let open = report.op(app, "open", &path, NETWORK_OP_TIMEOUT);
    expect_count("open", &open, "requests", COLLECTION_REQUESTS)?;
    Ok(open)
}

/// The time from process creation to the frame that shows the collection
/// the app reopened.
pub fn reopened_ms(app: &mut BenchApp) -> Result<f64, String> {
    let reply = app.op("reopened", "", NETWORK_OP_TIMEOUT);
    expect_count("reopened", &reply, "requests", COLLECTION_REQUESTS)?;
    reply
        .field("ms")
        .ok_or_else(|| format!("the collection was not reopened at start: {reply}"))
}

/// Sends `op` only if `gate`, the op it depends on, was answered.
fn op_after(
    gate: &Reply,
    app: &mut BenchApp,
    op: &str,
    args: &str,
    timeout: Duration,
    report: &mut Report,
) -> Reply {
    if gate.is_ack() {
        return report.op(app, op, args, timeout);
    }
    let skipped = Reply::Skipped(SkipReason::Dependency);
    report.record(op, skipped.clone());
    skipped
}

/// Idle memory with the 500-request collection open (the idle budget line),
/// the frames while it opens and while its tree scrolls, and idle memory
/// with `examples/basic` for reference.
pub fn collection(
    gui: &Path,
    data: &Path,
    target: &Path,
    wait: Duration,
    report: &mut Report,
) -> Result<(), String> {
    let dir = generate_collection(target, report)?;
    let secs = wait.as_secs();
    let metric = format!("idle private, {COLLECTION_REQUESTS} requests ({secs} s)");

    let (mut app, _) = launch(gui, data)?;
    report.op(&mut app, "stats", "", OP_TIMEOUT);
    let open = open_collection(&mut app, &dir, report)?;
    let opening = report.op(&mut app, "stats", "", OP_TIMEOUT);
    if open.is_ack() {
        std::thread::sleep(wait);
        let mem = app
            .memory(MEM_SAMPLES, MEM_EVERY)
            .ok_or("cannot read the app's memory")?;
        report.lines.push(
            Line::checked(
                metric,
                mem.private as f64 / MIB,
                "MiB",
                budget::IDLE_PRIVATE_MIB,
            )
            .with_note(PRIVATE_NOTE),
        );
        report.lines.push(Line::info(
            format!("idle RSS, {COLLECTION_REQUESTS} requests ({secs} s)"),
            mem.rss as f64 / MIB,
            "MiB",
        ));
    } else {
        report.lines.push(Line::skipped(
            metric,
            "MiB",
            budget::IDLE_PRIVATE_MIB,
            "open was skipped",
        ));
    }
    if let Some(t) = open.latency() {
        report.lines.push(Line::info(
            "open to tree shown",
            t.as_secs_f64() * 1000.0,
            "ms",
        ));
    }
    // The frames of the idle wait are not the scroll's.
    report.op(&mut app, "stats", "", OP_TIMEOUT);
    let scroll = op_after(
        &open,
        &mut app,
        "scroll-tree",
        "",
        NETWORK_OP_TIMEOUT,
        report,
    );
    let scrolling = report.op(&mut app, "stats", "", OP_TIMEOUT);
    app.quit();
    report.lines.push(frame_line(
        "longest frame, opening",
        &opening,
        ("open", &open),
    ));
    report.lines.push(frame_line(
        "longest frame, scrolling the tree",
        &scrolling,
        ("scroll-tree", &scroll),
    ));

    let metric = format!("idle private, examples/basic ({secs} s)");
    if !open.is_ack() {
        report
            .lines
            .push(Line::skipped(metric, "MiB", None, "open was skipped"));
        return Ok(());
    }
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/basic");
    let (mut app, _) = launch(gui, data)?;
    let path = examples.display().to_string();
    let open = report.op(&mut app, "open", &path, NETWORK_OP_TIMEOUT);
    if !open.is_ack() {
        return Err(format!("examples/basic did not open: {open}"));
    }
    std::thread::sleep(wait);
    let mem = app
        .memory(MEM_SAMPLES, MEM_EVERY)
        .ok_or("cannot read the app's memory")?;
    app.quit();
    report.lines.push(
        Line::info(metric, mem.private as f64 / MIB, "MiB").with_note("for reference, no limit"),
    );
    Ok(())
}

/// Key event to present, 200 keystrokes in a 1 MB JSON body (Q7).
pub fn typing(gui: &Path, data: &Path, target: &Path, report: &mut Report) -> Result<(), String> {
    let text = xtask::fixtures::json_body(BODY_BYTES);
    let path = target.join("perf").join("body.json");
    std::fs::write(&path, &text)
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    report.notes.push(format!(
        "body: {} ({} bytes, {} lines)",
        path.display(),
        text.len(),
        text.lines().count()
    ));

    let (mut app, _) = launch(gui, data)?;
    let file = path.display().to_string();
    let body = report.op(&mut app, "body", &file, NETWORK_OP_TIMEOUT);
    expect_count("body", &body, "bytes", text.len())?;
    let keys: String = ('a'..='z').cycle().take(KEYS).collect();
    let typed = op_after(&body, &mut app, "type", &keys, TYPE_TIMEOUT, report);
    let mem = if typed.is_ack() {
        app.memory(MEM_SAMPLES, MEM_EVERY)
    } else {
        None
    };
    app.quit();
    if body.is_ack() && matches!(typed, Reply::Skipped(SkipReason::Timeout(_))) {
        return Err(format!("typing {KEYS} keys did not end: {typed}"));
    }
    // The keys reached the body: one byte each.
    expect_count("type", &typed, "bytes", text.len() + KEYS)?;
    typing_lines(&typed, report)?;
    if let Some(mem) = mem {
        report.lines.push(
            Line::info("RSS, 1 MB body in the editor", mem.rss as f64 / MIB, "MiB")
                .with_note(format!("private {:.1} MiB", mem.private as f64 / MIB)),
        );
    }
    Ok(())
}

fn typing_lines(typed: &Reply, report: &mut Report) -> Result<(), String> {
    expect_count("type", typed, "keys", KEYS)?;
    const P95: &str = "key to frame, p95";
    if !typed.is_ack() {
        report.lines.push(Line::skipped(
            P95,
            "ms",
            budget::TYPING_P95_MS,
            "type was skipped",
        ));
        return Ok(());
    }
    let ms = |key: &str| {
        typed
            .field(key)
            .map(|us| us / 1000.0)
            .ok_or_else(|| format!("`type` was acked without {key}"))
    };
    report.lines.push(
        Line::checked(P95, ms("p95_us")?, "ms", budget::TYPING_P95_MS)
            .with_note(format!("{KEYS} keystrokes")),
    );
    report
        .lines
        .push(Line::info("key to frame, p50", ms("p50_us")?, "ms"));
    report
        .lines
        .push(Line::info("key to frame, max", ms("max_us")?, "ms"));
    Ok(())
}

/// The history panel over 10,000 entries: time to the first page, the memory
/// it adds, and what is left of it after closing. Recorded, no budget line.
/// `kerux-storage`'s `history` example writes the database.
pub fn history(
    gui: &Path,
    data: &Path,
    target: &Path,
    options: &Options,
    report: &mut Report,
) -> Result<(), String> {
    let example = storage_example(options, target, "history")?;
    let db = data.join("history.db");
    let out = std::process::Command::new(&example)
        .arg(&db)
        .arg(HISTORY_ENTRIES.to_string())
        .output()
        .map_err(|err| format!("cannot run {}: {err}", example.display()))?;
    if !out.status.success() {
        return Err(format!(
            "cannot write {}: {}",
            db.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    report.notes.push(format!(
        "history: {} ({HISTORY_ENTRIES} entries)",
        db.display()
    ));

    let (mut app, _) = launch(gui, data)?;
    let before = app.memory(MEM_SAMPLES, MEM_EVERY);
    let open = report.op(&mut app, "history", "", NETWORK_OP_TIMEOUT);
    if open.is_ack() && open.field("entries").is_none_or(|n| n < 1.0) {
        return Err("`history` was acked without entries on its first page".into());
    }
    let shown = open
        .is_ack()
        .then(|| app.memory(MEM_SAMPLES, MEM_EVERY))
        .flatten();
    let close = op_after(&open, &mut app, "history-close", "", OP_TIMEOUT, report);
    let closed = if close.is_ack() {
        // Let the allocator hand the freed pages back.
        std::thread::sleep(Duration::from_secs(1));
        app.memory(MEM_SAMPLES, MEM_EVERY)
    } else {
        None
    };
    app.quit();

    const FIRST_PAGE: &str = "open to first page shown";
    report.lines.push(match open.latency() {
        Some(t) => Line::info(FIRST_PAGE, t.as_secs_f64() * 1000.0, "ms"),
        None => Line::skipped(FIRST_PAGE, "ms", None, "history was skipped"),
    });
    for (metric, mem, op) in [
        ("RSS added by the panel", shown, "history"),
        ("RSS left after closing it", closed, "history-close"),
    ] {
        report.lines.push(match (before, mem) {
            (Some(before), Some(mem)) => {
                let delta = |now: u64, then: u64| (now as f64 - then as f64) / MIB;
                Line::info(metric, delta(mem.rss, before.rss), "MiB").with_note(format!(
                    "private {:+.1} MiB",
                    delta(mem.private, before.private)
                ))
            }
            _ => Line::skipped(metric, "MiB", None, format!("{op} was skipped")),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::Scenario;
    use super::*;
    use budget::Verdict;

    fn ack(fields: &[(&str, &str)]) -> Reply {
        Reply::Ack {
            fields: fields
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            latency: Duration::from_millis(1),
        }
    }

    #[test]
    fn counts_must_match_unless_the_op_was_skipped() {
        let open = ack(&[("requests", "500")]);
        assert!(expect_count("open", &open, "requests", 500).is_ok());
        assert!(expect_count("open", &open, "requests", 499).is_err());
        assert!(expect_count("open", &ack(&[]), "requests", 500).is_err());
        let skipped = Reply::Skipped(SkipReason::Unknown);
        assert!(expect_count("open", &skipped, "requests", 500).is_ok());
    }

    #[test]
    fn typing_checks_the_p95() {
        let lines = |reply: &Reply| {
            let mut report = Report::new(Scenario::Typing);
            typing_lines(reply, &mut report).map(|()| report.lines)
        };
        let typed = |p95: &str| {
            ack(&[
                ("keys", "200"),
                ("p50_us", "4000"),
                ("p95_us", p95),
                ("max_us", "40000"),
            ])
        };
        // Only the p95 is a budget line: a slow max does not fail.
        let within = lines(&typed("15900")).unwrap();
        assert_eq!(within[0].verdict(), Verdict::Pass);
        assert!(!budget::over_budget(&within));
        assert!(budget::over_budget(&lines(&typed("16000")).unwrap()));

        let skipped = lines(&Reply::Skipped(SkipReason::Unknown)).unwrap();
        assert_eq!(skipped[0].verdict(), Verdict::Skipped);
        // Fewer keys than asked, or no p95, is not a measurement.
        assert!(lines(&ack(&[("keys", "12"), ("p95_us", "1")])).is_err());
        assert!(lines(&ack(&[("keys", "200")])).is_err());
    }
}
