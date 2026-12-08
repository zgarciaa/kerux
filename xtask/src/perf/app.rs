//! Drives `kerux-gui` in bench mode: launches it with `KERUX_BENCH=1`, sends
//! `bench:<op>` lines on its stdin and reads its acks from stderr.

use std::fmt;
use std::io::{self, BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::mem::{self, Mem};

/// How long an op may take to be acked before it is `skipped`.
pub const OP_TIMEOUT: Duration = Duration::from_secs(2);
/// The same, for ops that wait on the network.
pub const NETWORK_OP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a launch may take to print `first_frame_ms`.
pub const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(20);

/// The answer to an op.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// `bench op=<op> key=value…`, `latency` after the op was written.
    Ack {
        fields: Vec<(String, String)>,
        latency: Duration,
    },
    Skipped(SkipReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// The app answered `bench unknown op=<op>`: not implemented yet.
    Unknown,
    /// No ack within the timeout.
    Timeout(Duration),
    /// Not sent, because an op it depends on was skipped.
    Dependency,
    /// The app exited.
    Exited,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkipReason::Unknown => write!(f, "the app does not know this op yet"),
            SkipReason::Timeout(t) => write!(f, "no ack in {} s", t.as_secs()),
            SkipReason::Dependency => write!(f, "an op it needs was skipped"),
            SkipReason::Exited => write!(f, "the app exited"),
        }
    }
}

impl Reply {
    pub fn is_ack(&self) -> bool {
        matches!(self, Reply::Ack { .. })
    }

    /// A numeric field of the ack.
    pub fn field(&self, key: &str) -> Option<f64> {
        match self {
            Reply::Ack { fields, .. } => fields
                .iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, v)| v.parse().ok()),
            Reply::Skipped(_) => None,
        }
    }

    /// A text field of the ack.
    pub fn text(&self, key: &str) -> Option<&str> {
        match self {
            Reply::Ack { fields, .. } => fields
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str()),
            Reply::Skipped(_) => None,
        }
    }

    pub fn latency(&self) -> Option<Duration> {
        match self {
            Reply::Ack { latency, .. } => Some(*latency),
            Reply::Skipped(_) => None,
        }
    }
}

impl fmt::Display for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reply::Ack { fields, latency } => {
                write!(f, "ack in {:.1} ms", latency.as_secs_f64() * 1000.0)?;
                for (k, v) in fields {
                    write!(f, " {k}={v}")?;
                }
                Ok(())
            }
            Reply::Skipped(why) => write!(f, "skipped ({why})"),
        }
    }
}

/// What a stderr line of the app means to the bench.
#[derive(Debug, PartialEq)]
enum Event {
    FirstFrame(u64),
    Ack {
        op: String,
        fields: Vec<(String, String)>,
    },
    Unknown(String),
    Other,
}

fn parse_line(line: &str) -> Event {
    let line = line.trim();
    if let Some(ms) = line.strip_prefix("first_frame_ms=") {
        return ms.parse().map_or(Event::Other, Event::FirstFrame);
    }
    if let Some(op) = line.strip_prefix("bench unknown op=") {
        return Event::Unknown(op.to_owned());
    }
    let Some(rest) = line.strip_prefix("bench ") else {
        return Event::Other;
    };
    let mut fields: Vec<(String, String)> = rest
        .split_whitespace()
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    match fields.first() {
        Some((k, _)) if k == "op" => {
            let (_, op) = fields.remove(0);
            Event::Ack { op, fields }
        }
        _ => Event::Other,
    }
}

/// A running `kerux-gui` in bench mode. Killed on drop if still running.
pub struct BenchApp {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    /// Lines that were not bench lines, shown when something goes wrong.
    other: Vec<String>,
}

impl BenchApp {
    /// `data` is the folder where the app keeps its settings, state and
    /// history in bench mode (`KERUX_BENCH_DATA`), instead of the user's.
    pub fn launch(bin: &Path, data: &Path) -> io::Result<Self> {
        Self::launch_with(bin, data, None)
    }

