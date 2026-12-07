//! The JUnit XML report, as Jenkins and GitLab read it: a suite per folder,
//! a test case per request.
//!
//! - Jenkins reads only the first `<failure>` of a test case: one holds
//!   every failed assert of its request.
//! - GitLab tells test cases apart by suite, class and name, and display
//!   names can repeat: the class is the request's path.
//! - Jenkins's schema takes at most three decimals in a suite's time.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use kerux_core::run::{Event, Outcome, Report, Run, Summary};

/// Keeps what came of each request until the run ends: a suite starts with
/// its totals.
pub struct Reporter {
    started: Instant,
    cases: Vec<(Report, Duration)>,
}

impl Reporter {
    pub fn new() -> Self {
        Reporter {
            started: Instant::now(),
            cases: Vec::new(),
        }
    }

    pub fn event(&mut self, event: &Event<'_>) {
        match event {
            Event::Started { .. } => self.started = Instant::now(),
            Event::Received { .. } => {}
            Event::Finished(report) => {
                let time = match &report.outcome {
                    Outcome::Response { total, .. } => *total,
                    // How long a timeout took.
                    Outcome::Error(_) => self.started.elapsed(),
                };
                self.cases.push(((*report).clone(), time));
            }
        }
    }

    /// The report of `run`, which ended with `summary`. The requests that
    /// `--bail` left out are skipped tests.
    pub fn xml(&self, collection: &str, run: &Run<'_>, summary: &Summary) -> String {
        let mut suites: Vec<Suite<'_>> = Vec::new();
        for (report, time) in &self.cases {
            suite(&mut suites, &report.path).add(report, *time);
        }
        for (path, request) in run.requests().skip(self.cases.len()) {
            suite(&mut suites, path).skip(path, &request.name);
        }

        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let _ = writeln!(
            out,
            "<testsuites name=\"{}\" tests=\"{}\" failures=\"{}\" errors=\"{}\" time=\"{}\">",
            escape(collection),
            suites.iter().map(|suite| suite.tests).sum::<usize>(),
            suites.iter().map(|suite| suite.failures).sum::<usize>(),
            suites.iter().map(|suite| suite.errors).sum::<usize>(),
            seconds(summary.elapsed),
        );
        for suite in &suites {
            let _ = writeln!(
                out,
                "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" errors=\"{}\" \
                 skipped=\"{}\" time=\"{}\">\n{}  </testsuite>",
                // The top level has no path.
                escape(if suite.folder.is_empty() {
                    collection
                } else {
                    suite.folder
                }),
                suite.tests,
                suite.failures,
                suite.errors,
                suite.skipped,
                seconds(suite.time),
                suite.cases,
            );
        }
        out + "</testsuites>\n"
    }
}

/// The requests right inside one folder.
#[derive(Default)]
struct Suite<'a> {
    /// Its path inside the collection; empty for the top level.
    folder: &'a str,
    tests: usize,
    failures: usize,
    errors: usize,
    skipped: usize,
    time: Duration,
    /// The `<testcase>` elements.
    cases: String,
}

/// The suite of the request at `path`, added if it is the folder's first:
/// subfolders can come between the requests of a folder.
fn suite<'s, 'a>(suites: &'s mut Vec<Suite<'a>>, path: &'a str) -> &'s mut Suite<'a> {
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let at = suites
        .iter()
        .position(|suite| suite.folder == folder)
        .unwrap_or_else(|| {
            suites.push(Suite {
                folder,
                ..Suite::default()
            });
            suites.len() - 1
        });
    &mut suites[at]
}

impl Suite<'_> {
    fn add(&mut self, report: &Report, time: Duration) {
        self.time += time;
        let request = format!("{} {}", report.method, report.url);
        let problem = match &report.outcome {
            Outcome::Response {
                status,
                reason,
                tests,
                ..
            } => {
                let failed: Vec<String> = tests
                    .iter()
                    .filter_map(|test| Some(format!("{}: {}", test.name, test.failure.as_ref()?)))
                    .collect();
                let message = match &failed[..] {
                    [] => None,
                    [one] => Some(one.clone()),
                    _ => Some(format!(
                        "{} of {} asserts failed",
                        failed.len(),
                        tests.len()
                    )),
                };
                message.map(|message| {
                    self.failures += 1;
                    let status = format!("{status} {reason}");
                    let text = format!("{request}  {}\n{}", status.trim_end(), failed.join("\n"));
                    element("failure", "assert", &message, &text)
                })
            }
            Outcome::Error(why) => {
                self.errors += 1;
                let text = format!("{request}\n{why}");
                Some(element("error", "request", why, &text))
            }
        };
        self.case(&report.path, &report.name, time, problem.as_deref());
    }

    fn skip(&mut self, path: &str, name: &str) {
        self.skipped += 1;
        let skipped = "<skipped message=\"not run: an earlier request failed\"/>";
        self.case(path, name, Duration::ZERO, Some(skipped));
    }

    fn case(&mut self, path: &str, name: &str, time: Duration, child: Option<&str>) {
        self.tests += 1;
        // Jenkins takes what is before the last dot as the package, and
        // groups by it: `users` and `create-user`.
        let class = path.strip_suffix(".toml").unwrap_or(path).replace('/', ".");
        let _ = write!(
            self.cases,
            "    <testcase classname=\"{}\" name=\"{}\" time=\"{}\"",
            escape(&class),
            escape(name),
            seconds(time),
        );
        match child {
            None => self.cases.push_str("/>\n"),
            Some(child) => {
                let _ = writeln!(self.cases, ">\n      {child}\n    </testcase>");
            }
        }
    }
}

fn element(tag: &str, kind: &str, message: &str, text: &str) -> String {
    // Line breaks stay as they are in text.
    let text = escape(text).replace("&#10;", "\n");
    format!(
        "<{tag} type=\"{kind}\" message=\"{}\">{text}</{tag}>",
        escape(message)
    )
}

fn seconds(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64())
}

/// `text` for an attribute in double quotes. What a response repeats can
/// hold characters that XML 1.0 does not allow, not even escaped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // A parser turns these into spaces, or drops `\r`.
            '\t' | '\n' | '\r' => {
                let _ = write!(out, "&#{};", u32::from(c));
            }
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => out.push('\u{fffd}'),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped() {
        assert_eq!(
            escape("<a b=\"1\">&amp;\t\r\n\0\x1b[0m\u{ffff}ñ"),
            "&lt;a b=&quot;1&quot;&gt;&amp;amp;&#9;&#13;&#10;\u{fffd}\u{fffd}[0m\u{fffd}ñ"
        );
        assert_eq!(
            element("error", "request", "a\nb", "a\n&#10;"),
            "<error type=\"request\" message=\"a&#10;b\">a\n&amp;#10;</error>"
        );
    }

    #[test]
    fn times_are_seconds_with_three_decimals() {
        assert_eq!(seconds(Duration::from_micros(1_234_567)), "1.235");
        assert_eq!(seconds(Duration::from_secs(4000)), "4000.000");
    }
}
