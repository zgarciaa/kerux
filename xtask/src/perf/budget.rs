//! The budget of [docs/ROADMAP.md](../../../docs/ROADMAP.md#budget-a-requirement-not-a-goal)
//! and the check that turns measurements into a verdict and an exit code.
//!
//! Memory and sizes are in MiB (1024 × 1024 bytes), like Task Manager and
//! brizna.

use std::fmt;

pub const MIB: f64 = 1024.0 * 1024.0;

/// Idle, one window: ≤ 60 MB of private resident memory (private working
/// set on Windows, `smaps_rollup` private on Linux). RSS is recorded next to
/// it; Gate 1 moved the line off RSS (Phase 0 milestone 8).
pub const IDLE_PRIVATE_MIB: Limit = Limit::AtMost(60.0);
/// A 10 MB JSON response in the viewer: ≤ 150 MB RSS.
pub const LARGE_JSON_RSS_MIB: Limit = Limit::AtMost(150.0);
/// Cold start to a usable window, median of the launches: < 300 ms.
pub const FIRST_FRAME_MS: Limit = Limit::Below(300.0);
/// Release GUI binary: < 40 MB.
pub const GUI_BINARY_MIB: Limit = Limit::Below(40.0);
/// Longest frame while a request runs, is cancelled, or a large response
/// loads and scrolls: < 16 ms.
pub const FRAME_MS: Limit = Limit::Below(16.0);
/// Typing in the body editor with a 1 MB body, key event to present, p95 of
/// 200 keystrokes: < 16 ms (Q7).
pub const TYPING_P95_MS: Limit = Limit::Below(16.0);
/// The UI shows a cancel within 50 ms (Phase 0 gate).
pub const CANCEL_ACK_MS: Limit = Limit::AtMost(50.0);
/// `kerux run` vs curl, mean per request over 1,000 requests on one
/// connection, startup paid once on each side: < 5 ms (Q8).
pub const CLI_OVERHEAD_MS: Limit = Limit::Below(5.0);
/// Loading a generated collection of 1,000 requests, median: < 200 ms.
/// A criterion of Phase 1 milestone 5, not a row of the roadmap's budget
/// (it becomes one only if Phase 2's idle measurement needs it).
pub const LOAD_COLLECTION_MS: Limit = Limit::Below(200.0);

/// A budget line's limit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Limit {
    /// `value <= limit` passes.
    AtMost(f64),
    /// `value < limit` passes.
    Below(f64),
}

impl Limit {
    pub fn allows(self, value: f64) -> bool {
        match self {
            Limit::AtMost(limit) => value <= limit,
            Limit::Below(limit) => value < limit,
        }
    }
}

/// One line of the report.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub metric: String,
    /// `None`: not measured (the op it needs was skipped).
    pub value: Option<f64>,
    pub unit: &'static str,
    /// `None`: recorded for context, not checked.
    pub limit: Option<Limit>,
    /// Why the value is missing, or anything worth reading next to it.
    pub note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Over,
    Skipped,
    Info,
}

impl Line {
    /// A line checked against `limit`.
    pub fn checked(
        metric: impl Into<String>,
        value: f64,
        unit: &'static str,
        limit: Limit,
    ) -> Self {
        Line {
            metric: metric.into(),
            value: Some(value),
            unit,
            limit: Some(limit),
            note: String::new(),
        }
    }

    /// A line recorded for context only.
    pub fn info(metric: impl Into<String>, value: f64, unit: &'static str) -> Self {
        Line {
            metric: metric.into(),
            value: Some(value),
            unit,
            limit: None,
            note: String::new(),
        }
    }

    /// A line that could not be measured; `limit` is `None` for one that is
    /// only recorded.
    pub fn skipped(
        metric: impl Into<String>,
        unit: &'static str,
        limit: impl Into<Option<Limit>>,
        why: impl Into<String>,
    ) -> Self {
        Line {
            metric: metric.into(),
            value: None,
            unit,
            limit: limit.into(),
            note: why.into(),
        }
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    pub fn verdict(&self) -> Verdict {
        match (self.value, self.limit) {
            (None, _) => Verdict::Skipped,
            (Some(_), None) => Verdict::Info,
            (Some(value), Some(limit)) if limit.allows(value) => Verdict::Pass,
            (Some(_), Some(_)) => Verdict::Over,
        }
    }
}

/// Whether any line is over budget: perf-bench then exits 1. Skipped and
/// informational lines never fail the run.
pub fn over_budget(lines: &[Line]) -> bool {
    lines.iter().any(|line| line.verdict() == Verdict::Over)
}

/// Median of `samples` (the mean of the two middle ones for an even count).
pub fn median(samples: &[f64]) -> Option<f64> {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(sorted[n / 2]),
        _ => Some((sorted[n / 2 - 1] + sorted[n / 2]) / 2.0),
    }
}

