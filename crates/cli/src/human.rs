//! The output for people: each request with its asserts as it runs, then
//! the totals. Plain ASCII marks: a Windows pipe may not be UTF-8.

use std::io::{self, Write as _};
use std::time::Duration;

use kerux_core::run::{Event, Outcome, Report, Summary};

const GREEN: &str = "32";
const RED: &str = "31";
const BOLD: &str = "1";

pub struct Reporter {
    color: bool,
}

impl Reporter {
    pub fn new(color: bool) -> Self {
        Reporter { color }
    }

    /// The path goes out before the request is sent, so that one that hangs
    /// can be told.
    pub fn event(&mut self, event: &Event<'_>) {
        match event {
            Event::Started { path, .. } => print(&format!("{}\n", self.paint(BOLD, path))),
            Event::Received { .. } => {}
            Event::Finished(report) => print(&self.report(report)),
        }
    }

    pub fn summary(&self, summary: &Summary) {
        print(&self.totals(summary));
    }

    fn report(&self, report: &Report) -> String {
        let mut out = format!("  {} {}", report.method, report.url);
        match &report.outcome {
            Outcome::Response {
                status,
                reason,
                total,
                tests,
            } => {
                let status = format!("{status} {reason}");
                out += &format!("  {}  {}\n", status.trim_end(), millis(*total));
                for test in tests {
                    match &test.failure {
                        None => self.line(&mut out, GREEN, "pass", &test.name),
                        Some(why) => {
                            self.line(&mut out, RED, "FAIL", &format!("{}: {why}", test.name));
                        }
                    }
                }
            }
            Outcome::Error(why) => {
                out.push('\n');
                self.line(&mut out, RED, "ERROR", why);
            }
        }
        out
    }

    fn totals(&self, summary: &Summary) -> String {
        let requests = summary.passed + summary.failed + summary.not_run;
        let mut out = format!(
            "\n{}: {}",
            count(requests, "request"),
            self.passed_failed(summary.passed, summary.failed)
        );
        if summary.not_run > 0 {
            out += &format!(", {} not run", summary.not_run);
        }
        out += &format!(
            "  {}\n{}: {}\n",
            millis(summary.elapsed),
            count(summary.asserts_passed + summary.asserts_failed, "assert"),
            self.passed_failed(summary.asserts_passed, summary.asserts_failed)
        );
        out
    }

    fn passed_failed(&self, passed: usize, failed: usize) -> String {
        let failed_text = format!("{failed} failed");
        if failed > 0 {
            format!("{passed} passed, {}", self.paint(RED, &failed_text))
        } else {
            format!("{passed} passed, {failed_text}")
        }
    }

    /// `mark` and `text`, whose own line breaks stay indented.
    fn line(&self, out: &mut String, color: &str, mark: &str, text: &str) {
        let mark = self.paint(color, &format!("{mark:<5}"));
        let text = text.replace('\n', "\n          ");
        *out += &format!("    {mark} {text}\n");
    }

    fn paint(&self, color: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{color}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
}

pub fn count(n: usize, what: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {what}{plural}")
}

fn millis(duration: Duration) -> String {
    format!("{:.1} ms", duration.as_secs_f64() * 1000.0)
}

/// Writes to stdout. A reader that closed it (`kerux run | head`) does not
/// stop the run: its exit code still counts.
pub fn print(text: &str) {
    let mut stdout = io::stdout().lock();
    let _ = stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush());
}

#[cfg(test)]
mod tests {
    use kerux_core::asserts::{Failure, TestResult};

    use super::*;

    #[test]
    fn color_marks_results_and_nothing_else() {
        let test = |name: &str, failure| TestResult {
            name: name.into(),
            failure,
        };
        let report = Report {
            path: "a.toml".into(),
            name: "A".into(),
            method: "GET".into(),
            url: "http://x/".into(),
            outcome: Outcome::Response {
                status: 299,
                reason: String::new(),
                total: Duration::from_micros(1250),
                tests: vec![
                    test("one", None),
                    test("two", Some(Failure::Error("bad\nvery".into()))),
                ],
            },
        };
        assert_eq!(
            Reporter::new(true).report(&report),
            "  GET http://x/  299  1.2 ms\n    \x1b[32mpass \x1b[0m one\n    \
             \x1b[31mFAIL \x1b[0m two: bad\n          very\n"
        );
        assert!(!Reporter::new(false).report(&report).contains('\x1b'));
    }
}
