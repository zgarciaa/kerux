//! Bench mode, for `cargo xtask perf-bench` (Phase 0, milestone 4).
//!
//! With `KERUX_BENCH=1` the app:
//!
//! - prints `first_frame_ms=<n>` to stderr once, measured from the OS process
//!   creation time to just after the present of the first frame in which the
//!   URL input has focus;
//! - times every frame of the request view, from the start of its `render` to
//!   the end of the frame's paint (just before the present, so vsync waits do
//!   not count);
//! - reads `bench:<op> [args]` lines from stdin and acks each on stderr with
//!   `bench op=<op> key=value…`. An op it does not know yet gets
//!   `bench unknown op=<op>`, which the xtask reports as skipped.
//!
//! Ops:
//!
//! - `stats`: `frame_max_us` and `frames` since the previous `stats`.
//! - `send <url>`: puts the URL in the bar and sends it (GET).
//! - `cancel`: cancels the request in flight.
//! - `scroll-end`: scrolls the response to its last line in
//!   `BENCH_SCROLL_STEPS` jumps, one per frame; acked after the frame that
//!   shows the last line (`line=<n>`).
//! - `close`: closes the response, dropping its body and index.
//! - `quit`.
//!
//! `send`, `cancel` and `close` are acked after the present of the next
//! frame, with the request state that frame shows (`bench op=cancel
//! state=cancelled`): the ack means the UI shows the result.
//!
//! After a `send`, the app also acks on its own, each after the present of
//! the frame that shows it: `first-lines` once the viewer shows its first
//! lines, and `formatted` once the whole body is indexed (`lines=<n>
//! layout=pretty|raw`).
//!
//! `KERUX_BENCH_RUNTIME=multi-thread` runs the engine's tokio runtime with 2
//! workers instead of the default current-thread one, to compare the two
//! (milestone 5).
//!
//! Without `KERUX_BENCH=1` none of this runs: the request view adds no
//! element, no thread reads stdin and `KERUX_BENCH_RUNTIME` is ignored.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::poll_fn;
use std::io::BufRead as _;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Poll, Waker};
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, Entity, FocusHandle, IntoElement, Styled as _, Window, canvas,
    deferred,
};
use kerux_http::Flavor;

use crate::RequestView;

/// Whether bench mode is on (`KERUX_BENCH=1`), read once.
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("KERUX_BENCH").is_some_and(|v| v == "1"))
}

/// The engine runtime's flavor: the default, or the one
/// `KERUX_BENCH_RUNTIME` picks in bench mode.
pub fn engine_flavor() -> Flavor {
    if !enabled() {
        return Flavor::default();
    }
    match std::env::var("KERUX_BENCH_RUNTIME").as_deref() {
        Ok("multi-thread") => Flavor::MultiThread { workers: 2 },
        Ok("current-thread") => Flavor::CurrentThread,
        _ => Flavor::default(),
    }
}

/// Records when `main` started, the fallback for the process start on
/// platforms where the OS creation time is not read (macOS).
pub fn mark_main_start() {
    main_start();
}

fn main_start() -> Instant {
    static MAIN_START: OnceLock<Instant> = OnceLock::new();
    *MAIN_START.get_or_init(Instant::now)
}

