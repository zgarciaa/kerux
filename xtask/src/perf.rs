//! `cargo xtask perf-bench`: the budget of
//! [docs/ROADMAP.md](../../docs/ROADMAP.md#budget-a-requirement-not-a-goal),
//! measured on the release build (Phase 0, milestone 4).
//!
//! The xtask builds the release binary, launches it with `KERUX_BENCH=1`
//! (see `kerux_gui::bench`), drives it with `bench:<op>` lines on stdin,
//! samples its memory and prints the result against the budget. It exits 1
//! when a value is over budget. Ops the app does not answer yet are reported
//! as `skipped`, never as failures. `cli-overhead` launches no window: it
//! times curl and `kerux run` against bench-server. Neither do `cli-memory`,
//! which reads the peak RSS of `kerux run` over `examples/basic`, and
//! `load-collection`, which times `kerux-storage` loading a generated
//! collection.

pub mod app;
mod budget;
mod mem;
mod overhead;
mod screens;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use app::{BenchApp, NETWORK_OP_TIMEOUT, OP_TIMEOUT, Reply, SkipReason};
use budget::{Line, MIB};

const USAGE: &str =
    "usage: cargo xtask perf-bench [--scenario <name>] [--no-build] [--runs <n>] [--idle-secs <s>]

scenarios:
  idle         (default) RSS after 30 s without input, one window
  startup      launches to a usable frame, with the last collection
               reopened: median and max (--runs, default 20)
  size         release binary sizes
  cancel       a request to /hang is cancelled (Phase 0 milestone 5)
  large-json   a 10 MB JSON response opens and scrolls (Phase 0 milestone 6)
  collection   idle memory with a 500-request collection open (Phase 2 milestone 4)
  typing       key to frame in a 1 MB JSON body, 200 keystrokes (Phase 2 milestone 7)
  history      the history panel over 10,000 entries (Phase 2 milestone 12)
  cli-overhead per request, `kerux run` vs curl, 1,000 requests to /echo (Phase 1 milestone 14)
  cli-memory   peak RSS of `kerux run examples/basic` (Phase 1 milestone 19)
  load-collection  loading a generated 1,000-request collection (Phase 1 milestone 5)

options:
  --no-build      reuse the release binaries already built
  --runs <n>      launches for `startup` (default 20), timed runs for
                  `cli-overhead` and `cli-memory` (default 5) and
                  `load-collection` (default 20); one more, uncounted, warms up
  --idle-secs <s> seconds without input before the idle sample (default 30)

Exit code 1: a value is over budget (or the app could not be measured).";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Idle,
    Startup,
    Size,
    Cancel,
    LargeJson,
    Collection,
    Typing,
    History,
    CliOverhead,
    CliMemory,
    LoadCollection,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Scenario::Idle => "idle",
            Scenario::Startup => "startup",
            Scenario::Size => "size",
            Scenario::Cancel => "cancel",
            Scenario::LargeJson => "large-json",
            Scenario::Collection => "collection",
            Scenario::Typing => "typing",
            Scenario::History => "history",
            Scenario::CliOverhead => "cli-overhead",
            Scenario::CliMemory => "cli-memory",
            Scenario::LoadCollection => "load-collection",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Options {
    scenario: Scenario,
    build: bool,
    /// `--runs`; each scenario has its own default.
    runs: Option<usize>,
    idle: Duration,
}

#[derive(Debug, PartialEq, Eq)]
enum Parsed {
    Run(Options),
    Help,
}