    /// [`launch`](Self::launch) with one more environment variable.
    pub fn launch_with(bin: &Path, data: &Path, env: Option<(&str, String)>) -> io::Result<Self> {
        let mut child = Command::new(bin)
            .envs(env)
            .env("KERUX_BENCH", "1")
            .env("KERUX_BENCH_DATA", data)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take();
        let stderr = child.stderr.take().expect("stderr is piped");
        let (tx, lines) = mpsc::channel();
        std::thread::Builder::new()
            .name("bench-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines() {
                    let Ok(line) = line else { break };
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            })?;
        Ok(BenchApp {
            child,
            stdin,
            lines,
            other: Vec::new(),
        })
    }

    /// The process id.
    #[cfg(windows)]
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Reads lines until `pick` accepts an event or `timeout` passes.
    fn wait_for<T>(
        &mut self,
        timeout: Duration,
        mut pick: impl FnMut(Event) -> Option<T>,
    ) -> Result<T, SkipReason> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => match parse_line(&line) {
                    Event::Other => self.other.push(line),
                    event => {
                        if let Some(found) = pick(event) {
                            return Ok(found);
                        }
                    }
                },
                Err(RecvTimeoutError::Timeout) => return Err(SkipReason::Timeout(timeout)),
                Err(RecvTimeoutError::Disconnected) => return Err(SkipReason::Exited),
            }
        }
    }

    /// Waits for `first_frame_ms=<n>`.
    pub fn first_frame_ms(&mut self) -> Result<u64, SkipReason> {
        self.wait_for(FIRST_FRAME_TIMEOUT, |event| match event {
            Event::FirstFrame(ms) => Some(ms),
            _ => None,
        })
    }

    /// Sends `bench:<op> [args]` and waits for its ack.
    pub fn op(&mut self, op: &str, args: &str, timeout: Duration) -> Reply {
        let line = if args.is_empty() {
            format!("bench:{op}\n")
        } else {
            format!("bench:{op} {args}\n")
        };
        let sent = Instant::now();
        let written = self
            .stdin
            .as_mut()
            .is_some_and(|stdin| stdin.write_all(line.as_bytes()).and(stdin.flush()).is_ok());
        if !written {
            return Reply::Skipped(SkipReason::Exited);
        }
        self.ack_since(op, sent, timeout)
    }

    /// Waits for an ack the app sends on its own (`formatted` after a
    /// `send`), timed from `since`.
    pub fn ack_since(&mut self, op: &str, since: Instant, timeout: Duration) -> Reply {
        let result = self.wait_for(timeout, |event| match event {
            Event::Ack { op: acked, fields } if acked == op => Some(Some(fields)),
            Event::Unknown(unknown) if unknown == op => Some(None),
            _ => None,
        });
        match result {
            Ok(Some(fields)) => Reply::Ack {
                fields,
                latency: since.elapsed(),
            },
            Ok(None) => Reply::Skipped(SkipReason::Unknown),
            Err(why) => Reply::Skipped(why),
        }
    }

    /// The largest of `count` memory samples `every` apart.
    pub fn memory(&self, count: usize, every: Duration) -> Option<Mem> {
        let mut found: Option<Mem> = None;
        for i in 0..count {
            if i > 0 {
                std::thread::sleep(every);
            }
            if let Some(sample) = mem::of(&self.child) {
                found = Some(found.map_or(sample, |m| m.max(sample)));
            }
        }
        found
    }

    /// The last stderr lines that were not bench lines.
    pub fn other_lines(&self) -> &[String] {
        let start = self.other.len().saturating_sub(20);
        &self.other[start..]
    }

    /// Asks the app to quit (`bench:quit`) and waits for it; kills it after
    /// 5 s.
    pub fn quit(mut self) {
        let _ = self.op("quit", "", OP_TIMEOUT);
        self.stdin = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Drop kills it.
    }
}

impl Drop for BenchApp {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn parses_app_lines() {
        assert_eq!(parse_line("first_frame_ms=187"), Event::FirstFrame(187));
        assert_eq!(
            parse_line("bench op=stats frame_max_us=4211 frames=3\r"),
            Event::Ack {
                op: "stats".into(),
                fields: kv(&[("frame_max_us", "4211"), ("frames", "3")]),
            }
        );
        assert_eq!(
            parse_line("bench unknown op=send"),
            Event::Unknown("send".into())
        );
        assert_eq!(parse_line("[WARN] something"), Event::Other);
        assert_eq!(parse_line("bench frames=3"), Event::Other);
    }

    #[test]
    fn reply_fields() {
        let reply = Reply::Ack {
            fields: kv(&[("frame_max_us", "4211"), ("state", "sent")]),
            latency: Duration::from_millis(3),
        };
        assert_eq!(reply.field("frame_max_us"), Some(4211.0));
        assert_eq!(reply.field("state"), None);
        assert_eq!(reply.field("missing"), None);
        assert_eq!(reply.text("state"), Some("sent"));
        assert_eq!(reply.text("missing"), None);
        assert_eq!(Reply::Skipped(SkipReason::Unknown).field("x"), None);
    }
}