/// Frame timing state. GPUI renders and paints on the main thread only.
struct FrameClock {
    /// Start of the frame being drawn: the request view's `render`.
    start: Cell<Option<Instant>>,
    /// Longest frame since the last `bench:stats`.
    max: Cell<Duration>,
    /// Frames since the last `bench:stats`.
    frames: Cell<u64>,
    /// `first_frame_ms` was printed (or scheduled).
    first_frame_done: Cell<bool>,
    /// Ops acked after the next frame is presented, with extra fields.
    pending_acks: RefCell<Vec<(&'static str, String)>>,
}

thread_local! {
    static CLOCK: FrameClock = const {
        FrameClock {
            start: Cell::new(None),
            max: Cell::new(Duration::ZERO),
            frames: Cell::new(0),
            first_frame_done: Cell::new(false),
            pending_acks: RefCell::new(Vec::new()),
        }
    };
}

/// Called at the start of the request view's `render`: a frame begins.
pub fn frame_begin() {
    if enabled() {
        CLOCK.with(|c| c.start.set(Some(Instant::now())));
    }
}

/// An element that marks the end of the frame. It is painted last (a
/// deferred draw with the highest priority, after overlays), so the time
/// from `frame_begin` to its paint covers render, layout, prepaint and paint.
/// `url` is the URL input's focus handle: the first frame counts once it has
/// focus. `state` is the request state this frame shows.
pub fn frame_end(url: FocusHandle, state: &'static str) -> impl IntoElement {
    deferred(
        canvas(
            |_, _, _| {},
            move |_, _, window, cx| frame_painted(&url, state, window, cx),
        )
        .absolute()
        .size_0(),
    )
    .priority(usize::MAX)
}

fn frame_painted(url: &FocusHandle, state: &'static str, window: &Window, cx: &mut App) {
    let acks = CLOCK.with(|c| c.pending_acks.take());
    if !acks.is_empty() {
        // After the present of this frame, like `first_frame_ms`.
        cx.defer(move |_| {
            for (op, fields) in acks {
                if fields.is_empty() {
                    eprintln!("bench op={op} state={state}");
                } else {
                    eprintln!("bench op={op} state={state} {fields}");
                }
            }
        });
    }
    let report_first = CLOCK.with(|c| {
        if let Some(start) = c.start.take() {
            c.max.set(c.max.get().max(start.elapsed()));
            c.frames.set(c.frames.get() + 1);
        }
        let first = !c.first_frame_done.get() && url.is_focused(window);
        if first {
            c.first_frame_done.set(true);
        }
        first
    });
    if report_first {
        // Effects run when the window update that draws and presents this
        // frame ends: this prints after the present.
        cx.defer(|_| match since_process_start() {
            Some(age) => eprintln!("first_frame_ms={}", age.as_millis()),
            None => eprintln!("first_frame_ms={}", main_start().elapsed().as_millis()),
        });
    }
}

/// Takes the frame statistics since the previous call.
fn take_stats() -> (Duration, u64) {
    CLOCK.with(|c| (c.max.replace(Duration::ZERO), c.frames.replace(0)))
}

/// Acks `op` after the next frame is presented.
fn ack_after_next_frame(op: &'static str) {
    ack_after_next_frame_with(op, String::new());
}

/// Acks `op` with `fields` (`key=value …`) after the next frame is
/// presented. Does nothing outside bench mode.
pub(crate) fn ack_after_next_frame_with(op: &'static str, fields: String) {
    if enabled() {
        CLOCK.with(|c| c.pending_acks.borrow_mut().push((op, fields)));
    }
}

/// What the ops act on: the main window and its request view.
#[derive(Clone)]
struct Target {
    window: AnyWindowHandle,
    view: Entity<RequestView>,
}

/// Starts reading bench ops from stdin. Call once, after the window opens.
pub fn start(window: AnyWindowHandle, view: Entity<RequestView>, cx: &mut App) {
    let target = Target { window, view };
    let inbox = Arc::new(Inbox::default());
    let reader = inbox.clone();
    std::thread::Builder::new()
        .name("bench-stdin".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                match line {
                    Ok(line) => reader.push(line),
                    Err(_) => break,
                }
            }
            reader.close();
        })
        .expect("failed to start the bench stdin thread");

    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(line) = inbox.next().await {
            if let Some(op) = parse_op(&line) {
                cx.update(|cx| run_op(op, &target, cx));
            }
        }
    })
    .detach();
}

/// A bench op: `bench:<name> [args]`.
#[derive(Debug, PartialEq, Eq)]
struct Op<'a> {
    name: &'a str,
    args: &'a str,
}

fn parse_op(line: &str) -> Option<Op<'_>> {
    let rest = line.trim().strip_prefix("bench:")?;
    let (name, args) = rest.split_once(' ').unwrap_or((rest, ""));
    (!name.is_empty()).then(|| Op {
        name,
        args: args.trim(),
    })
}

fn run_op(op: Op<'_>, target: &Target, cx: &mut App) {
    match op.name {
        "send" => {
            ack_after_next_frame("send");
            let view = target.view.clone();
            let updated = target.window.update(cx, |_, window, cx| {
                view.update(cx, |view, cx| view.bench_send(op.args, window, cx));
            });
            if updated.is_err() {
                eprintln!("bench op=send state=no-window");
            }
        }
        "cancel" => {
            ack_after_next_frame("cancel");
            target.view.update(cx, |view, cx| view.bench_cancel(cx));
        }
        "scroll-end" => {
            // The view acks once the last jump is drawn.
            target.view.update(cx, |view, cx| view.bench_scroll_end(cx));
        }
        "close" => {
            ack_after_next_frame("close");
            target.view.update(cx, |view, cx| view.bench_close(cx));
        }
        "stats" => {
            let (max, frames) = take_stats();
            eprintln!(
                "bench op=stats frame_max_us={} frames={frames}",
                max.as_micros()
            );
        }
        "quit" => {
            eprintln!("bench op=quit");
            cx.quit();
        }
        name => eprintln!("bench unknown op={name}"),
    }
}