fn parse_args(args: &[String]) -> Result<Parsed, String> {
    let mut options = Options {
        scenario: Scenario::Idle,
        build: true,
        runs: None,
        idle: Duration::from_secs(30),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => return Ok(Parsed::Help),
            "--no-build" => options.build = false,
            "--scenario" => {
                let name = value()?;
                options.scenario = match name.as_str() {
                    "idle" => Scenario::Idle,
                    "startup" => Scenario::Startup,
                    "size" => Scenario::Size,
                    "cancel" => Scenario::Cancel,
                    "large-json" => Scenario::LargeJson,
                    "collection" => Scenario::Collection,
                    "typing" => Scenario::Typing,
                    "history" => Scenario::History,
                    "cli-overhead" => Scenario::CliOverhead,
                    "cli-memory" => Scenario::CliMemory,
                    "load-collection" => Scenario::LoadCollection,
                    other => return Err(format!("unknown scenario `{other}`")),
                };
            }
            "--runs" => {
                options.runs = Some(
                    value()?
                        .parse()
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or("--runs takes a positive number")?,
                );
            }
            "--idle-secs" => {
                let secs = value()?
                    .parse()
                    .map_err(|_| "--idle-secs takes a number of seconds")?;
                options.idle = Duration::from_secs(secs);
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(Parsed::Run(options))
}

pub fn main(args: &[String]) -> ExitCode {
    let options = match parse_args(args) {
        Ok(Parsed::Run(options)) => options,
        Ok(Parsed::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("perf-bench: {err}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(report) => {
            report.print();
            if budget::over_budget(&report.lines) {
                println!("\nresult: OVER BUDGET");
                ExitCode::FAILURE
            } else {
                println!("\nresult: within budget");
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            eprintln!("perf-bench {}: {err}", options.scenario.name());
            ExitCode::FAILURE
        }
    }
}

/// What a scenario measured.
struct Report {
    title: String,
    /// Ops sent, in order, with their replies.
    ops: Vec<(String, Reply)>,
    notes: Vec<String>,
    lines: Vec<Line>,
}

impl Report {
    fn new(scenario: Scenario) -> Self {
        Report {
            title: format!("perf-bench {} on {}", scenario.name(), platform()),
            ops: Vec::new(),
            notes: Vec::new(),
            lines: Vec::new(),
        }
    }

    /// Sends an op and records its reply.
    fn op(&mut self, app: &mut BenchApp, op: &str, args: &str, timeout: Duration) -> Reply {
        let reply = app.op(op, args, timeout);
        self.record(op, reply.clone());
        reply
    }

    fn record(&mut self, op: &str, reply: Reply) {
        self.ops.push((op.to_owned(), reply));
    }

    fn print(&self) {
        println!("{}", self.title);
        for note in &self.notes {
            println!("  {note}");
        }
        if !self.ops.is_empty() {
            println!("\nops:");
            let width = self.ops.iter().map(|(op, _)| op.len()).max().unwrap_or(0);
            for (op, reply) in &self.ops {
                println!("  {op:<width$}   {reply}");
            }
        }
        println!("\n{}", budget::table(&self.lines));
    }
}

fn run(options: &Options) -> Result<Report, String> {
    let scenario = options.scenario;
    if scenario == Scenario::CliOverhead {
        let mut report = Report::new(scenario);
        cli_overhead(options, &mut report)?;
        return Ok(report);
    }
    if scenario == Scenario::CliMemory {
        let mut report = Report::new(scenario);
        cli_memory(options, &mut report)?;
        return Ok(report);
    }
    if scenario == Scenario::LoadCollection {
        let mut report = Report::new(scenario);
        load_collection(options, &mut report)?;
        return Ok(report);
    }
    let mut packages = vec!["kerux-gui"];
    if scenario == Scenario::Size {
        packages.push("kerux-cli");
    }
    if options.build {
        build_release(&packages)?;
    }
    let target = target_dir()?;
    let release = target.join("release");
    let gui = release.join(format!("kerux-gui{}", std::env::consts::EXE_SUFFIX));
    if !gui.is_file() {
        return Err(format!(
            "{} not found; run without --no-build",
            gui.display()
        ));
    }
    let mut report = Report::new(scenario);
    report.notes.push(format!("binary: {}", gui.display()));
    let data = data_dir(&target, scenario.name())?;
    match scenario {
        Scenario::Idle => idle(&gui, &data, options.idle, &mut report)?,
        Scenario::Startup => {
            startup(
                &gui,
                &data,
                &target,
                options.runs.unwrap_or(20),
                &mut report,
            )?;
        }
        Scenario::Size => size(&release, &mut report)?,
        Scenario::Cancel => cancel(&gui, &data, &mut report)?,
        Scenario::LargeJson => large_json(&gui, &data, &mut report)?,
        Scenario::Collection => {
            screens::collection(&gui, &data, &target, options.idle, &mut report)?;
        }
        Scenario::Typing => screens::typing(&gui, &data, &target, &mut report)?,
        Scenario::History => screens::history(&gui, &data, &target, options, &mut report)?,
        Scenario::CliOverhead | Scenario::CliMemory | Scenario::LoadCollection => {
            unreachable!("measured above, without the GUI")
        }
    }
    Ok(report)
}

pub fn cargo() -> Command {
    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

fn build_release(packages: &[&str]) -> Result<(), String> {
    let mut cmd = cargo();
    cmd.args(["build", "--release"]);
    for p in packages {
        cmd.args(["-p", p]);
    }
    let status = cmd
        .status()
        .map_err(|err| format!("cannot run cargo: {err}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| "the release build failed".to_owned())
}

/// Cargo's target directory (honours `CARGO_TARGET_DIR`).
pub fn target_dir() -> Result<PathBuf, String> {
    let out = cargo()
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .map_err(|err| format!("cannot run cargo metadata: {err}"))?;
    if !out.status.success() {
        return Err("cargo metadata failed".into());
    }
    let meta: Value =
        serde_json::from_slice(&out.stdout).map_err(|err| format!("cargo metadata: {err}"))?;
    meta["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| "cargo metadata has no target_directory".into())
}

/// An empty folder for the app's settings, state and history in this run:
/// `<target>/perf/data-<name>`. A scenario starts from a first launch and
/// never reads or changes the user's own files.
pub fn data_dir(target: &Path, name: &str) -> Result<PathBuf, String> {
    let dir = target.join("perf").join(format!("data-{name}"));
    let empty = || {
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)
    };
    empty().map_err(|err| format!("cannot empty {}: {err}", dir.display()))?;
    Ok(dir)
}

/// Windows, macOS, or Linux with its display server (WSLg under WSL).
fn platform() -> String {
    if cfg!(windows) {
        return "Windows".into();
    }
    if cfg!(target_os = "macos") {
        return "macOS".into();
    }
    let wsl = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"));
    let set = |var: &str| std::env::var_os(var).is_some_and(|v| !v.is_empty());
    let display = if set("WAYLAND_DISPLAY") {
        "Wayland"
    } else if set("DISPLAY") {
        "X11"
    } else {
        "no display"
    };
    format!("{} ({display})", if wsl { "WSLg" } else { "Linux" })
}

/// Launches the app and waits for its first usable frame.
fn launch(gui: &Path, data: &Path) -> Result<(BenchApp, u64), String> {
    let app = BenchApp::launch(gui, data)
        .map_err(|err| format!("cannot launch {}: {err}", gui.display()))?;
    with_first_frame(app)
}

/// The app once its first usable frame is shown, and when that was.
pub fn with_first_frame(mut app: BenchApp) -> Result<(BenchApp, u64), String> {
    match app.first_frame_ms() {
        Ok(ms) => Ok((app, ms)),
        Err(why) => {
            let mut msg = format!("no first_frame_ms ({why})");
            for line in app.other_lines() {
                msg.push_str("\n  ");
                msg.push_str(line);
            }
            Err(msg)
        }
    }
}

/// Memory samples taken for a reading: the largest of 5, 200 ms apart.
const MEM_SAMPLES: usize = 5;
const MEM_EVERY: Duration = Duration::from_millis(200);
/// What the private line measures on this OS.
const PRIVATE_NOTE: &str = if cfg!(windows) {
    "private working set"
} else {
    "smaps_rollup Private_*"
};

fn idle(gui: &Path, data: &Path, wait: Duration, report: &mut Report) -> Result<(), String> {
    let (mut app, first_frame) = launch(gui, data)?;
    report.op(&mut app, "stats", "", OP_TIMEOUT);
    std::thread::sleep(wait);
    let mem = app
        .memory(MEM_SAMPLES, MEM_EVERY)
        .ok_or("cannot read the app's memory")?;
    let stats = report.op(&mut app, "stats", "", OP_TIMEOUT);
    app.quit();
    if let Ok(runtime) = std::env::var("KERUX_BENCH_RUNTIME") {
        report.notes.push(format!("KERUX_BENCH_RUNTIME={runtime}"));
    }

    let secs = wait.as_secs();
    report.lines.push(
        Line::checked(
            format!("idle private ({secs} s)"),
            mem.private as f64 / MIB,
            "MiB",
            budget::IDLE_PRIVATE_MIB,
        )
        .with_note(PRIVATE_NOTE),
    );
    report.lines.push(Line::info(
        format!("idle RSS ({secs} s)"),
        mem.rss as f64 / MIB,
        "MiB",
    ));
    if let Some(commit) = mem.commit {
        report.lines.push(
            Line::info(
                format!("idle private bytes ({secs} s)"),
                commit as f64 / MIB,
                "MiB",
            )
            .with_note("committed, resident or not"),
        );
    }
    report.lines.push(Line::info(
        "first frame (this launch)",
        first_frame as f64,
        "ms",
    ));
    if let (Some(frames), Some(max_us)) = (stats.field("frames"), stats.field("frame_max_us")) {
        report
            .lines
            .push(Line::info("frames while idle", frames, "").with_note("cursor blink included"));
        report.lines.push(Line::info(
            "longest frame while idle",
            max_us / 1000.0,
            "ms",
        ));
    }
    Ok(())
}

/// Launches to a usable window with the last collection reopened: the later
/// of the first usable frame and the frame that shows the collection.
fn startup(
    gui: &Path,
    data: &Path,
    target: &Path,
    runs: usize,
    report: &mut Report,
) -> Result<(), String> {
    let collection = screens::generate_collection(target, report)?;
    // One uncounted launch warms the OS file cache (Q6: "cold" = new
    // process, warm file cache, no instance running) and opens the collection
    // that the next ones reopen.
    let (mut app, _) = launch(gui, data)?;
    let reopens = screens::open_collection(&mut app, &collection, report)?.is_ack();
    app.quit();
    let mut samples = Vec::with_capacity(runs);
    for _ in 0..runs {
        let (mut app, ms) = launch(gui, data)?;
        let mut ms = ms as f64;
        if reopens {
            ms = ms.max(screens::reopened_ms(&mut app)?);
        }
        app.quit();
        samples.push(ms);
    }
    let median = budget::median(&samples).expect("runs > 0");
    let max = budget::max(&samples).expect("runs > 0");
    let list: Vec<String> = samples.iter().map(|ms| format!("{ms:.0}")).collect();
    report
        .notes
        .push(format!("{runs} launches (ms): {}", list.join(" ")));
    report.lines.push(
        Line::checked(
            format!("first frame, median of {runs}"),
            median,
            "ms",
            budget::FIRST_FRAME_MS,
        )
        .with_note(if reopens {
            "with the last collection shown"
        } else {
            "no collection reopened: open was skipped"
        }),
    );
    report
        .lines
        .push(Line::info(format!("first frame, max of {runs}"), max, "ms"));
    Ok(())
}

fn size(release: &Path, report: &mut Report) -> Result<(), String> {
    let exe = std::env::consts::EXE_SUFFIX;
    let gui = release.join(format!("kerux-gui{exe}"));
    let bytes = std::fs::metadata(&gui)
        .map_err(|err| format!("{}: {err}", gui.display()))?
        .len();
    report.lines.push(Line::checked(
        "GUI binary (release)",
        bytes as f64 / MIB,
        "MiB",
        budget::GUI_BINARY_MIB,
    ));
    let cli = release.join(format!("kerux{exe}"));
    if let Ok(meta) = std::fs::metadata(&cli) {
        report.lines.push(
            Line::info("CLI binary (release)", meta.len() as f64 / MIB, "MiB")
                .with_note("no budget line"),
        );
    }
    Ok(())
}

/// The longest frame of a `stats` reply, as a budget line; skipped when
/// `gate`, the op that should load the UI, was skipped.
fn frame_line(metric: &str, stats: &Reply, (gate_op, gate): (&str, &Reply)) -> Line {
    match (gate, stats.field("frame_max_us")) {
        (Reply::Ack { .. }, Some(us)) => Line::checked(metric, us / 1000.0, "ms", budget::FRAME_MS),
        (Reply::Skipped(_), _) => Line::skipped(
            metric,
            "ms",
            budget::FRAME_MS,
            format!("{gate_op} was skipped"),
        ),
        (Reply::Ack { .. }, None) => {
            Line::skipped(metric, "ms", budget::FRAME_MS, "stats was not answered")
        }
    }
}

fn start_server(report: &mut Report) -> Result<String, String> {
    let addr = xtask::server::spawn(0).map_err(|err| format!("bench-server: {err}"))?;
    report.notes.push(format!("bench-server: http://{addr}"));
    Ok(format!("http://{addr}"))
}

/// The state an ack reports must be the one the op leads to; an ack in
/// another state means the scenario did not measure what it says.
fn expect_state(op: &str, reply: &Reply, expected: &str) -> Result<(), String> {
    match reply.text("state") {
        Some(state) if state != expected => Err(format!(
            "`{op}` was acked in state `{state}`, not `{expected}`"
        )),
        _ => Ok(()),
    }
}

/// Phase 0 milestone 5: `bench:send <url>/hang`, `bench:stats`,
/// `bench:cancel`, `bench:stats`. `send` and `cancel` are acked after the
/// frame that shows their state is presented.
fn cancel(gui: &Path, data: &Path, report: &mut Report) -> Result<(), String> {
    let base = start_server(report)?;
    let (mut app, _) = launch(gui, data)?;
    report.op(&mut app, "stats", "", OP_TIMEOUT);
    let send = report.op(
        &mut app,
        "send",
        &format!("{base}/hang"),
        NETWORK_OP_TIMEOUT,
    );
    if send.is_ack() {
        // Let the request run for a while before reading the frames.
        std::thread::sleep(Duration::from_secs(1));
    }
    let running = report.op(&mut app, "stats", "", OP_TIMEOUT);
    let cancel = if send.is_ack() {
        report.op(&mut app, "cancel", "", OP_TIMEOUT)
    } else {
        let skipped = Reply::Skipped(SkipReason::Dependency);
        report.record("cancel", skipped.clone());
        skipped
    };
    let after = report.op(&mut app, "stats", "", OP_TIMEOUT);
    app.quit();
    if let Ok(runtime) = std::env::var("KERUX_BENCH_RUNTIME") {
        report.notes.push(format!("KERUX_BENCH_RUNTIME={runtime}"));
    }
    expect_state("send", &send, "sending")?;
    expect_state("cancel", &cancel, "cancelled")?;

    report.lines.push(match cancel.latency() {
        Some(t) => Line::checked(
            "cancel shown",
            t.as_secs_f64() * 1000.0,
            "ms",
            budget::CANCEL_ACK_MS,
        )
        .with_note("from writing `bench:cancel` to the ack after the frame that shows it"),
        None => Line::skipped(
            "cancel shown",
            "ms",
            budget::CANCEL_ACK_MS,
            "cancel was skipped",
        ),
    });
    report.lines.push(frame_line(
        "longest frame, request running",
        &running,
        ("send", &send),
    ));
    report.lines.push(frame_line(
        "longest frame, after cancel",
        &after,
        ("cancel", &cancel),
    ));
    Ok(())
}

/// The large response of Phase 0: 10 MB of JSON.
const LARGE_JSON_BYTES: usize = 10 * 1024 * 1024;

/// Phase 0 milestone 6: memory before Send, `bench:send
/// <url>/json/10485760`, the `first-lines` and `formatted` acks, memory with
/// the response shown, `bench:stats`, `bench:scroll-end`, `bench:stats`,
/// `bench:close`, memory after closing.
fn large_json(gui: &Path, data: &Path, report: &mut Report) -> Result<(), String> {
    let base = start_server(report)?;
    let (mut app, _) = launch(gui, data)?;
    report.op(&mut app, "stats", "", OP_TIMEOUT);
    let before = app.memory(MEM_SAMPLES, MEM_EVERY);
    let url = format!("{base}/json/{LARGE_JSON_BYTES}");
    let sent = Instant::now();
    let send = report.op(&mut app, "send", &url, NETWORK_OP_TIMEOUT);
    let after_send = |app: &mut BenchApp, report: &mut Report, op: &str| {
        let reply = if send.is_ack() {
            app.ack_since(op, sent, NETWORK_OP_TIMEOUT)
        } else {
            Reply::Skipped(SkipReason::Dependency)
        };
        report.record(op, reply.clone());
        reply
    };
    let first_lines = after_send(&mut app, report, "first-lines");
    let formatted = after_send(&mut app, report, "formatted");
    let shown = if formatted.is_ack() {
        app.memory(MEM_SAMPLES, MEM_EVERY)
    } else {
        None
    };
    let loading = report.op(&mut app, "stats", "", OP_TIMEOUT);
    let scroll = if formatted.is_ack() {
        // 20 jumps, one per frame: slow frames on WSLg need more than 2 s.
        report.op(&mut app, "scroll-end", "", NETWORK_OP_TIMEOUT)
    } else {
        let skipped = Reply::Skipped(SkipReason::Dependency);
        report.record("scroll-end", skipped.clone());
        skipped
    };
    let scrolling = report.op(&mut app, "stats", "", OP_TIMEOUT);
    let close = report.op(&mut app, "close", "", OP_TIMEOUT);
    let closed = if close.is_ack() {
        // Let the allocator hand the freed pages back.
        std::thread::sleep(Duration::from_secs(1));
        app.memory(MEM_SAMPLES, MEM_EVERY)
    } else {
        None
    };
    app.quit();
    expect_state("formatted", &formatted, "received")?;
    expect_state("close", &close, "idle")?;
    if let (Some(lines), Some(layout)) = (formatted.text("lines"), formatted.text("layout")) {
        report
            .notes
            .push(format!("response: {lines} lines, layout {layout}"));
        if layout != "pretty" {
            return Err(format!("the response was indexed as `{layout}`, not JSON"));
        }
    }

    report.lines.push(match shown {
        Some(mem) => Line::checked(
            "RSS, 10 MB JSON shown",
            mem.rss as f64 / MIB,
            "MiB",
            budget::LARGE_JSON_RSS_MIB,
        )
        .with_note(format!("private {:.1} MiB", mem.private as f64 / MIB)),
        None => Line::skipped(
            "RSS, 10 MB JSON shown",
            "MiB",
            budget::LARGE_JSON_RSS_MIB,
            "the response was not formatted",
        ),
    });
    for (metric, reply) in [
        ("Send to first lines shown", &first_lines),
        ("Send to formatted", &formatted),
    ] {
        if let Some(t) = reply.latency() {
            report
                .lines
                .push(Line::info(metric, t.as_secs_f64() * 1000.0, "ms"));
        }
    }
    report.lines.push(frame_line(
        "longest frame, Send to formatted",
        &loading,
        ("formatted", &formatted),
    ));
    report.lines.push(frame_line(
        "longest frame, scrolling to the end",
        &scrolling,
        ("scroll-end", &scroll),
    ));
    if let Some(before) = before {
        report.lines.push(Line::info(
            "RSS before Send",
            before.rss as f64 / MIB,
            "MiB",
        ));
        if let Some(closed) = closed {
            let delta = (closed.rss as f64 - before.rss as f64) / MIB;
            report.lines.push(
                Line::info("RSS after close", closed.rss as f64 / MIB, "MiB").with_note(format!(
                    "{delta:+.1} MiB vs before Send (target within 10, recorded only)"
                )),
            );
        }
    }
    Ok(())
}

/// The release `kerux`, built first unless `--no-build`.
fn kerux_cli(options: &Options, target: &Path) -> Result<PathBuf, String> {
    if options.build {
        build_release(&["kerux-cli"])?;
    }
    let kerux = target
        .join("release")
        .join(format!("kerux{}", std::env::consts::EXE_SUFFIX));
    if !kerux.is_file() {
        return Err(format!(
            "{} not found; run without --no-build",
            kerux.display()
        ));
    }
    Ok(kerux)
}

/// `runs` timed runs of each side, in turns so that both see the same
/// machine load, after one warm-up: curl and `kerux run`, each with
/// [`overhead::REQUESTS`] requests to `/echo`. The overhead is the
/// difference of the two means per request (Q8).
fn cli_overhead(options: &Options, report: &mut Report) -> Result<(), String> {
    const CURL: &str = "curl";
    let n = overhead::REQUESTS;
    let runs = options.runs.unwrap_or(5);
    let target = target_dir()?;
    let kerux = kerux_cli(options, &target)?;
    let (addr, connections) =
        xtask::server::spawn_counting(0).map_err(|err| format!("bench-server: {err}"))?;
    let url = format!("http://{addr}/echo");
    let dir = target.join("perf").join(format!("copies-{n}"));
    xtask::fixtures::copies(&dir, n, &url)
        .map_err(|err| format!("cannot generate {}: {err}", dir.display()))?;
    report.notes.push(format!("binary: {}", kerux.display()));
    report.notes.push(format!("bench-server: http://{addr}"));
    report
        .notes
        .push(format!("curl: {}", overhead::version(CURL)?));

    let config = overhead::ConfigFile::write(&url, n)?;
    let mut curl_ms = Vec::with_capacity(runs);
    let mut kerux_ms = Vec::with_capacity(runs);
    for run in 0..=runs {
        let curl = overhead::run(CURL, &config, n)?;
        let kerux = overhead::run_kerux(&kerux, &dir, n, &connections)?;
        // The first one warms up.
        if run > 0 {
            curl_ms.push(curl.as_secs_f64() * 1000.0);
            kerux_ms.push(kerux.as_secs_f64() * 1000.0);
        }
    }
    // Mean per request in microseconds: a few tenths of a millisecond.
    let per_request = |total_ms: f64| total_ms * 1000.0 / n as f64;
    let mut medians = Vec::new();
    for (side, totals) in [("curl", &curl_ms), ("kerux run", &kerux_ms)] {
        let list: Vec<String> = totals.iter().map(|ms| format!("{ms:.0}")).collect();
        report.notes.push(format!(
            "{side}: {runs} runs of {n} requests over one connection, startup included (ms): {}",
            list.join(" ")
        ));
        let median = budget::median(totals).expect("runs > 0");
        let max = budget::max(totals).expect("runs > 0");
        report.lines.push(
            Line::info(
                format!("{side}, mean per request"),
                per_request(median),
                "us",
            )
            .with_note(format!("median of {runs} runs")),
        );
        report.lines.push(Line::info(
            format!("{side}, mean per request, slowest run"),
            per_request(max),
            "us",
        ));
        medians.push(median);
    }
    report.lines.push(Line::checked(
        "kerux run overhead per request",
        (medians[1] - medians[0]) / n as f64,
        "ms",
        budget::CLI_OVERHEAD_MS,
    ));
    Ok(())
}

/// Peak RSS of `kerux run examples/basic`: recorded, no budget line.
fn cli_memory(options: &Options, report: &mut Report) -> Result<(), String> {
    let kerux = kerux_cli(options, &target_dir()?)?;
    let runs = options.runs.unwrap_or(5);
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/basic");
    let addr = xtask::server::spawn(0).map_err(|err| format!("bench-server: {err}"))?;
    report.notes.push(format!("binary: {}", kerux.display()));
    let mut peaks = Vec::with_capacity(runs);
    for run in 0..=runs {
        let mut child = Command::new(&kerux)
            .arg("run")
            .arg(&examples)
            .args(["--env", "ci", "--var", &format!("base_url=http://{addr}")])
            .env("NO_PROXY", "*")
            .env("KERUX_SECRET_API_TOKEN", "token")
            .env("KERUX_SECRET_API_KEY", "key")
            .env("CI_ADMIN_PASSWORD", "password")
            // No keyring: on a Linux desktop it could ask to be unlocked.
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("cannot run {}: {err}", kerux.display()))?;
        let (status, peak) = mem::wait_with_peak(&mut child)
            .map_err(|err| format!("cannot wait for kerux run: {err}"))?;
        if !status.success() {
            return Err(format!("kerux run examples/basic failed ({status})"));
        }
        let peak = peak.ok_or("no memory reading of kerux run on this system")?;
        // The first one warms up.
        if run > 0 {
            peaks.push(peak as f64 / MIB);
        }
    }
    let median = budget::median(&peaks).expect("runs > 0");
    let max = budget::max(&peaks).expect("runs > 0");
    report.lines.push(
        Line::info("kerux run examples/basic, peak RSS", median, "MiB")
            .with_note(format!("median of {runs} runs; no budget line")),
    );
    report.lines.push(Line::info(
        "kerux run examples/basic, peak RSS, largest run",
        max,
        "MiB",
    ));
    Ok(())
}

/// The release build of one of `kerux-storage`'s examples, built first unless
/// `--no-build`.
fn storage_example(options: &Options, target: &Path, name: &str) -> Result<PathBuf, String> {
    if options.build {
        let status = cargo()
            .args(["build", "--release", "-p", "kerux-storage"])
            .args(["--example", name])
            .status()
            .map_err(|err| format!("cannot run cargo: {err}"))?;
        if !status.success() {
            return Err("the release build failed".into());
        }
    }
    let exe = target
        .join("release")
        .join("examples")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if !exe.is_file() {
        return Err(format!(
            "{} not found; run without --no-build",
            exe.display()
        ));
    }
    Ok(exe)
}

/// Requests in the collection `load-collection` generates.
const LOAD_REQUESTS: usize = 1000;

/// Loads a generated collection of [`LOAD_REQUESTS`] requests with
/// `kerux-storage`'s `load-collection` example (release build): one warm-up
/// load, then `--runs` timed ones inside one process, so process startup
/// does not count.
fn load_collection(options: &Options, report: &mut Report) -> Result<(), String> {
    const EXAMPLE: &str = "load-collection";
    let target = target_dir()?;
    let exe = storage_example(options, &target, EXAMPLE)?;
    let dir = target
        .join("perf")
        .join(format!("collection-{LOAD_REQUESTS}"));
    xtask::fixtures::collection(&dir, LOAD_REQUESTS)
        .map_err(|err| format!("cannot generate {}: {err}", dir.display()))?;
    report.notes.push(format!("binary: {}", exe.display()));
    report.notes.push(format!(
        "collection: {} ({LOAD_REQUESTS} requests in folders of {})",
        dir.display(),
        xtask::fixtures::REQUESTS_PER_FOLDER
    ));
    let runs = options.runs.unwrap_or(20);
    let out = Command::new(&exe)
        .arg(&dir)
        .arg(runs.to_string())
        .output()
        .map_err(|err| format!("cannot run {}: {err}", exe.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        return Err(format!(
            "{EXAMPLE} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let (counts, times) = parse_load_output(&stdout)?;
    let expected = format!("requests={LOAD_REQUESTS} errors=0 warnings=0");
    if counts != expected {
        return Err(format!("the collection did not load whole: {counts}"));
    }
    if times.len() != runs {
        return Err(format!("{} timed runs, expected {runs}", times.len()));
    }
    let list: Vec<String> = times.iter().map(|ms| format!("{ms:.1}")).collect();
    report.notes.push(format!(
        "{runs} loads after one warm-up (ms): {}",
        list.join(" ")
    ));
    let median = budget::median(&times).expect("runs > 0");
    let max = budget::max(&times).expect("runs > 0");
    report.lines.push(
        Line::checked("load, median", median, "ms", budget::LOAD_COLLECTION_MS)
            .with_note(format!("{LOAD_REQUESTS} requests, median of {runs}")),
    );
    report.lines.push(Line::info("load, slowest", max, "ms"));
    Ok(())
}

/// The `requests=… errors=… warnings=…` line and the `load_ms=` values of
/// the `load-collection` example's output.
fn parse_load_output(stdout: &str) -> Result<(String, Vec<f64>), String> {
    let mut lines = stdout.lines();
    let counts = lines
        .next()
        .filter(|line| line.starts_with("requests="))
        .ok_or_else(|| format!("unexpected output: {stdout}"))?
        .to_owned();
    let times = lines
        .map(|line| {
            line.strip_prefix("load_ms=")
                .and_then(|ms| ms.parse().ok())
                .ok_or_else(|| format!("unexpected line `{line}`"))
        })
        .collect::<Result<_, _>>()?;
    Ok((counts, times))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_load_collection_output() {
        let (counts, times) =
            parse_load_output("requests=1000 errors=0 warnings=0\nload_ms=12.5\nload_ms=13\n")
                .unwrap();
        assert_eq!(counts, "requests=1000 errors=0 warnings=0");
        assert_eq!(times, [12.5, 13.0]);
        assert!(parse_load_output("load_ms=1\n").is_err());
        assert!(parse_load_output("requests=1\nload_ms=x\n").is_err());
        assert_eq!(
            parse_args(&args(&["--scenario", "load-collection"])),
            Ok(Parsed::Run(Options {
                scenario: Scenario::LoadCollection,
                build: true,
                runs: None,
                idle: Duration::from_secs(30),
            }))
        );
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn default_is_idle_with_a_build() {
        assert_eq!(
            parse_args(&[]),
            Ok(Parsed::Run(Options {
                scenario: Scenario::Idle,
                build: true,
                runs: None,
                idle: Duration::from_secs(30),
            }))
        );
    }

    #[test]
    fn parses_options() {
        let parsed = parse_args(&args(&[
            "--scenario",
            "startup",
            "--no-build",
            "--runs",
            "5",
            "--idle-secs",
            "3",
        ]));
        assert_eq!(
            parsed,
            Ok(Parsed::Run(Options {
                scenario: Scenario::Startup,
                build: false,
                runs: Some(5),
                idle: Duration::from_secs(3),
            }))
        );
    }

    #[test]
    fn scenario_names() {
        for scenario in [Scenario::Collection, Scenario::Typing, Scenario::History] {
            assert!(matches!(
                parse_args(&args(&["--scenario", scenario.name()])),
                Ok(Parsed::Run(options)) if options.scenario == scenario
            ));
        }
        assert!(matches!(
            parse_args(&args(&["--scenario", "cli-overhead"])),
            Ok(Parsed::Run(Options {
                scenario: Scenario::CliOverhead,
                runs: None,
                ..
            }))
        ));
        assert!(parse_args(&args(&["--scenario", "nope"])).is_err());
        assert!(parse_args(&args(&["--runs", "0"])).is_err());
        assert!(parse_args(&args(&["--scenario"])).is_err());
    }

    #[test]
    fn acks_must_report_the_expected_state() {
        let ack = |state: &str| Reply::Ack {
            fields: vec![("state".to_owned(), state.to_owned())],
            latency: Duration::from_millis(1),
        };
        assert!(expect_state("cancel", &ack("cancelled"), "cancelled").is_ok());
        assert!(expect_state("cancel", &ack("received"), "cancelled").is_err());
        // Skipped ops are reported as skipped, not as errors.
        let skipped = Reply::Skipped(SkipReason::Unknown);
        assert!(expect_state("cancel", &skipped, "cancelled").is_ok());
    }

    #[test]
    fn frame_lines_follow_the_op_they_measure() {
        let ack = |fields: &[(&str, &str)]| Reply::Ack {
            fields: fields
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            latency: Duration::from_millis(1),
        };
        let stats = ack(&[("frame_max_us", "20000"), ("frames", "4")]);
        let skipped = Reply::Skipped(SkipReason::Unknown);

        let line = frame_line("f", &stats, ("send", &ack(&[])));
        assert_eq!(line.verdict(), budget::Verdict::Over);
        let line = frame_line("f", &stats, ("cancel", &skipped));
        assert_eq!(line.verdict(), budget::Verdict::Skipped);
        assert_eq!(line.note, "cancel was skipped");
    }
}