pub fn max(samples: &[f64]) -> Option<f64> {
    samples.iter().copied().reduce(f64::max)
}

fn number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e12 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Limit::AtMost(limit) => write!(f, "<= {}", number(*limit)),
            Limit::Below(limit) => write!(f, "< {}", number(*limit)),
        }
    }
}

/// The report table: metric, value, budget, verdict, note.
pub fn table(lines: &[Line]) -> String {
    let rows: Vec<[String; 5]> = lines
        .iter()
        .map(|line| {
            let value = line.value.map_or_else(
                || "-".to_owned(),
                |v| format!("{} {}", number(v), line.unit),
            );
            let budget = line
                .limit
                .map_or_else(|| "-".to_owned(), |l| format!("{l} {}", line.unit));
            let verdict = match line.verdict() {
                Verdict::Pass => "ok",
                Verdict::Over => "OVER",
                Verdict::Skipped => "skipped",
                Verdict::Info => "info",
            };
            [
                line.metric.clone(),
                value,
                budget,
                verdict.to_owned(),
                line.note.clone(),
            ]
        })
        .collect();
    let header = ["metric", "value", "budget", "verdict", ""].map(str::to_owned);
    let mut widths = [0; 4];
    for row in std::iter::once(&header).chain(&rows) {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    for row in std::iter::once(&header).chain(&rows) {
        let mut line = String::from("  ");
        for (w, cell) in widths.iter().zip(row) {
            line.push_str(&format!("{cell:<w$}   "));
        }
        line.push_str(&row[4]);
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_their_boundaries() {
        assert!(Limit::AtMost(60.0).allows(60.0));
        assert!(!Limit::AtMost(60.0).allows(60.01));
        assert!(Limit::Below(300.0).allows(299.9));
        assert!(!Limit::Below(300.0).allows(300.0));
    }

    #[test]
    fn startup_median_over_budget_fails_the_run() {
        // 20 fake launches: the median is 305 ms although most are fast.
        let mut samples = vec![200.0; 9];
        samples.extend([305.0, 305.0, 310.0, 320.0, 330.0, 340.0, 350.0]);
        samples.extend([360.0, 370.0, 380.0, 390.0]);
        let median = median(&samples).unwrap();
        assert_eq!(median, 305.0);
        let lines = [Line::checked(
            "first frame, median",
            median,
            "ms",
            FIRST_FRAME_MS,
        )];
        assert_eq!(lines[0].verdict(), Verdict::Over);
        assert!(over_budget(&lines));
    }

    #[test]
    fn startup_within_budget_passes_even_with_a_slow_max() {
        let samples = [180.0, 190.0, 200.0, 210.0, 900.0];
        let lines = [
            Line::checked(
                "first frame, median",
                median(&samples).unwrap(),
                "ms",
                FIRST_FRAME_MS,
            ),
            Line::info("first frame, max", max(&samples).unwrap(), "ms"),
        ];
        assert!(!over_budget(&lines));
    }

    #[test]
    fn idle_memory_over_budget_fails_the_run() {
        // The strictest of several samples is checked.
        let samples = [58.0, 61.5, 59.0];
        let line = Line::checked(
            "idle private",
            max(&samples).unwrap(),
            "MiB",
            IDLE_PRIVATE_MIB,
        );
        assert_eq!(line.verdict(), Verdict::Over);
        assert!(over_budget(&[line]));
    }

    #[test]
    fn skipped_and_info_lines_never_fail() {
        let lines = [
            Line::skipped(
                "cancel ack",
                "ms",
                CANCEL_ACK_MS,
                "op `cancel` not answered",
            ),
            Line::info("idle RSS", 999.0, "MiB"),
            Line::checked("binary", 12.0, "MiB", GUI_BINARY_MIB),
        ];
        assert_eq!(lines[0].verdict(), Verdict::Skipped);
        assert_eq!(lines[1].verdict(), Verdict::Info);
        assert!(!over_budget(&lines));
    }

    #[test]
    fn median_of_even_and_empty_samples() {
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(median(&[]), None);
    }

    #[test]
    fn table_shows_verdicts() {
        let text = table(&[
            Line::checked("idle private", 61.0, "MiB", IDLE_PRIVATE_MIB),
            Line::skipped("cancel ack", "ms", CANCEL_ACK_MS, "not answered"),
        ]);
        assert!(text.contains("OVER"));
        assert!(text.contains("<= 60 MiB"));
        assert!(text.contains("skipped"));
        assert!(text.contains("not answered"));
    }
}
