//! Bench mode, for `cargo xtask perf-bench` (Phase 0, milestone 4).
//!
//! With `KERUX_BENCH=1` the app:
//!
//! - prints `first_frame_ms=<n>` to stderr once, measured from the OS process
//!   creation time to just after the present of the first frame in which the
//!   URL input has focus;
//! - times every frame of the window, from the start of the shell's `render` to
//!   the end of the frame's paint (just before the present, so vsync waits do
//!   not count);
//! - reads `bench:<op> [args]` lines from stdin and acks each on stderr with
//!   `bench op=<op> key=value…`. An op it does not know yet gets
//!   `bench unknown op=<op>`, which the xtask reports as skipped.
//!
//! Ops:
//!
//! - `stats`: `frame_max_us` and `frames` since the previous `stats`.
//! - `send <url>`: puts the URL in the bar and sends the active tab's
//!   request; without one, sends it as it is.
//! - `cancel`: cancels the request in flight.
//! - `scroll-end`: scrolls the response to its last line in
//!   `BENCH_SCROLL_STEPS` jumps, one per frame; acked after the frame that
//!   shows the last line (`line=<n>`).
//! - `close`: closes the response, dropping its body and index.
//! - `theme <system|light|dark>`, `new-tab`, `tab <index>` and `panel
//!   <collection|history>`: what `cargo xtask screenshot` captures.
//! - `open <folder>`: opens the collection in the folder; acked after the
//!   frame that shows its tree, with `requests=<n>` (0 when it did not
//!   open).
//! - `reopened`: waits for the collection the app reopened at start;
//!   `requests=<n> ms=<n>`, the time from process creation to the present of
//!   the frame that showed it. Without `ms` when there was none to reopen
//!   or it did not open.
//! - `request <path>`: shows the request at `path` of the open collection in
//!   a tab, as a click in the tree does.
//! - `scroll-tree`: expands every folder and scrolls the tree to its last
//!   row in `BENCH_SCROLL_STEPS` jumps, one per frame; acked after the frame
//!   that shows the last row (`rows=<n>`).
//! - `scale <percent> <window>`: draws the window as on a monitor with that
//!   scale (Windows only; `window` is its handle).
//! - `section <params|headers|body|auth>`: shows that section of the active tab.
//! - `response <body|headers|cookies|timings|tests>`: shows that tab of the
//!   response.
//! - `environment <stem>`: makes that environment of the open collection the
//!   active one.
//! - `environments`, `variables <folder>`: opens the dialog of the
//!   environments, or of the variables of the folder (none: the collection).
//! - `close-dialog`: closes it.
//! - `body <file>`: shows the file as the active tab's JSON body, in the
//!   Body section, with the focus in its editor at the start; `bytes=<n>`.
//! - `type <text>`: types each character of `text` (`a`–`z`, `0`–`9`) through GPUI's key
//!   dispatch, the next one once the frame that shows the previous one was
//!   presented. Acked after the last one with `keys=<n>`, the body's
//!   `bytes=<n>` (so that the keys are seen to reach it) and `p50_us`,
//!   `p95_us` and `max_us`: from just before a key is dispatched to just
//!   after the present of the frame that shows it (Q7).
//! - `quit`.
//!
//! All but `stats` and `quit` are acked after the present of the next
//! frame, with the request state that frame shows (`bench op=cancel
//! state=cancelled`): the ack means the UI shows the result.
//!
//! After a `send`, the app also acks on its own, each after the present of
//! the frame that shows it: `ended` once it ended, with or without a response
//! (its `state` says which; not after a `cancel`), `first-lines` once the
//! viewer shows its first lines, and `formatted` once the whole body is
//! indexed (`lines=<n> layout=pretty|raw`).
//!
//! `KERUX_BENCH_RUNTIME=multi-thread` runs the engine's tokio runtime with 2
//! workers instead of the default current-thread one, to compare the two
//! (milestone 5).
//!
//! The settings, the window state and the history are kept in the folder
//! `KERUX_BENCH_DATA` names, and nowhere without it.
//!
//! Without `KERUX_BENCH=1` none of this runs: the shell adds no element, no
//! thread reads stdin and both variables are ignored.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::poll_fn;
use std::io::BufRead as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Poll, Waker};
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, Context, Entity, FocusHandle, IntoElement, Styled as _, Window,
    canvas, deferred,
};
use kerux_core::app::ThemeChoice;
use kerux_http::Flavor;

use crate::request_view::{ResponseTab, Section};
use crate::{RequestView, Shell, shell::Panel};

