//! What the response pane says of a response besides its body: the summary
//! bar, its cookies, timings and sizes, and how its tests went.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::asserts::TestResult;
use crate::cookie::{Cookie, SameSite};
use crate::http::Response;

/// The class of a status, which gives its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusClass {
    /// `1xx`, and the codes outside `100`–`599`.
    Other,
    Success,
    Redirect,
    ClientError,
    ServerError,
}

impl StatusClass {
    pub fn of(status: u16) -> Self {
        match status / 100 {
            2 => StatusClass::Success,
            3 => StatusClass::Redirect,
            4 => StatusClass::ClientError,
            5 => StatusClass::ServerError,
            _ => StatusClass::Other,
        }
    }
}

/// The summary bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// `404 Not Found`; the code alone when it has no standard reason.
    pub status: String,
    pub class: StatusClass,
    /// Until the last byte: `142 ms`.
    pub time: String,
    /// The headers and the body as shown, decoded: `1.2 KiB`.
    pub size: String,
    /// What is not as the server sent it, or not as it should be read.
    pub notes: Vec<String>,
}

impl Summary {
    pub fn of(response: &Response) -> Self {
        let status = match response.reason.as_str() {
            "" => response.status.to_string(),
            reason => format!("{} {reason}", response.status),
        };
        let mut notes = Vec::new();
        if response.truncated {
            notes.push(format!("cut at {}", size_text(response.body.len() as u64)));
        }
        if let Some(encoding) = &response.encoding {
            notes.push(format!("still encoded: {encoding}"));
        }
        Summary {
            status,
            class: StatusClass::of(response.status),
            time: duration_text(response.timings.total),
            size: size_text(response.size.headers + response.size.decoded),
            notes,
        }
    }
}

/// `812 B`, `1.2 KiB`, `10.0 MiB`.
pub fn size_text(bytes: u64) -> String {
    const KIB: f64 = 1024.;
    let kib = bytes as f64 / KIB;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (kib * 10.).round() / 10. < KIB {
        format!("{kib:.1} KiB")
    } else {
        format!("{:.1} MiB", kib / KIB)
    }
}

/// `0.42 ms`, `142 ms`, `1.24 s`.
pub fn duration_text(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.;
    if ms < 9.995 {
        format!("{ms:.2} ms")
    } else if ms < 999.5 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.2} s", ms / 1000.)
    }
}

/// The Timings section: a name and its value per row. DNS, connect and TLS
/// are part of the first byte
/// ([Q14](../../../../docs/open-questions.md#q14)).
pub fn timing_rows(response: &Response) -> Vec<(&'static str, String)> {
    let timings = response.timings;
    let download = timings.total.saturating_sub(timings.first_byte);
    vec![
        ("First byte", duration_text(timings.first_byte)),
        ("Download", duration_text(download)),
        ("Total", duration_text(timings.total)),
    ]
}

/// The sizes, shown under the timings.
pub fn size_rows(response: &Response) -> Vec<(&'static str, String)> {
    let size = response.size;
    let mut rows = vec![
        ("Headers", size_text(size.headers)),
        ("Body", size_text(size.decoded)),
    ];
    if size.wire != size.decoded {
        rows.push(("Body as transferred", size_text(size.wire)));
    }
    rows
}

/// A cookie of the response, as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieRow {
    pub name: String,
    pub value: String,
    /// Its attributes in words: `Path=/ · expires 2026-12-31 10:00 UTC ·
    /// Secure`.
    pub attributes: String,
}

/// The cookies the response sets, in order; `now` tells the expired ones.
pub fn cookie_rows(response: &Response, now: SystemTime) -> Vec<CookieRow> {
    let row = |cookie: &Cookie| {
        let mut attributes = Vec::new();
        if let Some(domain) = &cookie.domain {
            attributes.push(format!("Domain={domain}"));
        }
        if let Some(path) = &cookie.path {
            attributes.push(format!("Path={path}"));
        }
        attributes.push(match cookie.expires {
            None => "session".to_owned(),
            Some(_) if cookie.is_expired(now) => "deleted".to_owned(),
            Some(at) => format!("expires {}", date_text(at)),
        });
        if cookie.secure {
            attributes.push("Secure".to_owned());
        }
        if cookie.http_only {
            attributes.push("HttpOnly".to_owned());
        }
        if let Some(same_site) = cookie.same_site {
            let same_site = match same_site {
                SameSite::Strict => "Strict",
                SameSite::Lax => "Lax",
                SameSite::None => "None",
            };
            attributes.push(format!("SameSite={same_site}"));
        }
        CookieRow {
            name: cookie.name.clone(),
            value: cookie.value.clone(),
            attributes: attributes.join(" · "),
        }
    };
    response.cookies.iter().map(row).collect()
}