/// Lines from the stdin thread to the foreground task: a small async queue,
/// so the main thread sleeps until a line arrives instead of polling.
#[derive(Default)]
struct Inbox {
    state: Mutex<InboxState>,
}

#[derive(Default)]
struct InboxState {
    lines: VecDeque<String>,
    closed: bool,
    waker: Option<Waker>,
}

impl Inbox {
    fn push(&self, line: String) {
        let waker = {
            let mut state = self.state.lock().unwrap();
            state.lines.push_back(line);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn close(&self) {
        let waker = {
            let mut state = self.state.lock().unwrap();
            state.closed = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// The next line, or `None` once stdin is closed and drained.
    async fn next(&self) -> Option<String> {
        poll_fn(|task| {
            let mut state = self.state.lock().unwrap();
            if let Some(line) = state.lines.pop_front() {
                Poll::Ready(Some(line))
            } else if state.closed {
                Poll::Ready(None)
            } else {
                state.waker = Some(task.waker().clone());
                Poll::Pending
            }
        })
        .await
    }
}

/// Time since the OS created this process, where it can be read.
#[cfg(windows)]
fn since_process_start() -> Option<Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    fn ticks(t: FILETIME) -> u64 {
        (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
    }

    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user, mut now) = (zero, zero, zero, zero, zero);
    // SAFETY: the pseudo handle of the current process is always valid and
    // every pointer is to a live, writable FILETIME.
    let ok = unsafe {
        let ok = GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        );
        GetSystemTimePreciseAsFileTime(&mut now);
        ok
    };
    if ok == 0 {
        return None;
    }
    // FILETIME counts 100 ns intervals.
    let elapsed = ticks(now).checked_sub(ticks(created))?;
    Some(Duration::from_nanos(elapsed * 100))
}

/// Time since the OS created this process, where it can be read. Linux:
/// `/proc/self/stat` start time (clock ticks since boot, so 10 ms steps at
/// the usual 100 Hz) against `CLOCK_BOOTTIME`.
#[cfg(target_os = "linux")]
fn since_process_start() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let start_ticks = proc_start_ticks(&stat)?;
    // SAFETY: plain libc calls; `ts` is a live, writable timespec.
    let (hz, now) = unsafe {
        let hz = libc::sysconf(libc::_SC_CLK_TCK);
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        if libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) != 0 {
            return None;
        }
        (hz, ts)
    };
    let hz = u64::try_from(hz).ok().filter(|&hz| hz > 0)?;
    let start = Duration::from_nanos(start_ticks.checked_mul(1_000_000_000)? / hz);
    let now = Duration::new(
        u64::try_from(now.tv_sec).ok()?,
        u32::try_from(now.tv_nsec).ok()?,
    );
    now.checked_sub(start)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn since_process_start() -> Option<Duration> {
    None
}

/// Field 22 (`starttime`) of `/proc/<pid>/stat`. The command name (field 2)
/// is in parentheses and may hold spaces or parentheses, so fields are
/// counted from the last `)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn proc_start_ticks(stat: &str) -> Option<u64> {
    let after_comm = &stat[stat.rfind(')')? + 1..];
    // Fields after the command start at field 3 (state); starttime is 22.
    after_comm.split_whitespace().nth(22 - 3)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ops() {
        assert_eq!(
            parse_op("bench:stats"),
            Some(Op {
                name: "stats",
                args: ""
            })
        );
        assert_eq!(
            parse_op("bench:send  http://127.0.0.1:1/hang \r"),
            Some(Op {
                name: "send",
                args: "http://127.0.0.1:1/hang"
            })
        );
        assert_eq!(parse_op("bench:"), None);
        assert_eq!(parse_op("stats"), None);
    }

    #[test]
    fn reads_start_time_after_the_command_name() {
        // A command name with spaces and a parenthesis; starttime = 4242.
        let stat = "1234 (kerux (gui) x) S 1 1234 1234 0 -1 4194304 100 0 0 0 \
                    5 3 0 0 20 0 9 0 4242 123456 789 18446744073709551615";
        assert_eq!(proc_start_ticks(stat), Some(4242));
        assert_eq!(proc_start_ticks("1 (x) S 1"), None);
    }

    #[test]
    fn stats_reset_after_each_read() {
        CLOCK.with(|c| {
            c.max.set(Duration::from_micros(1500));
            c.frames.set(3);
        });
        assert_eq!(take_stats(), (Duration::from_micros(1500), 3));
        assert_eq!(take_stats(), (Duration::ZERO, 0));
    }
}