/// Whether bench mode is on (`KERUX_BENCH=1`), read once.
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("KERUX_BENCH").is_some_and(|v| v == "1"))
}

/// Where bench mode keeps the app's files.
pub(crate) fn data_dir() -> Option<PathBuf> {
    std::env::var_os("KERUX_BENCH_DATA").map(PathBuf::from)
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
    /// Start of the frame being drawn: the shell's `render`.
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
    /// The collection reopened at start, for `reopened`.
    static REOPENED: RefCell<Reopened> = const { RefCell::new(Reopened::Unknown) };
    /// A `reopened` op waits for its answer.
    static REOPENED_WAITING: Cell<bool> = const { Cell::new(false) };
    /// The `type` op being run.
    static TYPING: RefCell<Option<Typing>> = const { RefCell::new(None) };
}

/// A `type` op: the keys left, and the time of each one typed.
struct Typing {
    window: AnyWindowHandle,
    /// The view typed in, whose body's size the ack gives.
    view: Entity<RequestView>,
    keys: VecDeque<char>,
    /// When the key whose frame is awaited was dispatched.
    sent: Option<Instant>,
    times: Vec<Duration>,
}

/// Where the collection reopened at start is.
enum Reopened {
    /// Not known yet whether there is one.
    Unknown,
    /// Loaded, with its request count (`None`: it did not open); the next
    /// frame shows it.
    Loaded(Option<usize>),
    /// Shown: the fields of the `reopened` ack.
    Shown(String),
}

/// Called at start: whether the app reopens a collection.
pub(crate) fn reopening(reopens: bool) {
    if enabled() && !reopens {
        REOPENED.set(Reopened::Shown("requests=0".into()));
    }
}

/// Called when the collection reopened at start has loaded, with its request
/// count, or `None` when it did not open.
pub(crate) fn reopened_loaded(requests: Option<usize>) {
    if enabled() {
        REOPENED.set(Reopened::Loaded(requests));
    }
}

/// Answers a `reopened` op that waits, once the frame that shows the
/// collection was presented.
fn reopened_shown(fields: String) {
    if REOPENED_WAITING.take() {
        eprintln!("bench op=reopened {fields}");
    }
    REOPENED.set(Reopened::Shown(fields));
}

/// Called at the start of the shell's `render`: a frame begins.
pub fn frame_begin() {
    if enabled() {
        CLOCK.with(|c| c.start.set(Some(Instant::now())));
    }
}

/// An element that marks the end of the frame. It is painted last (a
/// deferred draw with the highest priority, after overlays), so the time
/// from `frame_begin` to its paint covers render, layout, prepaint and paint.
/// `url` is the focus handle of the active tab's URL input: the first frame counts once it has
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
    let typed = TYPING.with_borrow_mut(|typing| typing.as_mut().and_then(|t| t.sent.take()));
    if let Some(sent) = typed {
        // After the present of this frame, which shows the key.
        cx.defer(move |cx| {
            let elapsed = sent.elapsed();
            TYPING.with_borrow_mut(|typing| {
                if let Some(typing) = typing {
                    typing.times.push(elapsed);
                }
            });
            type_next(state, cx);
        });
    }
    let reopened = REOPENED.with_borrow_mut(|reopened| match reopened {
        Reopened::Loaded(requests) => {
            let requests = *requests;
            *reopened = Reopened::Unknown;
            Some(requests)
        }
        _ => None,
    });
    if let Some(requests) = reopened {
        // After the present of this frame, like `first_frame_ms`.
        cx.defer(move |_| {
            let age = since_process_start().unwrap_or_else(|| main_start().elapsed());
            reopened_shown(match requests {
                Some(requests) => format!("requests={requests} ms={}", age.as_millis()),
                None => "requests=0".into(),
            });
        });
    }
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

/// Dispatches the next key of the `type` op, or acks it when none is left.
/// `state` is the request state the last frame showed.
fn type_next(state: &'static str, cx: &mut App) {
    let next = TYPING.with_borrow_mut(|typing| {
        let typing = typing.as_mut()?;
        let key = typing.keys.pop_front()?;
        typing.sent = Some(Instant::now());
        Some((typing.window, key))
    });
    let Some((window, key)) = next else {
        let Some(typing) = TYPING.take() else {
            return;
        };
        let (p50, p95, max) = percentiles(typing.times.clone());
        let bytes = typing.view.read(cx).body_bytes();
        eprintln!(
            "bench op=type state={state} keys={} bytes={bytes} p50_us={} p95_us={} max_us={}",
            typing.times.len(),
            p50.as_micros(),
            p95.as_micros(),
            max.as_micros()
        );
        return;
    };
    // `parse` takes static text: the keys `type` can send.
    const KEYS: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
    let keystroke = KEYS
        .find(key)
        .and_then(|at| gpui_kit::Keystroke::parse(&KEYS[at..at + 1]).ok());
    let dispatched = keystroke.is_some_and(|keystroke| {
        window
            .update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx))
            .is_ok()
    });
    if !dispatched {
        TYPING.take();
        eprintln!("bench op=type state=failed key={key:?}");
    }
}