/// `2026-12-31 10:00 UTC`.
fn date_text(at: SystemTime) -> String {
    let seconds = at
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (year, month, day) = civil_from_days(seconds / 86_400);
    let (hour, minute) = (seconds / 3600 % 24, seconds / 60 % 60);
    format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

/// The Gregorian date `days` after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// The most of a header or cookie value that is laid out.
pub const MAX_VALUE_CHARS: usize = 4096;

/// `value` as a table shows it: whole, or its start and how much was left
/// out.
pub fn cut(value: &str) -> String {
    match value.char_indices().nth(MAX_VALUE_CHARS) {
        None => value.to_owned(),
        Some((at, _)) => {
            let more = size_text((value.len() - at) as u64);
            format!("{}… ({more} more)", &value[..at])
        }
    }
}

/// How many tests passed, and how many there are: `(3, 4)`.
pub fn tally(tests: &[TestResult]) -> (usize, usize) {
    let passed = tests.iter().filter(|test| test.passed()).count();
    (passed, tests.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{ResponseSize, Timings};

    #[test]
    fn sizes_and_durations_read_well() {
        for (bytes, text) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KiB"),
            (1_048_575, "1.0 MiB"),
            (10 * 1024 * 1024, "10.0 MiB"),
        ] {
            assert_eq!(size_text(bytes), text);
        }
        for (us, text) in [
            (420, "0.42 ms"),
            (9_994, "9.99 ms"),
            (9_999, "10 ms"),
            (142_300, "142 ms"),
            (999_900, "1.00 s"),
            (1_240_000, "1.24 s"),
        ] {
            assert_eq!(duration_text(Duration::from_micros(us)), text);
        }
    }

    #[test]
    fn the_summary_says_what_came() {
        let mut response = Response {
            status: 404,
            reason: "Not Found".into(),
            size: ResponseSize {
                headers: 24,
                wire: 300,
                decoded: 1000,
            },
            timings: Timings {
                first_byte: Duration::from_millis(20),
                total: Duration::from_millis(50),
            },
            ..Response::default()
        };
        assert_eq!(
            Summary::of(&response),
            Summary {
                status: "404 Not Found".into(),
                class: StatusClass::ClientError,
                time: "50 ms".into(),
                size: "1.0 KiB".into(),
                notes: Vec::new(),
            }
        );
        assert_eq!(
            timing_rows(&response),
            [
                ("First byte", "20 ms".to_owned()),
                ("Download", "30 ms".to_owned()),
                ("Total", "50 ms".to_owned()),
            ]
        );
        assert_eq!(
            size_rows(&response),
            [
                ("Headers", "24 B".to_owned()),
                ("Body", "1000 B".to_owned()),
                ("Body as transferred", "300 B".to_owned()),
            ]
        );

        response.status = 299;
        response.reason.clear();
        response.truncated = true;
        response.encoding = Some("zstd".into());
        response.body = vec![b'x'; 2048];
        let summary = Summary::of(&response);
        assert_eq!(summary.status, "299");
        assert_eq!(summary.class, StatusClass::Success);
        assert_eq!(summary.notes, ["cut at 2.0 KiB", "still encoded: zstd"]);
    }

    #[test]
    fn cookies_say_how_long_they_last() {
        // 2026-12-22 00:00:00 UTC.
        let now = UNIX_EPOCH + Duration::from_secs(1_797_897_600);
        let cookies = [
            "sid=abc; Path=/; HttpOnly; SameSite=Lax",
            "theme=dark; Domain=a.test; Max-Age=864060; Secure",
            "gone=; Max-Age=0",
        ];
        let response = Response {
            cookies: cookies
                .iter()
                .filter_map(|header| Cookie::parse(header, now))
                .collect(),
            ..Response::default()
        };
        let rows = cookie_rows(&response, now);
        let attributes: Vec<_> = rows.iter().map(|row| row.attributes.as_str()).collect();
        assert_eq!(
            attributes,
            [
                "Path=/ · session · HttpOnly · SameSite=Lax",
                "Domain=a.test · expires 2027-01-01 00:01 UTC · Secure",
                "deleted",
            ]
        );
        assert_eq!(
            (rows[0].name.as_str(), rows[0].value.as_str()),
            ("sid", "abc")
        );
    }

    #[test]
    fn dates_are_gregorian() {
        for (days, date) in [
            (0, (1970, 1, 1)),
            (11_016, (2000, 2, 29)),
            (11_017, (2000, 3, 1)),
            (47_540, (2100, 2, 28)),
            (47_541, (2100, 3, 1)),
        ] {
            assert_eq!(civil_from_days(days), date);
        }
    }

    #[test]
    fn a_long_value_is_cut_between_characters() {
        assert_eq!(cut("ñandú"), "ñandú");
        let long = "ñ".repeat(MAX_VALUE_CHARS + 512);
        let shown = cut(&long);
        assert!(shown.starts_with(&"ñ".repeat(MAX_VALUE_CHARS)));
        assert!(shown.ends_with("ñ… (1.0 KiB more)"));
    }
}