/// The median, the 95th percentile (nearest rank) and the maximum of
/// `times`; zero when there are none.
fn percentiles(mut times: Vec<Duration>) -> (Duration, Duration, Duration) {
    if times.is_empty() {
        return Default::default();
    }
    times.sort();
    let rank = |p: usize| times[(times.len() * p).div_ceil(100).max(1) - 1];
    (rank(50), rank(95), times[times.len() - 1])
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

/// What the ops act on: the main window and its shell.
#[derive(Clone)]
struct Target {
    window: AnyWindowHandle,
    shell: Entity<Shell>,
}

impl Target {
    /// The request of the active tab.
    fn request(&self, cx: &App) -> Entity<RequestView> {
        self.shell.read(cx).active().clone()
    }

    /// Runs `change` on the shell and acks `op` after the next frame.
    fn change_shell(
        &self,
        op: &'static str,
        cx: &mut App,
        change: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>),
    ) {
        ack_after_next_frame(op);
        let updated = self.window.update(cx, |_, window, cx| {
            self.shell.update(cx, |shell, cx| {
                change(shell, window, cx);
                cx.notify();
            });
        });
        if updated.is_err() {
            eprintln!("bench op={op} state=no-window");
        }
    }
}

/// Starts reading bench ops from stdin. Call once, after the window opens.
pub fn start(window: AnyWindowHandle, shell: Entity<Shell>, cx: &mut App) {
    let target = Target { window, shell };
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
            let view = target.request(cx);
            let updated = target.window.update(cx, |_, window, cx| {
                view.update(cx, |view, cx| view.bench_send(op.args, window, cx));
            });
            if updated.is_err() {
                eprintln!("bench op=send state=no-window");
            }
        }
        "cancel" => {
            ack_after_next_frame("cancel");
            target
                .request(cx)
                .update(cx, |view, cx| view.bench_cancel(cx));
        }
        "scroll-end" => {
            // The view acks once the last jump is drawn.
            target
                .request(cx)
                .update(cx, |view, cx| view.bench_scroll_end(cx));
        }
        "close" => {
            ack_after_next_frame("close");
            target
                .request(cx)
                .update(cx, |view, cx| view.bench_close(cx));
        }
        "theme" => {
            let theme = match op.args {
                "light" => ThemeChoice::Light,
                "dark" => ThemeChoice::Dark,
                _ => ThemeChoice::System,
            };
            target.change_shell("theme", cx, |shell, window, cx| {
                shell.change_settings(|settings| settings.theme = theme, window, cx);
            });
        }
        "new-tab" => target.change_shell("new-tab", cx, Shell::new_tab),
        "tab" => {
            let index = op.args.parse().unwrap_or(0);
            target.change_shell("tab", cx, |shell, window, cx| {
                shell.activate_tab(index, window, cx);
            });
        }
        "open" => {
            let folder = op.args.to_owned();
            // The view acks once the tree is drawn.
            let updated = target.window.update(cx, |_, _, cx| {
                let view = target.shell.read(cx).collection_view().clone();
                view.update(cx, |view, cx| view.bench_open(&folder, cx));
            });
            if updated.is_err() {
                eprintln!("bench op=open state=no-window");
            }
        }
        "reopened" => {
            let shown = REOPENED.with_borrow(|reopened| match reopened {
                Reopened::Shown(fields) => Some(fields.clone()),
                _ => None,
            });
            match shown {
                Some(fields) => eprintln!("bench op=reopened {fields}"),
                None => REOPENED_WAITING.set(true),
            }
        }
        "request" => {
            let path = op.args.to_owned();
            target.change_shell("request", cx, |shell, window, cx| {
                shell.open_request(&path, true, window, cx);
            });
        }
        "section" => {
            let section = match op.args {
                "headers" => Section::Headers,
                "body" => Section::Body,
                "auth" => Section::Auth,
                _ => Section::Params,
            };
            ack_after_next_frame("section");
            target
                .request(cx)
                .update(cx, |view, cx| view.show_section(section, cx));
        }
        "response" => {
            let tab = ResponseTab::ALL
                .into_iter()
                .find(|tab| tab.id() == op.args)
                .unwrap_or(ResponseTab::Body);
            ack_after_next_frame("response");
            target
                .request(cx)
                .update(cx, |view, cx| view.show_response_tab(tab, cx));
        }
        "environment" => {
            let stem = op.args.to_owned();
            target.change_shell("environment", cx, |shell, _, cx| {
                let view = shell.collection_view().clone();
                view.update(cx, |view, cx| view.choose_environment(Some(&stem), cx));
            });
        }
        "environments" => target.change_shell("environments", cx, |shell, window, cx| {
            let view = shell.collection_view().clone();
            view.update(cx, |view, cx| view.edit_environments(window, cx));
        }),
        "variables" => {
            let dir = op.args.to_owned();
            target.change_shell("variables", cx, |shell, window, cx| {
                let view = shell.collection_view().clone();
                view.update(cx, |view, cx| view.edit_variables(&dir, window, cx));
            });
        }
        "close-dialog" => target.change_shell("close-dialog", cx, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.close_dialog(cx);
            cx.notify();
        }),
        "body" => {
            let path = PathBuf::from(op.args);
            let view = target.request(cx);
            let window = target.window;
            cx.spawn(async move |cx: &mut AsyncApp| {
                let read = cx
                    .background_executor()
                    .spawn(async move { std::fs::read_to_string(path) })
                    .await;
                let Ok(text) = read else {
                    eprintln!("bench op=body state=unreadable");
                    return;
                };
                let shown = cx.update(|cx| {
                    window.update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| view.bench_body(text, window, cx));
                    })
                });
                if shown.is_err() {
                    eprintln!("bench op=body state=no-window");
                }
            })
            .detach();
        }
        "type" => {
            TYPING.set(Some(Typing {
                window: target.window,
                view: target.request(cx),
                keys: op.args.chars().collect(),
                sent: None,
                times: Vec::new(),
            }));
            type_next("idle", cx);
        }
        "scroll-tree" => {
            let view = target.shell.read(cx).collection_view().clone();
            view.update(cx, |view, cx| view.bench_scroll_tree(cx));
        }
        "panel" => {
            let panel = match op.args {
                "history" => Panel::History,
                _ => Panel::Collection,
            };
            target.change_shell("panel", cx, |shell, _, cx| shell.show_panel(panel, cx));
        }
        #[cfg(windows)]
        "scale" => {
            if set_scale(op.args) {
                ack_after_next_frame("scale");
                target.shell.update(cx, |_, cx| cx.notify());
            } else {
                eprintln!("bench op=scale state=failed");
            }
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

/// Sends the window what Windows sends it when it moves to a monitor of
/// another scale: `args` is `<percent> <window handle>`. The window keeps its
/// logical size.
#[cfg(windows)]
fn set_scale(args: &str) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, GetWindowThreadProcessId, SendMessageW, WM_DPICHANGED,
    };

    thread_local! {
        /// The scale the last op asked for, in percent.
        static SCALE: Cell<Option<i32>> = const { Cell::new(None) };
    }

    let Some((percent, window)) = args.split_once(' ') else {
        return false;
    };
    let (Ok(percent), Ok(window)) = (percent.parse::<i32>(), window.parse::<isize>()) else {
        return false;
    };
    let window = window as windows_sys::Win32::Foundation::HWND;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let mut process = 0;
    // SAFETY: both calls accept any handle value, and the pointers are to
    // live, writable locals.
    let found = unsafe {
        GetWindowThreadProcessId(window, &mut process);
        GetWindowRect(window, &mut rect)
    };
    // Only a window of this process can read the pointer sent below.
    if found == 0 || process != std::process::id() || !(50..=400).contains(&percent) {
        return false;
    }
    // SAFETY: the handle is a live window.
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window) };
    let now = SCALE.get().unwrap_or(dpi as i32 * 100 / 96);
    rect.right = rect.left + (rect.right - rect.left) * percent / now;
    rect.bottom = rect.top + (rect.bottom - rect.top) * percent / now;
    SCALE.set(Some(percent));
    let dpi = (percent * 96 / 100) as usize;
    // From another thread, so that it is handled by the event loop and not
    // inside this op, which has the app borrowed. (It cannot be posted.)
    let window = window as isize;
    std::thread::spawn(move || {
        // SAFETY: a window of this process; `rect` outlives the call, which
        // returns once the message is handled.
        unsafe {
            SendMessageW(
                window as windows_sys::Win32::Foundation::HWND,
                WM_DPICHANGED,
                dpi | (dpi << 16),
                &raw const rect as isize,
            )
        };
    });
    true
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
